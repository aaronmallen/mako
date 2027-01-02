//! What Mako knows about its approval on one connection with an agent, and the one way to ask for something that needs
//! it.

use std::{
  collections::HashMap,
  fmt,
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
  time::Duration,
};

use mako_model::{
  ApprovalId, CONNECTION_LABEL, Key, KnownAgent, Offer, Outcome, Protected, Purpose, Refused, Request, Standing,
};
use rustls::{ConnectionCommon, ProtocolVersion};
use tokio::{
  sync::{mpsc, oneshot},
  time::{Instant, sleep_until, timeout},
};

/// How long an agent may take to say what it makes of a proof.
const ANSWER_PATIENCE: Duration = Duration::from_secs(10);

/// What stands between Mako and the approval of an agent. An agent that approved this Mako gives one on each connection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Approval {
  /// It holds on this connection, until another event says otherwise.
  Approved(ApprovalId),
  /// The agent shows another certificate than the one that approved this Mako. Mako told it nothing about itself.
  CertificateChanged { known: String, presented: String },
  /// There is no key to prove who this Mako is, so Mako sent no proof.
  KeyMissing(KeyMissing),
  /// The agent has not said for a while what it makes of the proof. It still can.
  NoAnswer,
  /// The agent does not list this Mako any more.
  NotApproved,
  /// The agent knows approval and cannot offer it now.
  NotOffered,
  /// The agent is too old for approval.
  OldAgent,
  /// The connection has a TLS older than 1.3, which nothing can tie a proof to.
  OldTls,
}

/// Gets the key of this Mako from where that is kept. It may block for as long as it takes.
#[derive(Clone)]
pub struct AskKey(Arc<dyn Fn() -> Result<Key, KeyMissing> + Send + Sync>);

impl AskKey {
  pub fn new(ask: impl Fn() -> Result<Key, KeyMissing> + Send + Sync + 'static) -> Self {
    Self(Arc::new(ask))
  }

  /// Asks on a thread of its own, since a keyring can wait for the user and must hold up neither stats nor the end of
  /// Mako.
  fn start(&self) -> oneshot::Receiver<Result<Key, KeyMissing>> {
    let (tell, told) = oneshot::channel();
    let ask = self.0.clone();
    std::thread::spawn(move || drop(tell.send(ask())));
    told
  }
}

impl Default for AskKey {
  fn default() -> Self {
    Self::new(|| Err(KeyMissing::None))
  }
}

/// One protected request on its way to the agent.
struct Errand {
  /// Whether it went out or nobody waits for it any more. Whoever sets this first decides which of the two it is.
  is_settled: Arc<AtomicBool>,
  request: Protected,
  tell: oneshot::Sender<Result<Outcome, NotSent>>,
}

/// Why Mako has no key for an agent that approved it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeyMissing {
  Damaged,
  /// The keyring is locked or does not answer. This is what it said.
  Locked(String),
  /// The keyring has no key.
  None,
  /// The keyring has another key than the one that the agent approved.
  Other,
}

/// Why nothing went to the agent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotSent {
  CertificateChanged,
  /// The agent did not say on this connection that it approved this Mako.
  NotApproved,
  /// The connection has ended.
  NotConnected,
  OldAgent,
}

/// Why a protected request was not taken.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProtectedError {
  /// It went out and no answer came in time, so nobody knows whether the agent did it.
  NoAnswer,
  NotSent(NotSent),
  Refused(Refused),
}

/// Sends protected requests to an agent over one connection. There is no other way to send one.
#[derive(Clone)]
pub struct ProtectedRequests(mpsc::UnboundedSender<Errand>);

impl ProtectedRequests {
  /// Asks for something that only an approved Mako may have, and waits so long for the answer.
  pub async fn ask(&self, request: Protected, patience: Duration) -> Result<Outcome, ProtectedError> {
    let (tell, told) = oneshot::channel();
    let is_settled = Arc::new(AtomicBool::new(false));
    let errand = Errand {
      is_settled: is_settled.clone(),
      request,
      tell,
    };
    // An errand that the connection never took is dropped with it.
    let _ = self.0.send(errand);
    match timeout(patience, told).await {
      Ok(Ok(Ok(Outcome::Refused(why)))) => Err(ProtectedError::Refused(why)),
      Ok(Ok(Ok(outcome))) => Ok(outcome),
      Ok(Ok(Err(why))) => Err(ProtectedError::NotSent(why)),
      Ok(Err(_)) | Err(_) if is_settled.swap(true, Ordering::SeqCst) => Err(ProtectedError::NoAnswer),
      Ok(Err(_)) | Err(_) => Err(ProtectedError::NotSent(NotSent::NotConnected)),
    }
  }
}

impl fmt::Debug for ProtectedRequests {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str("ProtectedRequests")
  }
}

/// These belong to a connection that has ended.
impl Default for ProtectedRequests {
  fn default() -> Self {
    Self(mpsc::unbounded_channel().0)
  }
}

/// What one connection with an agent knows about the approval.
pub struct Session {
  /// When Mako stops to wait for the answer to its proof.
  answer_by: Option<Instant>,
  /// The approval that the agent named on this connection.
  approved: Option<ApprovalId>,
  /// The bytes that belong to this connection alone, or nothing on a TLS that has none.
  connection: Option<[u8; 32]>,
  errands: mpsc::UnboundedReceiver<Errand>,
  /// Whether the agent took the proof, also when it does not list this Mako.
  is_known: bool,
  is_proven: bool,
  key: Option<oneshot::Receiver<Result<Key, KeyMissing>>>,
  /// The agent that approved this Mako, if one did, and whether this is it.
  known: Option<(KnownAgent, bool)>,
  next_ticket: u64,
  offer: Option<Offer>,
  requests: ProtectedRequests,
  waiting: HashMap<u64, oneshot::Sender<Result<Outcome, NotSent>>>,
}

impl Session {
  /// The certificate is the one that this very connection showed.
  pub fn new(known: Option<KnownAgent>, certificate: Option<&str>, connection: Option<[u8; 32]>) -> Self {
    let (requests, errands) = mpsc::unbounded_channel();
    let known = known.map(|known| {
      let is_same = certificate == Some(known.certificate.to_string().as_str());
      (known, is_same)
    });
    Self {
      answer_by: None,
      approved: None,
      connection,
      errands,
      is_known: false,
      is_proven: false,
      key: None,
      known,
      next_ticket: 0,
      offer: None,
      requests: ProtectedRequests(requests),
      waiting: HashMap::new(),
    }
  }

  /// What the agent says to a protected request.
  pub fn answer(&mut self, ticket: u64, outcome: Outcome) {
    if let Some(tell) = self.waiting.remove(&ticket) {
      let _ = tell.send(Ok(outcome));
    }
  }

  /// Takes what the agent offers, and gives what is in the way of the approval already. Otherwise it asks for the key.
  /// An old TLS is in the way of a first approval too, and of one by another agent.
  pub fn greet(&mut self, offer: Option<Offer>, key: &AskKey) -> Option<Approval> {
    self.offer = offer;
    if offer == Some(Offer::Offered) && self.connection.is_none() {
      return Some(Approval::OldTls);
    }
    self.known.as_ref()?;
    match offer {
      _ if self.is_other_agent() => None,
      None => Some(Approval::OldAgent),
      Some(Offer::Unavailable) => Some(Approval::NotOffered),
      Some(Offer::Offered) => {
        self.key = Some(key.start());
        None
      }
    }
  }

  /// Whether the agent said last on this connection that it approves this Mako.
  pub const fn is_approved(&self) -> bool {
    self.approved.is_some()
  }

  /// Whether another agent approved this Mako than the one at the other end. It then gets nothing that names this Mako.
  pub fn is_other_agent(&self) -> bool {
    matches!(self.known, Some((_, false)))
  }

  /// Waits for something to send, or for something to tell the user. It is safe to drop at any moment.
  pub async fn next(&mut self) -> Result<Request, Approval> {
    loop {
      tokio::select! {
        key = async { self.key.as_mut()?.await.ok() }, if self.key.is_some() => {
          self.key = None;
          return self.prove(key.unwrap_or_else(|| Err(KeyMissing::Locked("the keyring stopped".into()))))
            .map_err(Approval::KeyMissing);
        }
        () = sleep_until(self.answer_by.unwrap_or_else(Instant::now)), if self.answer_by.is_some() => {
          self.answer_by = None;
          return Err(Approval::NoAnswer);
        }
        // This session holds a sender itself, so the channel never closes.
        Some(errand) = self.errands.recv() => if let Some(request) = self.take(errand) {
          return Ok(request);
        }
      }
    }
  }

  pub fn requests(&self) -> ProtectedRequests {
    self.requests.clone()
  }

  /// What the agent says about this Mako. It counts only as the answer to a proof.
  pub fn stand(&mut self, standing: Standing) -> Option<Approval> {
    if !self.is_proven {
      return None;
    }
    let before = self.approved;
    let approval = match standing {
      Standing::Approved {
        id,
      } => Approval::Approved(id),
      Standing::NotApproved | Standing::WrongProof => Approval::NotApproved,
      Standing::OldTls => Approval::OldTls,
      // Mako sends one proof, so no agent has a reason to say this. The first proof still counts.
      Standing::SecondProof => return None,
    };
    self.answer_by = None;
    self.is_known = matches!(standing, Standing::Approved { .. } | Standing::NotApproved);
    self.approved = match approval {
      Approval::Approved(id) => Some(id),
      _ => None,
    };
    (self.approved.is_none() || self.approved != before).then_some(approval)
  }

  /// Makes the proof with this key, if it is the one that the agent approved.
  fn prove(&mut self, key: Result<Key, KeyMissing>) -> Result<Request, KeyMissing> {
    let key = key?;
    let (Some((known, true)), Some(connection)) = (&self.known, &self.connection) else {
      return Err(KeyMissing::Other);
    };
    if key.public().id() != known.key {
      return Err(KeyMissing::Other);
    }
    let proof = key
      .prove(Purpose::Connect, connection)
      .map_err(|_| KeyMissing::Damaged)?;
    self.answer_by = Some(Instant::now() + ANSWER_PATIENCE);
    self.is_proven = true;
    Ok(Request::Prove {
      key: *key.public(),
      proof,
    })
  }

  /// Gives a protected request a ticket, or tells who asked for it why it may not go out.
  fn take(&mut self, errand: Errand) -> Option<Request> {
    let why = match self.offer {
      _ if self.is_other_agent() => Some(NotSent::CertificateChanged),
      None => Some(NotSent::OldAgent),
      // An approval that somebody took back may still be in the file of the agent.
      Some(_) if self.is_known && matches!(errand.request, Protected::GiveUp { .. }) => None,
      Some(_) if self.approved.is_none() => Some(NotSent::NotApproved),
      Some(_) => None,
    };
    if let Some(why) = why {
      let _ = errand.tell.send(Err(why));
      return None;
    }
    // Nobody waits for these any more.
    self.waiting.retain(|_, tell| !tell.is_closed());
    if errand.tell.is_closed() || errand.is_settled.swap(true, Ordering::SeqCst) {
      return None;
    }
    let ticket = self.next_ticket;
    self.next_ticket += 1;
    self.waiting.insert(ticket, errand.tell);
    Some(Request::Protected {
      request: errand.request,
      ticket,
    })
  }
}

/// The bytes that belong to this connection alone.
pub fn connection<T>(session: &ConnectionCommon<T>) -> Option<[u8; 32]> {
  if session.protocol_version() != Some(ProtocolVersion::TLSv1_3) {
    return None;
  }
  session.export_keying_material([0; 32], CONNECTION_LABEL, None).ok()
}

#[cfg(test)]
mod tests {
  use mako_model::{GaveUp, SourceType, Target};
  use tokio::sync::mpsc::Receiver;
  use zeroize::Zeroizing;

  use super::*;
  use crate::{
    Event, MOST_EVENTS, Source,
    agent::stand_in::{Reaction, Script, StandIn},
    clock::{self, LONG},
  };

  /// A source that runs until the test ends, and an agent that offers approval.
  struct Lab {
    agent: StandIn,
    /// How often Mako asked for the key.
    asked: Arc<std::sync::Mutex<usize>>,
    events: Receiver<Event>,
    protected: ProtectedRequests,
    seed: Zeroizing<String>,
  }

  impl Lab {
    async fn new() -> Self {
      let agent = StandIn::start("26.12.3", None).await;
      agent.script().offer = Some(Offer::Offered);
      Self {
        agent,
        asked: Arc::default(),
        events: mpsc::channel(MOST_EVENTS).1,
        protected: ProtectedRequests::default(),
        seed: Key::random().unwrap().to_text(),
      }
    }

    async fn approval(&mut self) -> Approval {
      loop {
        if let Event::Approval(approval) = self.event().await {
          return approval;
        }
      }
    }

    /// The next event. It also notes how to ask for something on the newest connection.
    async fn event(&mut self) -> Event {
      let event = timeout(LONG, self.events.recv()).await.unwrap().unwrap();
      if let Event::Agent {
        protected, ..
      } = &event
      {
        self.protected = protected.clone();
      }
      event
    }

    /// Everything that the agent got, as one text.
    fn heard(&self) -> String {
      self.agent.script().heard.join("\n")
    }

    /// Waits until the agent got so many protected requests.
    async fn heard_protected(&self, count: usize) {
      let what = format!("{count} protected requests");
      let has_heard = |script: &Script| script.heard.join("\n").matches("protected").count() == count;
      self.agent.until(&what, has_heard).await;
    }

    fn key(&self) -> Key {
      self.seed.parse().unwrap()
    }

    /// Asks for something that only an approved Mako may have.
    async fn protected(&self) -> Result<Outcome, ProtectedError> {
      self.protected.ask(Protected::Unknown, LONG).await
    }

    /// Connects to the agent, which approved the key of this Mako, and which `ask` gives.
    fn run(&mut self, ask: impl Fn() -> Result<Key, KeyMissing> + Send + Sync + 'static) -> KnownAgent {
      let known = self.agent.approve(self.key().public());
      self.run_with(Some(known.clone()), ask);
      known
    }

    fn run_with(
      &mut self,
      known: Option<KnownAgent>,
      ask: impl Fn() -> Result<Key, KeyMissing> + Send + Sync + 'static,
    ) {
      let asked = self.asked.clone();
      let key = AskKey::new(move || {
        *asked.lock().unwrap() += 1;
        ask()
      });
      let token = mako_model::Token::new([7; 32], &self.agent.certificate()).to_string();
      let (sender, events) = mpsc::channel(MOST_EVENTS);
      self.events = events;
      let target = Target::new("box", &self.agent.address, SourceType::Agent);
      let source = Source::new(target)
        .with_approval(known)
        .with_key(key)
        .with_token(Some(Zeroizing::new(token)));
      tokio::spawn(source.run(sender));
    }

    /// Connects with the key that the agent approved.
    fn run_with_key(&mut self) -> KnownAgent {
      let seed = self.seed.clone();
      self.run(move || Ok(seed.parse().unwrap()))
    }

    async fn snapshot(&mut self) {
      while !matches!(self.event().await, Event::Snapshot(_)) {}
    }
  }

  mod ask_key {
    use super::*;

    mod start {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_asks_anew_on_each_connection_and_says_what_is_wrong() {
        let mut lab = Lab::new().await;
        let answers = std::sync::Mutex::new(vec![
          Ok(lab.key()),
          Ok(Key::random().unwrap()),
          Err(KeyMissing::Damaged),
          Err(KeyMissing::None),
          Err(KeyMissing::Locked("it is locked".into())),
        ]);
        let known = lab.run(move || answers.lock().unwrap().pop().unwrap());
        for (count, expected) in [
          Approval::KeyMissing(KeyMissing::Locked("it is locked".into())),
          Approval::KeyMissing(KeyMissing::None),
          Approval::KeyMissing(KeyMissing::Damaged),
          Approval::KeyMissing(KeyMissing::Other),
          Approval::Approved(known.id),
        ]
        .into_iter()
        .enumerate()
        {
          assert_eq!(lab.approval().await, expected);
          assert_eq!(*lab.asked.lock().unwrap(), count + 1);
          assert_eq!(lab.heard().contains("prove"), count == 4);
          if count < 4 {
            let error = lab.protected().await.unwrap_err();
            assert_eq!(error, ProtectedError::NotSent(NotSent::NotApproved));
          }
          lab.agent.hang_up();
        }
        assert!(!lab.heard().contains("protected"));
      }

      #[tokio::test]
      async fn it_holds_up_no_stats() {
        let mut lab = Lab::new().await;
        let seed = lab.seed.clone();
        let (open, opened) = std::sync::mpsc::channel();
        let opened = std::sync::Mutex::new(opened);
        let known = lab.run(move || {
          // The keyring waits for the test. The limit only ends a test that hangs, since this then ends the source.
          opened.lock().unwrap().recv_timeout(LONG * 2).unwrap();
          Ok(seed.parse().unwrap())
        });
        for _ in 0..3 {
          lab.snapshot().await;
        }
        open.send(()).unwrap();
        assert_eq!(lab.approval().await, Approval::Approved(known.id));
      }
    }
  }

  mod protected_requests {
    use super::*;

    mod ask {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_ends_with_the_connection() {
        let mut lab = Lab::new().await;
        lab.run_with_key();
        lab.approval().await;
        lab.agent.script().reaction = Reaction::Silent;
        let (answer, ()) = tokio::join!(lab.protected(), async {
          lab.heard_protected(1).await;
          lab.agent.leave();
        });
        assert_eq!(answer, Err(ProtectedError::NoAnswer));
        while !matches!(lab.event().await, Event::Disconnected { .. }) {}
        let not_connected = Err(ProtectedError::NotSent(NotSent::NotConnected));
        assert_eq!(lab.protected().await, not_connected);
        assert_eq!(lab.heard().matches("protected").count(), 1);
      }

      #[tokio::test]
      async fn it_tells_taken_and_refused_and_no_answer_apart() {
        let mut lab = Lab::new().await;
        let known = lab.run_with_key();
        lab.approval().await;
        let refused = Err(ProtectedError::Refused(Refused::UnknownRequest));
        assert_eq!(lab.protected().await, refused);
        lab.agent.script().reaction = Reaction::Say(Outcome::Done);
        assert_eq!(lab.protected().await, Ok(Outcome::Done));
        lab.agent.script().reaction = Reaction::Silent;
        tokio::time::pause();
        let stopped = clock::stop();
        let patience = Duration::from_secs(5);
        let (answer, ()) = tokio::join!(lab.protected.ask(Protected::Unknown, patience), async {
          lab.heard_protected(3).await;
          // This clock stopped between two milliseconds.
          tokio::time::advance(patience + Duration::from_millis(1)).await;
        });
        drop(stopped);
        tokio::time::resume();
        assert_eq!(answer, Err(ProtectedError::NoAnswer));
        // The answer to the one before comes late, and counts for nothing.
        lab.agent.whisper(&mako_model::Response::Outcome {
          outcome: Outcome::Done,
          ticket: 2,
        });
        lab.agent.script().reaction = Reaction::Act;
        let request = Protected::GiveUp {
          id: known.id,
        };
        let gone = Outcome::GaveUp(GaveUp::Gone {
          not_saved: None,
        });
        assert_eq!(lab.protected.ask(request, LONG).await, Ok(gone));
        assert_eq!(lab.approval().await, Approval::NotApproved);
        let not_approved = Err(ProtectedError::NotSent(NotSent::NotApproved));
        assert_eq!(lab.protected().await, not_approved);
      }
    }
  }

  mod session {
    use super::*;

    mod greet {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_needs_an_agent_that_offers_approval_and_a_new_tls() {
        let mut lab = Lab::new().await;
        lab.agent.script().offer = None;
        lab.run_with_key();
        assert_eq!(lab.approval().await, Approval::OldAgent);
        let error = lab.protected().await.unwrap_err();
        assert_eq!(error, ProtectedError::NotSent(NotSent::OldAgent));
        lab.agent.script().offer = Some(Offer::Unavailable);
        lab.agent.hang_up();
        assert_eq!(lab.approval().await, Approval::NotOffered);
        {
          let mut script = lab.agent.script();
          script.offer = Some(Offer::Offered);
          script.is_old_tls = true;
        }
        lab.agent.hang_up();
        assert_eq!(lab.approval().await, Approval::OldTls);
        lab.snapshot().await;
        assert!(!lab.heard().contains("prove"));
        assert_eq!(*lab.asked.lock().unwrap(), 0);
      }

      #[tokio::test]
      async fn it_says_that_the_tls_is_old_without_an_approval_and_after_another_certificate() {
        let mut lab = Lab::new().await;
        lab.agent.script().is_old_tls = true;
        lab.run_with(None, || Err(KeyMissing::None));
        assert_eq!(lab.approval().await, Approval::OldTls);
        lab.agent.script().offer = None;
        lab.agent.hang_up();
        lab.snapshot().await;
        lab.agent.script().offer = Some(Offer::Offered);
        lab.run_with_key();
        assert_eq!(lab.approval().await, Approval::OldTls);
        lab.agent.change_certificate();
        lab.agent.hang_up();
        assert!(matches!(lab.approval().await, Approval::CertificateChanged { .. }));
        assert_eq!(lab.approval().await, Approval::OldTls);
        assert_eq!(*lab.asked.lock().unwrap(), 0);
      }

      #[tokio::test]
      async fn it_says_nothing_about_an_approval_that_does_not_exist() {
        let mut lab = Lab::new().await;
        lab.run_with(None, || Err(KeyMissing::None));
        for _ in 0..3 {
          assert!(!matches!(lab.event().await, Event::Approval(_)));
        }
        lab.snapshot().await;
        assert_eq!(*lab.asked.lock().unwrap(), 0);
      }
    }

    mod is_other_agent {
      use pretty_assertions::assert_eq;

      use super::*;

      /// It does not need the key to see that, nor does it matter that this computer trusts the new certificate.
      #[tokio::test]
      async fn it_sees_another_certificate_without_a_key_and_when_the_system_trusts_it() {
        let mut lab = Lab::new().await;
        let known = lab.agent.approve(lab.key().public());
        let presented = lab.agent.change_certificate();
        crate::tls::TEST_ROOTS.lock().unwrap().push(lab.agent.certificate());
        lab.run_with(Some(known.clone()), || Err(KeyMissing::None));
        let changed = Approval::CertificateChanged {
          known: known.certificate.to_string(),
          presented,
        };
        assert_eq!(lab.approval().await, changed);
      }

      /// Whoever answers with another certificate gets nothing that tells which Mako this is.
      #[tokio::test]
      async fn it_tells_nothing_to_an_agent_with_another_certificate() {
        let mut lab = Lab::new().await;
        let known = lab.run_with_key();
        assert_eq!(lab.approval().await, Approval::Approved(known.id));
        // This one gets the secret of 26.12.1 and a proof.
        let secret = "07".repeat(32);
        assert!(lab.heard().contains(&secret) && lab.heard().contains("prove"));
        let presented = lab.agent.change_certificate();
        lab.agent.script().heard.clear();
        lab.agent.hang_up();
        let changed = Approval::CertificateChanged {
          known: known.certificate.to_string(),
          presented,
        };
        assert_eq!(lab.approval().await, changed);
        for _ in 0..3 {
          lab.snapshot().await;
        }
        let error = lab.protected().await.unwrap_err();
        assert_eq!(error, ProtectedError::NotSent(NotSent::CertificateChanged));
        let heard = [r#"{"type":"hello","secret":""}"#, r#"{"type":"stream","since":"#];
        let script = lab.agent.script();
        assert_eq!(script.heard.len(), 2, "{:?}", script.heard);
        assert!(
          script
            .heard
            .iter()
            .zip(heard)
            .all(|(heard, start)| heard.starts_with(start))
        );
        assert_eq!(*lab.asked.lock().unwrap(), 1);
      }
    }

    mod next {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test(start_paused = true)]
      async fn it_waits_only_so_long_for_the_answer_to_its_proof() {
        let key = Key::random().unwrap();
        let (seed, public) = (key.to_text(), key.public().id());
        let known = KnownAgent {
          certificate: "71".repeat(32).try_into().unwrap(),
          id: ApprovalId::random().unwrap(),
          key: public,
        };
        let id = known.id;
        let mut session = Session::new(Some(known), Some(&"71".repeat(32)), Some([1; 32]));
        let ask = AskKey::new(move || Ok(seed.parse().unwrap()));
        assert_eq!(session.greet(Some(Offer::Offered), &ask), None);
        assert!(matches!(session.next().await, Ok(Request::Prove { .. })));
        // No agent has a reason to say this, and it is no answer.
        assert_eq!(session.stand(Standing::SecondProof), None);
        let next = timeout(LONG, session.next()).await.unwrap();
        assert_eq!(next.err(), Some(Approval::NoAnswer));
        let approved = Standing::Approved {
          id,
        };
        assert_eq!(session.stand(approved), Some(Approval::Approved(id)));
        // It waits for nothing more.
        assert!(timeout(ANSWER_PATIENCE * 2, session.next()).await.is_err());
      }
    }

    mod stand {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_asks_for_nothing_after_a_wrong_proof() {
        let mut lab = Lab::new().await;
        let known = lab.run_with_key();
        assert_eq!(lab.approval().await, Approval::Approved(known.id));
        let give_up = || Protected::GiveUp {
          id: known.id,
        };
        lab.agent.whisper(&mako_model::Response::Approval(Standing::WrongProof));
        assert_eq!(lab.approval().await, Approval::NotApproved);
        let error = lab.protected.ask(give_up(), LONG).await.unwrap_err();
        assert_eq!(error, ProtectedError::NotSent(NotSent::NotApproved));
        // The agent took the proof here, so its saved list may still have the approval.
        lab
          .agent
          .whisper(&mako_model::Response::Approval(Standing::NotApproved));
        assert_eq!(lab.approval().await, Approval::NotApproved);
        assert!(lab.protected.ask(give_up(), LONG).await.is_ok());
      }

      #[tokio::test]
      async fn it_believes_no_word_that_it_did_not_ask_for() {
        let mut lab = Lab::new().await;
        lab.run(|| Err(KeyMissing::None));
        assert_eq!(lab.approval().await, Approval::KeyMissing(KeyMissing::None));
        let approved = Standing::Approved {
          id: ApprovalId::random().unwrap(),
        };
        lab.agent.whisper(&mako_model::Response::Approval(approved));
        lab.agent.whisper(&mako_model::Response::Outcome {
          outcome: Outcome::Done,
          ticket: 0,
        });
        for _ in 0..3 {
          lab.snapshot().await;
        }
        let error = lab.protected().await.unwrap_err();
        assert_eq!(error, ProtectedError::NotSent(NotSent::NotApproved));
      }

      #[tokio::test]
      async fn it_follows_each_change_on_an_open_connection() {
        let mut lab = Lab::new().await;
        let known = lab.run_with_key();
        assert_eq!(lab.approval().await, Approval::Approved(known.id));
        // The agent says it twice, which is no news.
        lab.agent.whisper(&mako_model::Response::Approval(Standing::Approved {
          id: known.id,
        }));
        lab.agent.take_back();
        assert_eq!(lab.approval().await, Approval::NotApproved);
        let error = lab.protected().await.unwrap_err();
        assert_eq!(error, ProtectedError::NotSent(NotSent::NotApproved));
        let again = lab.agent.approve(lab.key().public());
        assert_eq!(lab.approval().await, Approval::Approved(again.id));
        assert!(!lab.heard().contains("protected"));
      }
    }

    mod take {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_sends_nothing_that_ran_out_of_time_a_moment_before() {
        let mut session = Session::new(None, None, None);
        session.offer = Some(Offer::Offered);
        session.approved = Some(ApprovalId::random().unwrap());
        for is_settled in [false, true] {
          // The one who asked still holds this for a moment after it gave up.
          let (tell, _told) = oneshot::channel();
          let request = session.take(Errand {
            is_settled: Arc::new(AtomicBool::new(is_settled)),
            request: Protected::Unknown,
            tell,
          });
          assert_eq!(request.is_none(), is_settled);
        }
      }
    }
  }
}
