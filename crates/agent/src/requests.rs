//! The Makos that ask for approval and wait for a person to confirm their code on this host.
//!
//! Anyone who can reach the port can ask. So a request lives only as long as its connection, writes nothing to disk and
//! approves nobody by itself.

use std::{
  collections::{HashMap, HashSet},
  net::IpAddr,
  sync::{Arc, Mutex},
  time::Duration,
};

use mako_model::{ApprovalId, Asking, Bytes, Code, Ending, Introduction, Purpose, clean_name};
use serde::{Deserialize, Serialize};
use tokio::{
  sync::oneshot,
  time::{Instant, sleep_until},
};

use crate::approvals::Approvals;

/// How long a request waits for a person.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// How long a Mako may take between two steps before it has a code.
const STEP_PATIENCE: Duration = Duration::from_secs(10);

/// The end of a request that a connection holds. The request ends when this goes.
pub struct Asker {
  address: IpAddr,
  /// The bytes that belong to this connection alone, or nothing on a TLS that has none.
  connection: Option<[u8; 32]>,
  requests: Requests,
  stage: Stage,
}

impl Asker {
  pub fn new(requests: &Requests, address: IpAddr, connection: Option<[u8; 32]>) -> Self {
    Self {
      address: address.to_canonical(),
      connection,
      requests: requests.clone(),
      stage: Stage::New,
    }
  }

  /// Takes the hash that fixes what this Mako will say, and gives it the number of the agent.
  pub fn ask(&mut self, commitment: Bytes<32>) -> Asking {
    if !matches!(self.stage, Stage::New) {
      return self.end(Ending::Malformed);
    }
    // An ID is taken from here on, so this needs the random bytes first.
    let drawn = Bytes::random().ok();
    let Some((random, id)) = drawn.and_then(|random| Some((random, self.requests.reserve()?))) else {
      return self.end(Ending::Unavailable);
    };
    self.stage = Stage::Fixed {
      commitment,
      deadline: Instant::now() + STEP_PATIENCE,
      id,
      random,
    };
    Asking::Answered {
      id,
      random,
    }
  }

  /// Ends the request with this, so that no answer at the host counts any more.
  pub fn end(&mut self, ending: Ending) -> Asking {
    self.leave();
    Asking::Ended(ending)
  }

  /// Takes what the Mako fixed before, and puts the request on the list when all of it fits.
  pub fn introduce(&mut self, introduction: Introduction, proof: &Bytes<64>) -> Asking {
    let Stage::Fixed {
      commitment,
      id,
      random,
      ..
    } = self.stage
    else {
      return self.end(Ending::Malformed);
    };
    let is_proven = self
      .connection
      .is_some_and(|connection| introduction.key().is_proven(Purpose::Ask, &connection, proof));
    if introduction.commitment() != commitment || !is_proven {
      return self.end(Ending::Malformed);
    }
    let deadline = Instant::now() + PATIENCE;
    let (tell, told) = oneshot::channel();
    self.requests.add(Request {
      address: self.address,
      code: introduction.code(&self.requests.certificate, &random),
      deadline,
      id,
      introduction,
      is_deciding: false,
      tell,
    });
    self.stage = Stage::Waiting {
      deadline,
      id,
      told,
    };
    Asking::Waits {
      seconds: PATIENCE.as_secs(),
    }
  }

  /// Whether this Mako has begun to ask and has not heard the end.
  pub const fn is_open(&self) -> bool {
    matches!(self.stage, Stage::Fixed { .. } | Stage::Waiting { .. })
  }

  /// Waits until the request ends, and never returns when there is none.
  pub async fn news(&mut self) -> Asking {
    let ending = match &mut self.stage {
      Stage::Fixed {
        deadline, ..
      } => {
        sleep_until(*deadline).await;
        Ending::RanOut
      }
      Stage::New | Stage::Over => std::future::pending().await,
      Stage::Waiting {
        deadline,
        id,
        told,
      } => {
        let (deadline, id) = (*deadline, *id);
        tokio::select! {
          biased;
          Ok(ending) = &mut *told => ending,
          () = sleep_until(deadline) => {
            if self.requests.run_out(id) {
              Ending::RanOut
            } else {
              // Somebody answered just before, and the agent saves that now.
              told.await.unwrap_or(Ending::RanOut)
            }
          }
        }
      }
    };
    self.end(ending)
  }

  fn leave(&mut self) {
    if let Stage::Fixed {
      id, ..
    }
    | Stage::Waiting {
      id, ..
    } = std::mem::replace(&mut self.stage, Stage::Over)
    {
      self.requests.leave(id);
    }
  }
}

impl Drop for Asker {
  fn drop(&mut self) {
    self.leave();
  }
}

/// How a request ended, for whoever answers it too late.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
  Approved,
  /// The agent could not save the approval, so nobody was approved.
  NotSaved(String),
  RanOut,
  Refused,
  /// Another request has the same code, so nobody can tell which one the person means.
  SameCode,
  /// Its connection ended.
  WentAway,
}

/// What an approval opens on this host beside the processes. Whoever runs the agent can turn both off.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Opens {
  /// Whether the agent looks at what its host is.
  pub docs: bool,
  /// Whether it takes the order to update.
  pub update: bool,
}

/// One request on the list.
struct Request {
  address: IpAddr,
  code: Code,
  deadline: Instant,
  id: ApprovalId,
  introduction: Introduction,
  /// Whether somebody confirmed it, and the agent saves that now. Nothing else can end it then.
  is_deciding: bool,
  tell: oneshot::Sender<Ending>,
}

/// All requests of this agent. Its clones share them.
#[derive(Clone)]
pub struct Requests {
  /// Lets one answer at a time decide, so that a second one hears how the first one ended.
  answering: Arc<Mutex<()>>,
  approvals: Approvals,
  certificate: Arc<str>,
  opens: Opens,
  state: Arc<Mutex<State>>,
}

impl Requests {
  /// The certificate is the one of this agent, as `fingerprint` gives it.
  pub fn new(approvals: &Approvals, certificate: String) -> Self {
    Self {
      answering: Arc::default(),
      approvals: approvals.clone(),
      certificate: certificate.into(),
      opens: Opens::default(),
      state: Arc::default(),
    }
  }

  pub const fn with_opens(mut self, opens: Opens) -> Self {
    self.opens = opens;
    self
  }

  /// What an approval opens, for the command that gives one.
  pub const fn opens(&self) -> Opens {
    self.opens
  }

  /// The Makos that are approved already.
  pub const fn approvals(&self) -> &Approvals {
    &self.approvals
  }

  /// Approves the Mako of this request, and gives the ID of the approval that it had before. The Mako hears of it only
  /// once it is saved. It can block for as long as the disk does.
  pub fn confirm(&self, id: ApprovalId) -> Result<Option<ApprovalId>, Ended> {
    let _answering = self.answering.lock().unwrap();
    let (address, introduction) = {
      let mut state = self.state.lock().unwrap();
      let request = state.find(id)?;
      let code = request.code;
      if state.waiting.values().filter(|request| request.code == code).count() > 1 {
        return Err(Ended::SameCode);
      }
      let request = state.waiting.get_mut(&id).ok_or(Ended::WentAway)?;
      request.is_deciding = true;
      (request.address, request.introduction.clone())
    };
    let result = self.approvals.approve(id, *introduction.key(), introduction.name());
    let (ending, ended) = match &result {
      Ok(_) => {
        let name = clean_name(introduction.name());
        eprintln!("mako-agent: approved a Mako: {id} {name} from {address}");
        (Ending::Confirmed, Ended::Approved)
      }
      Err(reason) => {
        eprintln!("mako-agent: could not save the approvals: {reason}. {id} is not approved");
        let ending = Ending::NotSaved {
          reason: reason.clone(),
        };
        (ending, Ended::NotSaved(reason.clone()))
      }
    };
    self.state.lock().unwrap().close(id, ending, ended);
    result.map_err(Ended::NotSaved)
  }

  /// All that waits for an answer now, with the longest time left first.
  pub fn list(&self) -> Vec<Waiting> {
    let now = Instant::now();
    let state = self.state.lock().unwrap();
    let mut list: Vec<Waiting> = state
      .waiting
      .values()
      .filter(|request| !request.is_deciding && request.deadline > now)
      .map(|request| Waiting {
        address: request.address,
        code: request.code,
        id: request.id,
        left: request.deadline - now,
        name: clean_name(request.introduction.name()),
      })
      .collect();
    list.sort_by_key(|waiting| std::cmp::Reverse(waiting.left));
    list
  }

  /// Ends this request, since the person at the host said no.
  pub fn refuse(&self, id: ApprovalId) -> Result<(), Ended> {
    let _answering = self.answering.lock().unwrap();
    let mut state = self.state.lock().unwrap();
    state.find(id)?;
    state.close(id, Ending::Refused, Ended::Refused);
    Ok(())
  }

  fn add(&self, request: Request) {
    self.state.lock().unwrap().waiting.insert(request.id, request);
  }

  fn leave(&self, id: ApprovalId) {
    let mut state = self.state.lock().unwrap();
    state.reserved.remove(&id);
    if state.waiting.get(&id).is_some_and(|request| !request.is_deciding) {
      state.waiting.remove(&id);
    }
  }

  /// An ID that no approval and no other request has, or nothing when this agent offers no approval.
  fn reserve(&self) -> Option<ApprovalId> {
    if self.approvals.refusal().is_some() {
      return None;
    }
    let mut state = self.state.lock().unwrap();
    loop {
      let id = ApprovalId::random().ok()?;
      let is_new = !state.ended.contains_key(&id) && !state.waiting.contains_key(&id);
      if is_new && self.approvals.is_free(id) && state.reserved.insert(id) {
        return Some(id);
      }
    }
  }

  /// Ends a request whose time is over, unless somebody has just answered it.
  fn run_out(&self, id: ApprovalId) -> bool {
    let mut state = self.state.lock().unwrap();
    let is_waiting = state.waiting.get(&id).is_some_and(|request| !request.is_deciding);
    if is_waiting {
      state.close(id, Ending::RanOut, Ended::RanOut);
    }
    is_waiting
  }
}

/// Where the request of one connection is.
enum Stage {
  /// The Mako fixed what it will say, and has the number of the agent.
  Fixed {
    commitment: Bytes<32>,
    deadline: Instant,
    id: ApprovalId,
    random: Bytes<32>,
  },
  New,
  /// A connection carries one request and no more.
  Over,
  /// It is on the list.
  Waiting {
    deadline: Instant,
    id: ApprovalId,
    told: oneshot::Receiver<Ending>,
  },
}

#[derive(Default)]
struct State {
  /// The requests that somebody answered or that ran out, for as long as a question about one can still be open. A
  /// stranger can add only as many as there are connections in that time.
  ended: HashMap<ApprovalId, (Instant, Ended)>,
  /// The IDs of all open connections that ask.
  reserved: HashSet<ApprovalId>,
  waiting: HashMap<ApprovalId, Request>,
}

impl State {
  /// Takes a request off the list and tells its Mako. It does no harm when that is gone.
  fn close(&mut self, id: ApprovalId, ending: Ending, ended: Ended) {
    self.ended.retain(|_, (at, _)| at.elapsed() < PATIENCE);
    self.ended.insert(id, (Instant::now(), ended));
    if let Some(request) = self.waiting.remove(&id) {
      let _ = request.tell.send(ending);
    }
  }

  /// The request with this ID if somebody can still answer it, or how it ended.
  fn find(&self, id: ApprovalId) -> Result<&Request, Ended> {
    match (self.waiting.get(&id), self.ended.get(&id)) {
      (Some(request), _) if request.deadline <= Instant::now() => Err(Ended::RanOut),
      (Some(request), _) => Ok(request),
      (None, Some((_, ended))) => Err(ended.clone()),
      (None, None) => Err(Ended::WentAway),
    }
  }
}

/// A request as a person sees it. Nothing in it proves who asks.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Waiting {
  pub address: IpAddr,
  pub code: Code,
  pub id: ApprovalId,
  pub left: Duration,
  pub name: String,
}

#[cfg(test)]
mod tests {
  use mako_model::Key;

  use super::*;
  use crate::approvals::tests::Lab;

  const CERTIFICATE: &str = "the certificate of the agent";
  const CONNECTION: [u8; 32] = [5; 32];

  /// A Mako that asks, as it sees its own request.
  struct Mako {
    asker: Asker,
    code: Code,
    id: ApprovalId,
    key: Key,
  }

  impl Mako {
    /// Asks and gets on the list.
    fn new(requests: &Requests, name: &str) -> Self {
      Self::with_key(requests, name, Key::random().unwrap())
    }

    fn with_key(requests: &Requests, name: &str, key: Key) -> Self {
      let mut asker = asker(requests);
      let introduction = Introduction::new(*key.public(), name).unwrap();
      let (id, random) = answered(asker.ask(introduction.commitment()));
      let code = introduction.code(CERTIFICATE, &random);
      let proof = key.prove(Purpose::Ask, &CONNECTION).unwrap();
      let waits = Asking::Waits {
        seconds: 600,
      };
      assert_eq!(asker.introduce(introduction, &proof), waits);
      Self {
        asker,
        code,
        id,
        key,
      }
    }
  }

  fn answered(asking: Asking) -> (ApprovalId, Bytes<32>) {
    let Asking::Answered {
      id,
      random,
    } = asking
    else {
      panic!("{asking:?}");
    };
    (id, random)
  }

  fn asker(requests: &Requests) -> Asker {
    Asker::new(requests, "::ffff:192.0.2.7".parse().unwrap(), Some(CONNECTION))
  }

  fn requests(lab: &Lab) -> Requests {
    Requests::new(&lab.start(), CERTIFICATE.into())
  }

  mod asker {
    use super::*;

    mod ask {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_each_request_a_number_and_an_id_of_its_own() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let commitment = Bytes::random().unwrap();
        let mut one = asker(&requests);
        let mut two = asker(&requests);
        let (first, second) = (answered(one.ask(commitment)), answered(two.ask(commitment)));
        assert_ne!(first.0, second.0);
        assert_ne!(first.1, second.1);
        // A connection carries one.
        assert_eq!(one.ask(commitment), Asking::Ended(Ending::Malformed));
        assert_eq!(one.ask(commitment), Asking::Ended(Ending::Malformed));
      }

      #[test]
      fn it_takes_none_when_the_agent_offers_no_approval() {
        let approvals = Approvals::open(Err(crate::folder::Refusal::Damaged));
        let requests = Requests::new(&approvals, CERTIFICATE.into());
        let asking = asker(&requests).ask(Bytes::random().unwrap());
        assert_eq!(asking, Asking::Ended(Ending::Unavailable));
      }
    }

    mod introduce {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_approval_that_this_mako_has() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let key = Key::random().unwrap();
        let old = ApprovalId::random().unwrap();
        requests.approvals.approve(old, *key.public(), "desk").unwrap();
        let mako = Mako::with_key(&requests, "desk", key);
        assert_eq!(requests.approvals.approved(mako.key.public()), Some(old));
        assert_eq!(requests.confirm(mako.id), Ok(Some(old)));
        assert_eq!(requests.approvals.approved(mako.key.public()), Some(mako.id));
      }

      #[test]
      fn it_lists_a_mako_with_a_clean_name_and_the_same_code() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let mako = Mako::new(&requests, "desk\u{1b}[2J");
        let list = requests.list();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].id, list[0].code), (mako.id, mako.code));
        assert_eq!(list[0].name, "desk[2J");
        assert_eq!(list[0].address.to_string(), "192.0.2.7");
        assert!(list[0].left <= PATIENCE);
        assert!(requests.approvals.list().is_empty());
      }

      #[test]
      fn it_lists_nobody_whose_parts_do_not_fit() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let key = Key::random().unwrap();
        let (fixed, other) = (
          Introduction::new(*key.public(), "desk").unwrap(),
          Introduction::new(*key.public(), "desk").unwrap(),
        );
        let prove = |purpose, connection| key.prove(purpose, &connection).unwrap();
        let good = prove(Purpose::Ask, CONNECTION);
        for (introduction, proof) in [
          (&other, good),
          (&fixed, Bytes::random().unwrap()),
          (&fixed, prove(Purpose::Ask, [6; 32])),
          (&fixed, prove(Purpose::Connect, CONNECTION)),
        ] {
          let mut asker = asker(&requests);
          let (id, _) = answered(asker.ask(fixed.commitment()));
          let malformed = Asking::Ended(Ending::Malformed);
          assert_eq!(asker.introduce(introduction.clone(), &proof), malformed);
          // It cannot try again with the right ones.
          assert_eq!(asker.introduce(fixed.clone(), &good), malformed);
          assert!(requests.list().is_empty());
          assert_eq!(requests.confirm(id), Err(Ended::WentAway));
        }
        // Without the number of the agent, and without the bytes of the connection.
        let malformed = Asking::Ended(Ending::Malformed);
        assert_eq!(asker(&requests).introduce(fixed.clone(), &good), malformed);
        let mut unbound = Asker::new(&requests, "192.0.2.7".parse().unwrap(), None);
        unbound.ask(fixed.commitment());
        assert_eq!(unbound.introduce(fixed, &good), malformed);
        assert!(requests.list().is_empty() && requests.approvals.list().is_empty());
      }
    }

    mod news {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test(start_paused = true)]
      async fn it_ends_a_request_that_nobody_answers() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let mut mako = Mako::new(&requests, "desk");
        let started = Instant::now();
        assert_eq!(mako.asker.news().await, Asking::Ended(Ending::RanOut));
        assert_eq!(started.elapsed().as_secs(), 600);
        assert!(requests.list().is_empty());
        assert_eq!(requests.confirm(mako.id), Err(Ended::RanOut));
        assert!(requests.approvals.list().is_empty());
      }

      #[tokio::test(start_paused = true)]
      async fn it_ends_an_exchange_that_stops_half_way() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let mut asker = asker(&requests);
        asker.ask(Bytes::random().unwrap());
        let started = Instant::now();
        assert_eq!(asker.news().await, Asking::Ended(Ending::RanOut));
        assert_eq!(started.elapsed().as_secs(), 10);
        assert!(!asker.is_open());
      }
    }
  }

  mod requests {
    use super::*;

    mod confirm {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_approves_nobody_when_it_cannot_save() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let mut mako = Mako::new(&requests, "desk");
        let block = lab.block();
        let Err(Ended::NotSaved(reason)) = requests.confirm(mako.id) else {
          panic!("it was saved");
        };
        let ending = Ending::NotSaved {
          reason,
        };
        assert_eq!(mako.asker.news().await, Asking::Ended(ending));
        assert!(requests.approvals.list().is_empty());
        drop(block);
        // It ended, so a second yes needs a new request.
        assert!(matches!(requests.confirm(mako.id), Err(Ended::NotSaved(_))));
      }

      #[test]
      fn it_approves_nobody_whose_connection_is_gone() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let mako = Mako::new(&requests, "desk");
        drop(mako.asker);
        assert!(requests.list().is_empty());
        assert_eq!(requests.confirm(mako.id), Err(Ended::WentAway));
        assert!(requests.approvals.list().is_empty());
      }

      #[tokio::test(start_paused = true)]
      async fn it_approves_nobody_whose_time_is_over() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let mako = Mako::new(&requests, "desk");
        // The connection has not looked at its clock yet.
        tokio::time::advance(PATIENCE).await;
        assert!(requests.list().is_empty());
        assert_eq!(requests.confirm(mako.id), Err(Ended::RanOut));
        assert!(requests.approvals.list().is_empty());
      }

      #[test]
      fn it_keeps_an_approval_that_the_mako_never_hears_of() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let mako = Mako::new(&requests, "desk");
        assert_eq!(requests.confirm(mako.id), Ok(None));
        drop(mako.asker);
        assert_eq!(requests.approvals.approved(mako.key.public()), Some(mako.id));
        drop(requests);
        assert_eq!(lab.start().approved(mako.key.public()), Some(mako.id));
      }

      #[tokio::test]
      async fn it_lets_one_of_several_answers_count() {
        let lab = Lab::new();
        let requests = requests(&lab);
        for _ in 0..20 {
          let mut mako = Mako::new(&requests, "desk");
          let answers = std::thread::scope(|scope| {
            let yes = || requests.confirm(mako.id).map(|_| Ended::Approved);
            let no = || requests.refuse(mako.id).map(|()| Ended::Refused);
            let threads = [scope.spawn(yes), scope.spawn(no), scope.spawn(yes), scope.spawn(no)];
            threads.map(|thread| thread.join().unwrap())
          });
          let first: Vec<&Ended> = answers.iter().filter_map(|answer| answer.as_ref().ok()).collect();
          assert_eq!(first.len(), 1);
          let late = answers.iter().filter_map(|answer| answer.as_ref().err());
          assert!(late.eq([first[0]; 3]));
          let is_approved = requests.approvals.approved(mako.key.public()).is_some();
          assert_eq!(is_approved, *first[0] == Ended::Approved);
          let ending = if is_approved {
            Ending::Confirmed
          } else {
            Ending::Refused
          };
          assert_eq!(mako.asker.news().await, Asking::Ended(ending));
        }
      }

      #[test]
      fn it_takes_neither_of_two_with_one_code() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let (one, two) = (Mako::new(&requests, "desk"), Mako::new(&requests, "desk"));
        let set = |code| requests.state.lock().unwrap().waiting.get_mut(&two.id).unwrap().code = code;
        set(one.code);
        for id in [one.id, two.id] {
          assert_eq!(requests.confirm(id), Err(Ended::SameCode));
        }
        assert!(requests.approvals.list().is_empty());
        set(two.code);
        assert_eq!(requests.confirm(one.id), Ok(None));
      }
    }

    mod refuse {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_ends_one_request_and_leaves_the_others() {
        let lab = Lab::new();
        let requests = requests(&lab);
        let (mut one, two) = (Mako::new(&requests, "desk"), Mako::new(&requests, "desk"));
        requests.refuse(one.id).unwrap();
        assert_eq!(one.asker.news().await, Asking::Ended(Ending::Refused));
        assert_eq!(requests.confirm(one.id), Err(Ended::Refused));
        assert_eq!(requests.list().len(), 1);
        assert_eq!(requests.confirm(two.id), Ok(None));
      }
    }
  }
}
