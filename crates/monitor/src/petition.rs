//! Follows the requests of this Mako for approval, and saves an approval once the user says that the codes matched.
//!
//! An agent says when somebody confirmed the code on its host. A program in between can say that too, with nobody at the
//! host. So Mako only waits for the user then, and until they answer it keeps no more than a note that the host may list
//! an approval.

use std::{
  sync::{Arc, Mutex},
  time::{Duration, Instant},
};

use mako_config::{File, Host, KeyError, Keyring, LeftApproval, LeftReason, Settings};
use mako_model::{ApprovalId, Code, Key, KnownAgent};
use mako_sources::{ApprovalRequest, Cancel, RequestEnd};
use tokio::sync::oneshot;

use crate::{
  Approval, Error, LostApproval, Monitor, Offering,
  changes::{Guard, lock},
  give_up::{is_told, left_approval},
  monitor::{Watch, commit},
};

/// How long Mako waits for an answer beyond the time of a request.
const SPARE_MS: i64 = 6000;

/// A request with what only this module needs.
struct Entry {
  cancel: Cancel,
  /// What Mako saves of the agent when the user says yes.
  known: Option<KnownAgent>,
  petition: Petition,
  /// Tells this request from an older one for the same host.
  serial: u64,
}

impl Entry {
  const fn is_open(&self) -> bool {
    !matches!(self.petition.step, PetitionStep::Ended(_))
  }

  fn is_open_for(&self, host: &str) -> bool {
    self.petition.host == host && self.is_open()
  }
}

/// What a request needs while it runs on its own.
struct Errand {
  cancel: Cancel,
  file: File,
  host: Host,
  keyring: Arc<dyn Keyring>,
  may_replace_key: bool,
  name: String,
  petitions: Petitions,
  serial: u64,
  settings: Arc<Mutex<Settings>>,
  watches: Arc<Mutex<Vec<Watch>>>,
}

impl Errand {
  /// Goes on until the host has confirmed the code, and then leaves the rest to the user.
  async fn ask(&self) -> Result<(), PetitionEnd> {
    let key = tokio::select! {
      () = self.cancel.wait() => Err(RequestEnd::Cancelled.into()),
      key = self.key() => key,
    }?;
    let request = ApprovalRequest::start(&self.host.target(), &key, &self.name, &self.cancel).await?;
    let (code, id) = (request.code, request.id);
    let left = request.deadline.saturating_duration_since(tokio::time::Instant::now());
    let deadline = mako_model::now() + left.as_millis() as i64;
    self.petitions.step(
      self.serial,
      PetitionStep::Code {
        code,
        deadline,
        id,
      },
    );
    let certificate = request.certificate.clone().try_into();
    let known = KnownAgent {
      certificate: certificate.map_err(|_| RequestEnd::Malformed)?,
      id,
      key: key.public().id(),
    };
    let end = tokio::select! {
      biased;
      end = request.end(&self.cancel) => end,
      () = run_out(deadline) => RequestEnd::RanOut,
    };
    if end != RequestEnd::Confirmed {
      return Err(PetitionEnd::Request {
        end,
        id: Some(id),
      });
    }
    // The note comes first, so that it is there however Mako ends.
    let note = left_approval(&self.host, &known, LeftReason::Asked);
    let noted = tokio::task::block_in_place(|| {
      commit(&self.file, &self.settings, |settings| {
        Ok(settings.with_left_approval(note))
      })
    });
    if let Err(error) = noted {
      log::warn!("{}: cannot note its approval: {error}", self.host.name());
    }
    self.petitions.confirm(self.serial, code, known);
    Ok(())
  }

  /// The key of this Mako. A keyring can wait for its user, so this asks on a thread that nobody waits for at the end.
  async fn key(&self) -> Result<Key, PetitionEnd> {
    let (tell, told) = oneshot::channel();
    let (keyring, may_replace_key) = (self.keyring.clone(), self.may_replace_key);
    std::thread::spawn(move || {
      let key = if may_replace_key {
        mako_config::replace_key(&*keyring)
      } else {
        mako_config::make_key(&*keyring)
      };
      let _ = tell.send(key);
    });
    let key = told
      .await
      .unwrap_or_else(|_| Err(KeyError::NoAnswer("the keyring stopped".into())))
      .map_err(|error| match error {
        KeyError::Damaged => PetitionEnd::KeyDamaged,
        KeyError::NoAnswer(reason) => PetitionEnd::KeyringLocked(reason),
        KeyError::NotSaved(reason) => PetitionEnd::NoNewKey(reason),
      })?;
    for watch in lock(&self.watches).iter() {
      lock(&watch.state).compare_key(&key.public().id());
    }
    Ok(key)
  }

  async fn run(self) {
    let Err(end) = self.ask().await else {
      return;
    };
    self.petitions.finish(self.serial, end);
  }
}

impl Monitor {
  /// Asks the agent of a host for approval, and returns whether it does. `petitions` shows how it goes. It asks no
  /// agent that cannot give one now, that approved this Mako, or that this Mako asks already. One that did not answer
  /// whether its approval holds counts as one that did not approve. Only when the user agreed may it replace a damaged
  /// key, since every other host then has to approve this Mako again.
  pub fn ask_approval(&self, host: &str, may_replace_key: bool) -> bool {
    let Some(state) = self.state(host) else {
      return false;
    };
    let may_ask = match state.approval() {
      None | Some(Approval::Approved) => false,
      Some(Approval::NotKnown) => state.gave_no_answer(),
      Some(Approval::Lost(_) | Approval::Never) => true,
    };
    if !may_ask || !state.is_online() || state.offering() != Offering::Offered {
      return false;
    }
    let name = mako_model::clean_name(&mako_collector::computer_name());
    let Some((serial, cancel)) = self.petitions.begin(state.host(), &name) else {
      return false;
    };
    let errand = Errand {
      cancel,
      file: self.file.clone(),
      host: state.host().clone(),
      keyring: self.keyring.clone(),
      may_replace_key,
      name,
      petitions: self.petitions.clone(),
      serial,
      settings: self.settings.clone(),
      watches: self.watches.clone(),
    };
    self.runtime.spawn(errand.run());
    true
  }

  /// Ends the request for a host. Once the agent says that somebody confirmed it, the note about that approval stays.
  pub fn cancel_petition(&self, host: &str) {
    let entries = &mut self.petitions.lock().1;
    let Some(at) = entries.iter().position(|entry| entry.is_open_for(host)) else {
      return;
    };
    match entries[at].petition.step {
      PetitionStep::Checking => {}
      PetitionStep::Confirmed {
        ..
      } => drop(entries.remove(at)),
      _ => entries[at].cancel.cancel(),
    }
  }

  /// Takes a request that has ended off the list.
  pub fn dismiss_petition(&self, host: &str) {
    let entries = &mut self.petitions.lock().1;
    entries.retain(|entry| entry.petition.host != host || entry.is_open());
  }

  /// The approvals that may be left on hosts. One that the user still has to answer for is not left yet, and neither is
  /// one that Mako tells the agent about now, or one that a host in the list uses.
  pub fn left_approvals(&self) -> Vec<LeftApproval> {
    let settings = self.settings();
    let entries = &self.petitions.lock().1;
    let is_open = |left: &&LeftApproval| {
      let mut open = entries.iter().filter(|entry| entry.is_open());
      open.any(|entry| entry.known.as_ref().is_some_and(|known| known.id == left.id))
    };
    let is_used = |left: &&LeftApproval| {
      let mut hosts = settings.hosts().iter();
      hosts.any(|host| {
        let approval = host.approval();
        approval.is_some_and(|known| left.is_used(host.address(), known))
      })
    };
    let telling = lock(&self.telling);
    let left = settings.left_approvals().iter();
    left
      .filter(|left| !is_open(left) && !is_told(&telling, left) && !is_used(left))
      .cloned()
      .collect()
  }

  pub fn petitions(&self) -> Vec<Petition> {
    self.petitions.list()
  }

  /// Takes the word of the user on whether they compared the codes and confirmed this one at the host. On yes Mako saves
  /// the approval, connects again and looks for a few seconds whether it holds. `petitions` then has the result.
  pub fn settle_petition(&self, host: &str, has_matched: bool) {
    let Some((serial, petition, known)) = self.take_answer(host) else {
      return;
    };
    let end = if has_matched {
      match self.change(|| self.save_petition(serial, &petition, &known)) {
        Ok(Some(old)) => self.check_petition(host, serial, old),
        Ok(None) => PetitionEnd::HostChanged,
        Err(error) => PetitionEnd::NotSaved {
          id: known.id,
          reason: error.to_string(),
        },
      }
    } else {
      // Somebody in between may have made up this ID.
      let forgotten = self.update_settings(|settings| settings.without_left_approval(&petition.address, known.id));
      if let Err(error) = forgotten {
        log::warn!("{host}: cannot take back the note about its approval: {error}");
      }
      PetitionEnd::Denied(known.id)
    };
    self.petitions.finish(serial, end);
  }

  /// Looks whether a new approval holds on the connection that has just begun.
  fn check_petition(&self, host: &str, serial: u64, old: Option<ApprovalId>) -> PetitionEnd {
    let end = Instant::now() + self.patience;
    while Instant::now() < end && self.petitions.is_open(serial) {
      let state = self.state(host);
      match state.as_ref().and_then(crate::HostState::approval) {
        Some(Approval::Approved) => {
          if let Some(known) = state.and_then(|state| state.host().approval().cloned()) {
            return PetitionEnd::Approved {
              id: known.id,
              old,
            };
          }
        }
        Some(Approval::Lost(LostApproval::NotListed)) => return PetitionEnd::NotListed,
        Some(Approval::Lost(LostApproval::CertificateChanged {
          ..
        })) => return PetitionEnd::OtherCertificate,
        _ => {}
      }
      std::thread::sleep(Duration::from_millis(20));
    }
    PetitionEnd::NotChecked
  }

  /// Saves the approval in one step with all that it changes, and connects again. It gives the approval of an older key,
  /// if there was one, or nothing at all when the host is another one now.
  fn save_petition(
    &self,
    serial: u64,
    petition: &Petition,
    known: &KnownAgent,
  ) -> Result<Option<Option<ApprovalId>>, Error> {
    let settings = self.settings();
    let host = settings.hosts().iter().find(|host| *host.name() == petition.host);
    let Some(host) = host.filter(|host| *host.address() == petition.address && self.petitions.is_open(serial)) else {
      return Ok(None);
    };
    let asked = host.clone();
    let old = host.approval().filter(|old| old.key != known.key);
    let settings = self.update_settings(|settings| {
      let settings = settings
        .without_left_approval(&petition.address, known.id)
        .with_changed_host_by(&petition.host, |host| host.with_approval(Some(known.clone())));
      match old {
        Some(old) => settings.with_left_approval(left_approval(&asked, old, LeftReason::OldKey)),
        None => settings,
      }
    })?;
    self.stop_watch(&petition.host);
    self.show_changes(settings.hosts());
    Ok(Some(old.map(|old| old.id)))
  }

  /// Takes the request that waits for the user, so that they answer it once.
  fn take_answer(&self, host: &str) -> Option<(u64, Petition, KnownAgent)> {
    let entries = &mut self.petitions.lock().1;
    let entry = entries
      .iter_mut()
      .find(|entry| entry.petition.host == host && matches!(entry.petition.step, PetitionStep::Confirmed { .. }))?;
    entry.petition.step = PetitionStep::Checking;
    Some((entry.serial, entry.petition.clone(), entry.known.clone()?))
  }
}

/// A request of this Mako for the approval of one host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Petition {
  pub address: String,
  /// The host as it was called when the request began.
  pub host: String,
  /// The name that this Mako gives itself.
  pub name: String,
  pub step: PetitionStep,
}

/// How a request ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PetitionEnd {
  Approved {
    id: ApprovalId,
    /// An approval of an older key, which the host may still list.
    old: Option<ApprovalId>,
  },
  /// The user did not compare the codes, or did not confirm it at the host. Mako saved nothing.
  Denied(ApprovalId),
  /// The host got another name, address or source meanwhile, or is gone.
  HostChanged,
  /// The key of this Mako is damaged, and Mako may replace it only when the user agrees.
  KeyDamaged,
  /// The keyring is locked or does not answer. This is what it said.
  KeyringLocked(String),
  /// Mako could not make a key and save it, for this reason.
  NoNewKey(String),
  /// Mako saved the approval and could not see yet whether it holds.
  NotChecked,
  /// Mako saved the approval, and the host does not list it.
  NotListed,
  /// The host confirmed the approval, and Mako could not save it, for this reason.
  NotSaved { id: ApprovalId, reason: String },
  /// Mako saved the approval, and the host shows another certificate than while Mako asked.
  OtherCertificate,
  /// The request ended before anybody confirmed it.
  Request {
    end: RequestEnd,
    /// The ID that the approval would have, once the code was there.
    id: Option<ApprovalId>,
  },
}

impl From<RequestEnd> for PetitionEnd {
  fn from(end: RequestEnd) -> Self {
    Self::Request {
      end,
      id: None,
    }
  }
}

/// Where a request is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PetitionStep {
  /// Mako has no code yet.
  Asking,
  /// The user said yes, and Mako saves the approval and looks whether it holds.
  Checking,
  /// Somebody has to confirm this code at the host.
  Code {
    code: Code,
    /// When the request runs out, in milliseconds since 1970. This clock goes on while the computer sleeps.
    deadline: i64,
    id: ApprovalId,
  },
  /// The agent says that somebody confirmed the code. The user has to say whether that is so, however long they take.
  Confirmed {
    code: Code,
    id: ApprovalId,
  },
  Ended(PetitionEnd),
}

/// The requests of this Mako, with one at most for each host.
#[derive(Clone, Default)]
pub struct Petitions(Arc<Mutex<(u64, Vec<Entry>)>>);

impl Petitions {
  /// Ends the request for a host that is another one now.
  pub fn host_changed(&self, host: &str) {
    if let Some(entry) = self.lock().1.iter_mut().find(|entry| entry.is_open_for(host)) {
      entry.cancel.cancel();
      entry.petition.step = PetitionStep::Ended(PetitionEnd::HostChanged);
    }
  }

  pub fn list(&self) -> Vec<Petition> {
    let entries = &self.lock().1;
    entries.iter().map(|entry| entry.petition.clone()).collect()
  }

  /// Begins a request in the place of one that has ended, or gives nothing when one runs.
  fn begin(&self, host: &Host, name: &str) -> Option<(u64, Cancel)> {
    let mut petitions = self.lock();
    let (serial, entries) = &mut *petitions;
    if entries.iter().any(|entry| entry.is_open_for(host.name())) {
      return None;
    }
    entries.retain(|entry| entry.petition.host != *host.name());
    *serial += 1;
    let cancel = Cancel::default();
    entries.push(Entry {
      cancel: cancel.clone(),
      known: None,
      petition: Petition {
        address: host.address().clone(),
        host: host.name().clone(),
        name: name.to_owned(),
        step: PetitionStep::Asking,
      },
      serial: *serial,
    });
    Some((*serial, cancel))
  }

  /// Waits for the user from here on, unless they have cancelled the request meanwhile.
  fn confirm(&self, serial: u64, code: Code, known: KnownAgent) {
    let entries = &mut self.lock().1;
    let Some(at) = entries
      .iter()
      .position(|entry| entry.serial == serial && entry.is_open())
    else {
      return;
    };
    if entries[at].cancel.is_cancelled() {
      entries.remove(at);
      return;
    }
    entries[at].petition.step = PetitionStep::Confirmed {
      code,
      id: known.id,
    };
    entries[at].known = Some(known);
  }

  fn finish(&self, serial: u64, end: PetitionEnd) {
    self.step(serial, PetitionStep::Ended(end));
  }

  fn is_open(&self, serial: u64) -> bool {
    let entries = &self.lock().1;
    entries.iter().any(|entry| entry.serial == serial && entry.is_open())
  }

  fn lock(&self) -> Guard<'_, (u64, Vec<Entry>)> {
    lock(&self.0)
  }

  /// Goes on with a request, unless it has ended.
  fn step(&self, serial: u64, step: PetitionStep) {
    let entries = &mut self.lock().1;
    if let Some(entry) = entries
      .iter_mut()
      .find(|entry| entry.serial == serial && entry.is_open())
    {
      entry.petition.step = step;
    }
  }
}

/// Waits until this time by the clock on the wall, and a little longer for an answer that is on its way. Other clocks can
/// stand still while the computer sleeps.
async fn run_out(deadline: i64) {
  while mako_model::now() < deadline + SPARE_MS {
    tokio::time::sleep(Duration::from_secs(1)).await;
  }
}

#[cfg(test)]
mod tests {
  use std::{slice, sync::atomic::Ordering};

  use mako_config::SourceType;
  use mako_model::{Bytes, Ending, Offer, PublicKey, Reading};
  use mako_sources::{Approval as Heard, Event, agent_stand_in::StandIn as Agent};
  use tokio::sync::mpsc::unbounded_channel;

  use super::*;
  use crate::monitor::tests::monitor::{Lab, block_settings, host, open_with, wait};

  impl Lab {
    /// Asks for approval and waits for the code, which has to be the one at the host.
    fn ask(&self, name: &str, agent: &Agent) -> ApprovalId {
      self.until_ready(name);
      assert!(self.monitor.ask_approval(name, false));
      wait("no code", || matches!(self.step(name), PetitionStep::Code { .. }));
      let PetitionStep::Code {
        code,
        deadline,
        id,
      } = self.step(name)
      else {
        panic!("no code");
      };
      let petitions = agent.script().petitions.clone();
      let petition = petitions.iter().find(|petition| petition.id == id).unwrap();
      assert_eq!(petition.code, code);
      assert!((500_000..=600_000).contains(&(deadline - mako_model::now())));
      id
    }

    /// Asks for approval, and somebody at the host says yes.
    fn ask_and_confirm(&self, name: &str, agent: &Agent) -> ApprovalId {
      let id = self.ask(name, agent);
      agent.confirm(id);
      self.until_confirmed(name);
      id
    }

    fn end(&self, name: &str) -> PetitionEnd {
      wait("no end", || matches!(self.step(name), PetitionStep::Ended(_)));
      match self.step(name) {
        PetitionStep::Ended(end) => end,
        step => panic!("{step:?}"),
      }
    }

    /// The notes in the settings file, by their ID.
    fn notes(&self) -> Vec<(ApprovalId, LeftReason)> {
      let file = File::new(Some(self.folder.path().join("config.toml"))).unwrap();
      let settings = file.load().unwrap();
      let left = settings.left_approvals().iter();
      left.map(|left| (left.id, left.why)).collect()
    }

    /// A host with an agent that offers approval and has not approved this Mako.
    fn ready(&self, name: &str) -> Agent {
      let agent = self.agent();
      self.add_with(name, &agent, None);
      agent
    }

    fn step(&self, name: &str) -> PetitionStep {
      let petitions = self.monitor.petitions();
      let petition = petitions.into_iter().find(|petition| petition.host == name);
      petition.unwrap().step
    }

    fn until_confirmed(&self, name: &str) {
      wait("not confirmed", || {
        matches!(self.step(name), PetitionStep::Confirmed { .. })
      });
    }

    fn until_ready(&self, name: &str) {
      wait("the agent offers nothing", || {
        let state = self.state(name);
        state.is_online() && state.offering() == Offering::Offered && state.approval() != Some(Approval::NotKnown)
      });
    }
  }

  fn is_approved(agent: &Agent, key: &PublicKey) -> bool {
    agent.script().approved.iter().any(|(approved, _)| approved == key)
  }

  mod monitor {
    use super::*;

    mod ask_approval {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_asks_an_agent_that_did_not_answer_the_proof() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        lab.until_approved("box", &known);
        let apply = |event| {
          let watches = lab.monitor.watches();
          lock(&watches[0].state).apply(&event);
        };
        // On a new connection the answer can still come in time.
        apply(Event::Disconnected {
          cause: mako_model::Cause::NoAnswer,
          reason: "closed".into(),
          stop: None,
        });
        apply(Event::Connected("agent".into()));
        apply(Event::Agent {
          changes: unbounded_channel().0,
          guards: true,
          looks: Some(true),
          offer: Some(Offer::Offered),
          order: unbounded_channel().0,
          orders: None,
          protected: mako_sources::ProtectedRequests::default(),
          version: "26.12.5".into(),
        });
        assert!(lab.state("box").is_online());
        assert_eq!(lab.state("box").approval(), Some(Approval::NotKnown));
        assert!(!lab.monitor.ask_approval("box", false));
        assert!(lab.monitor.forget_approval("box").is_err());
        // A late answer counts.
        apply(Event::Approval(Heard::NoAnswer));
        apply(Event::Approval(Heard::Approved(known.id)));
        assert!(!lab.monitor.ask_approval("box", false));

        apply(Event::Approval(Heard::NoAnswer));
        assert_eq!(lab.state("box").approval(), Some(Approval::NotKnown));
        assert!(lab.monitor.ask_approval("box", false));
        wait("no code", || matches!(lab.step("box"), PetitionStep::Code { .. }));
        let id = agent.script().petitions[0].id;
        agent.confirm(id);
        lab.until_confirmed("box");
        lab.monitor.settle_petition("box", true);
        assert_eq!(
          lab.end("box"),
          PetitionEnd::Approved {
            id,
            old: None,
          }
        );
        assert_eq!(agent.script().approved, [(*lab.key.public(), id)]);
      }

      #[test]
      fn it_asks_nobody_without_a_key_it_may_use() {
        let lab = Lab::new();
        let (first, _known) = lab.add("first");
        let agent = lab.ready("box");
        lab.until_ready("box");
        lab.keyring.is_locked.store(true, Ordering::SeqCst);
        assert!(lab.monitor.ask_approval("box", false));
        let locked = PetitionEnd::KeyringLocked("the keyring is locked".into());
        assert_eq!(lab.end("box"), locked);
        lab.keyring.is_locked.store(false, Ordering::SeqCst);
        *lock(&lab.keyring.own_key) = Some("damaged".into());
        assert!(lab.monitor.ask_approval("box", false));
        assert_eq!(lab.end("box"), PetitionEnd::KeyDamaged);
        assert_eq!(lock(&lab.keyring.own_key).as_deref(), Some("damaged"));
        assert!(!agent.script().heard.concat().contains("commitment"));
        assert_eq!(lab.state("first").approval(), Some(Approval::Approved));

        assert!(lab.monitor.ask_approval("box", true));
        wait("no code", || matches!(lab.step("box"), PetitionStep::Code { .. }));
        // The new key is of no use to the agent that approved the old one.
        assert_eq!(
          lab.state("first").approval(),
          Some(Approval::Lost(LostApproval::AnotherKey))
        );
        assert!(lab.state("first").protected().is_none() && lab.state("first").is_online());
        assert!(is_approved(&first, lab.key.public()));
      }

      #[test]
      fn it_asks_only_an_agent_that_can_approve_this_mako_now() {
        let lab = Lab::new();
        let (_approved, _known) = lab.add("approved");
        let pi = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        lab.monitor.add_host(pi, "").unwrap();
        let agent = lab.agent();
        agent.script().offer = None;
        lab.add_with("box", &agent, None);
        wait("not old", || lab.state("box").offering() == Offering::OldAgent);
        for name in ["approved", "box", "pi", "nowhere"] {
          assert!(!lab.monitor.ask_approval(name, false));
        }
        agent.script().offer = Some(Offer::Unavailable);
        agent.hang_up();
        wait("still old", || lab.state("box").offering() == Offering::Unavailable);
        assert!(!lab.monitor.ask_approval("box", false));
        agent.leave();
        wait("still here", || !lab.state("box").is_online());
        assert!(!lab.monitor.ask_approval("box", false));
        assert!(lab.monitor.petitions().is_empty());
        assert!(!agent.script().heard.concat().contains("commitment"));
      }

      #[test]
      fn it_asks_two_hosts_at_once_with_one_new_key_and_each_host_once() {
        let lab = Lab::new();
        *lock(&lab.keyring.own_key) = None;
        let agents = ["one", "two"].map(|name| (name, lab.ready(name)));
        for (name, _) in &agents {
          lab.until_ready(name);
          assert!(lab.monitor.ask_approval(name, false));
          assert!(!lab.monitor.ask_approval(name, false));
        }
        for (name, agent) in &agents {
          wait("no code", || matches!(lab.step(name), PetitionStep::Code { .. }));
          assert_eq!(agent.script().petitions.len(), 1);
          let id = agent.script().petitions[0].id;
          agent.confirm(id);
          lab.until_confirmed(name);
          assert!(!lab.monitor.ask_approval(name, false));
        }
        let keys = agents.each_ref().map(|(_, agent)| agent.script().approved[0].0);
        assert_eq!(keys[0], keys[1]);
        for (name, _) in &agents {
          lab.monitor.settle_petition(name, true);
          assert!(matches!(
            lab.end(name),
            PetitionEnd::Approved {
              old: None,
              ..
            }
          ));
        }
      }

      #[test]
      fn it_gives_each_ending_of_the_connection_as_it_is() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        let may_be_approved = true;
        for (says, expected) in [
          (Ending::Malformed, RequestEnd::Malformed),
          (
            Ending::NotSaved {
              reason: "no space".into(),
            },
            RequestEnd::NotSaved("no space".into()),
          ),
          (Ending::RanOut, RequestEnd::RanOut),
          (Ending::Refused, RequestEnd::Refused),
          (
            Ending::Restarting,
            RequestEnd::Restarting {
              may_be_approved,
            },
          ),
          (Ending::Unavailable, RequestEnd::Unavailable),
        ] {
          let id = lab.ask("box", &agent);
          agent.end(id, says);
          assert_eq!(
            lab.end("box"),
            PetitionEnd::Request {
              end: expected,
              id: Some(id),
            }
          );
        }
        assert!(lab.notes().is_empty());
        lab.monitor.dismiss_petition("box");
        assert!(lab.monitor.petitions().is_empty());
        assert_eq!(lab.state("box").approval(), Some(Approval::Never));
      }

      #[test]
      fn it_goes_on_while_mako_collects_nothing_and_ends_with_mako() {
        let lab = Lab::new();
        let (agent, other) = (lab.ready("box"), lab.ready("other"));
        lab.ask("box", &agent);
        let id = lab.ask("other", &other);
        lab.monitor.set_collecting(false);
        // Somebody says yes at the other host, and Mako hears it.
        other.confirm(id);
        lab.until_confirmed("other");
        assert!(matches!(lab.step("box"), PetitionStep::Code { .. }));
        assert_eq!(agent.script().petitions.len(), 1);
        let Lab {
          monitor,
          runtime: _runtime,
          ..
        } = lab;
        drop(monitor);
        wait("the request is still there", || agent.script().petitions.is_empty());
      }

      #[test]
      fn it_works_again_after_the_word_of_the_host_got_lost() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        let lost = lab.ask("box", &agent);
        agent.script().approved.push((*lab.key.public(), lost));
        agent.hang_up();
        assert_eq!(
          lab.end("box"),
          PetitionEnd::Request {
            end: RequestEnd::Broken {
              may_be_approved: true
            },
            id: Some(lost),
          }
        );
        let id = lab.ask_and_confirm("box", &agent);
        lab.monitor.settle_petition("box", true);
        assert_eq!(
          lab.end("box"),
          PetitionEnd::Approved {
            id,
            old: None,
          }
        );
        assert_eq!(agent.script().approved, [(*lab.key.public(), id)]);
      }
    }

    mod cancel_petition {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_leaves_a_note_once_the_host_has_confirmed() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        let id = lab.ask_and_confirm("box", &agent);
        assert_eq!(lab.notes(), [(id, LeftReason::Asked)]);
        assert!(lab.monitor.left_approvals().is_empty());
        lab.monitor.cancel_petition("box");
        assert!(lab.monitor.petitions().is_empty());
        assert_eq!(lab.monitor.left_approvals()[0].id, id);
        lab.monitor.settle_petition("box", true);
        assert_eq!(lab.saved("box"), None);
      }

      #[test]
      fn it_takes_the_request_off_the_list_of_the_host() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        let id = lab.ask("box", &agent);
        lab.monitor.cancel_petition("box");
        assert_eq!(
          lab.end("box"),
          PetitionEnd::Request {
            end: RequestEnd::Cancelled,
            id: Some(id),
          }
        );
        wait("the request is still there", || agent.script().petitions.is_empty());
        assert!(lab.notes().is_empty());
      }
    }

    mod left_approvals {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_leaves_out_an_approval_that_a_host_in_the_list_uses() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        let used = left_approval(&host("box", &agent), &known, LeftReason::Removed);
        let copy = LeftApproval {
          address: "copy.lan".into(),
          ..used.clone()
        };
        let old = LeftApproval {
          certificate: None,
          key: None,
          ..used.clone()
        };
        let elsewhere = LeftApproval {
          address: "other.lan".into(),
          ..old.clone()
        };
        for used in [used, old] {
          let notices = [used, copy.clone(), elsewhere.clone()];
          let add = |settings| notices.iter().cloned().fold(settings, Settings::with_left_approval);
          lab.monitor.update_settings(add).unwrap();
          // The one at another address may be about a copy of the agent, so it only waits.
          assert_eq!(lab.monitor.left_approvals(), slice::from_ref(&elsewhere));
          agent.hang_up();
          wait("the notice is still there", || lab.notes().len() == 2);
          assert_eq!(lab.monitor.left_approvals(), slice::from_ref(&elsewhere));
        }
        agent.take_back();
        lab.until_lost("box", LostApproval::NotListed);
        lab.monitor.remove_host("box").unwrap();
        assert_eq!(lab.monitor.left_approvals(), [copy, elsewhere]);
      }
    }

    mod petitions {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_ends_one_when_its_host_becomes_another_one() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        let elsewhere = lab.agent();
        let change = |change: usize| {
          let name = if change == 0 { "crate" } else { "box" };
          let changed = match change {
            0 => host(name, &agent),
            1 => host(name, &elsewhere),
            _ => Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap(),
          };
          if change == 3 {
            lab.monitor.remove_host("box").unwrap();
            lab.add_with("box", &agent, None);
          } else {
            lab.monitor.edit_host("box", changed, "").unwrap();
          }
          name
        };
        for (kind, is_confirmed) in [0, 1, 2, 3].into_iter().flat_map(|kind| [(kind, false), (kind, true)]) {
          let id = if is_confirmed {
            lab.ask_and_confirm("box", &agent)
          } else {
            lab.ask("box", &agent)
          };
          let name = change(kind);
          assert_eq!(lab.end("box"), PetitionEnd::HostChanged);
          // An answer that comes late is for nobody.
          lab.monitor.settle_petition("box", true);
          assert_eq!(lab.end("box"), PetitionEnd::HostChanged);
          assert_eq!(lab.saved(name), None);
          let notes = lab.notes();
          assert_eq!(notes.contains(&(id, LeftReason::Asked)), is_confirmed);
          assert_eq!(lab.monitor.left_approvals().len(), notes.len());
          wait("the request is still there", || agent.script().petitions.is_empty());
          if kind < 3 {
            lab.monitor.edit_host(name, host("box", &agent), "").unwrap();
          }
          lab.monitor.dismiss_petition("box");
          agent.script().approved.clear();
        }
      }

      #[test]
      fn it_keeps_one_when_only_the_looks_of_its_host_change() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        let _other = lab.ready("other");
        lab.ask("box", &agent);
        lab.monitor.set_color("box", mako_config::Gem::Teal).unwrap();
        lab.monitor.move_host("box", 1).unwrap();
        let described = host("box", &agent).with_description("Mine".into());
        lab.monitor.edit_host("box", described, "").unwrap();
        assert!(matches!(lab.step("box"), PetitionStep::Code { .. }));
        assert_eq!(agent.script().petitions.len(), 1);
      }
    }

    mod settle_petition {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_old_approval_until_the_new_one_is_saved() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        let presented = agent.change_certificate();
        agent.script().approved.clear();
        agent.hang_up();
        let changed = LostApproval::CertificateChanged {
          known: known.certificate.to_string(),
          presented: presented.clone(),
        };
        lab.until_lost("box", changed.clone());
        *lock(&lab.keyring.own_key) = None;
        let id = lab.ask_and_confirm("box", &agent);
        assert_eq!(lab.saved("box"), Some(known.clone()));
        assert_eq!(lab.state("box").approval(), Some(Approval::Lost(changed)));
        lab.monitor.settle_petition("box", true);
        let approved = PetitionEnd::Approved {
          id,
          old: Some(known.id),
        };
        assert_eq!(lab.end("box"), approved);
        assert_eq!(lab.saved("box").unwrap().certificate.to_string(), presented);
        assert_eq!(lab.notes(), [(known.id, LeftReason::OldKey)]);
      }

      #[test]
      fn it_drops_the_notice_of_the_approval_that_the_new_one_replaces() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        let silence = Event::Approval(Heard::NoAnswer);
        lock(&lab.monitor.watches()[0].state).apply(&silence);
        lab.monitor.forget_approval("box").unwrap();
        let forgotten = left_approval(&host("box", &agent), &known, LeftReason::Forgotten);
        assert_eq!(lab.monitor.left_approvals(), slice::from_ref(&forgotten));
        // Each of these may still stand: a copy of the agent, another agent that had the address, an older key, and one
        // from an older Mako, which did not save whose it is.
        let id = || ApprovalId::random().unwrap();
        let others = [
          LeftApproval {
            address: "copy.lan".into(),
            id: id(),
            ..forgotten.clone()
          },
          LeftApproval {
            certificate: Some(Bytes::random().unwrap()),
            id: id(),
            ..forgotten.clone()
          },
          LeftApproval {
            id: id(),
            key: Some(Bytes::random().unwrap()),
            ..forgotten.clone()
          },
          LeftApproval {
            certificate: None,
            id: id(),
            key: None,
            ..forgotten
          },
        ];
        let add = |settings| others.iter().cloned().fold(settings, Settings::with_left_approval);
        lab.monitor.update_settings(add).unwrap();
        lab.ask_and_confirm("box", &agent);
        assert_eq!(lab.monitor.left_approvals().len(), 5);
        lab.monitor.settle_petition("box", true);
        assert!(matches!(lab.end("box"), PetitionEnd::Approved { .. }));
        wait("the notice is still there", || lab.monitor.left_approvals() == others);
        assert_eq!(lab.notes().len(), 4);
      }

      #[test]
      fn it_saves_nothing_when_a_program_in_between_says_that_the_host_confirmed() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        for has_matched in [false, true] {
          let id = lab.ask("box", &agent);
          // Nobody at the host did a thing.
          agent.end(id, Ending::Confirmed);
          lab.until_confirmed("box");
          assert_eq!(lab.saved("box"), None);
          assert_eq!(lab.state("box").approval(), Some(Approval::Never));
          lab.monitor.settle_petition("box", has_matched);
          assert!(lab.notes().is_empty());
          if has_matched {
            assert_eq!(lab.end("box"), PetitionEnd::NotListed);
          } else {
            assert_eq!(lab.end("box"), PetitionEnd::Denied(id));
            assert_eq!(lab.saved("box"), None);
          }
        }
      }

      #[test]
      fn it_saves_the_approval_and_looks_whether_it_holds() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        let at = mako_model::now();
        let id = lab.ask_and_confirm("box", &agent);
        let petition = lab.monitor.petitions().remove(0);
        assert_eq!((&petition.host, &petition.address), (&"box".into(), &agent.address));
        assert_eq!(petition.name, mako_model::clean_name(&mako_collector::computer_name()));
        lab
          .monitor
          .store
          .record("box", &[Reading::default().with_at(at)])
          .unwrap();
        lab.monitor.settle_petition("box", true);
        let approved = PetitionEnd::Approved {
          id,
          old: None,
        };
        assert_eq!(lab.end("box"), approved);
        assert!(lab.notes().is_empty());
        let known = lab.saved("box").unwrap();
        assert_eq!((known.id, known.key), (id, lab.key.public().id()));
        assert_eq!(known.certificate.to_string(), agent.script().certificate.fingerprint());
        lab.until_approved("box", &known);
        // The new connection asks for all that came after the last reading.
        assert_eq!(agent.script().histories.last(), Some(&Some(at)));
      }

      #[test]
      fn it_says_so_when_mako_cannot_save() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        let id = lab.ask_and_confirm("box", &agent);
        let path = lab.folder.path().join("config.toml");
        let settings = std::fs::read(&path).unwrap();
        block_settings(&lab.folder);
        lab.monitor.settle_petition("box", true);
        assert!(matches!(lab.end("box"), PetitionEnd::NotSaved { id: lost, .. } if lost == id));
        assert_eq!(lab.state("box").approval(), Some(Approval::Never));
        assert_eq!(lab.monitor.left_approvals()[0].id, id);
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, settings).unwrap();
        let id = lab.ask_and_confirm("box", &agent);
        lab.monitor.settle_petition("box", true);
        assert_eq!(
          lab.end("box"),
          PetitionEnd::Approved {
            id,
            old: None,
          }
        );
      }

      #[test]
      fn it_says_what_changed_before_the_user_answered() {
        let mut lab = Lab::new();
        for expected in [
          PetitionEnd::NotListed,
          PetitionEnd::OtherCertificate,
          PetitionEnd::NotChecked,
        ] {
          // Only the agent that is gone may take all of it.
          let is_gone = expected == PetitionEnd::NotChecked;
          lab.monitor.patience = Duration::from_secs(if is_gone { 1 } else { 60 });
          let agent = lab.ready("box");
          lab.ask_and_confirm("box", &agent);
          match expected {
            PetitionEnd::NotListed => agent.take_back(),
            PetitionEnd::OtherCertificate => drop(agent.change_certificate()),
            _ => agent.leave(),
          }
          lab.monitor.settle_petition("box", true);
          assert_eq!(lab.end("box"), expected);
          assert!(lab.saved("box").is_some());
          lab.monitor.remove_host("box").unwrap();
        }
      }

      #[test]
      fn it_waits_for_the_user_beyond_a_restart() {
        let lab = Lab::new();
        let agent = lab.ready("box");
        let id = lab.ask_and_confirm("box", &agent);
        let Lab {
          folder,
          keyring,
          monitor,
          runtime: _runtime,
          ..
        } = lab;
        drop(monitor);
        let monitor = open_with(&folder, &keyring);
        let left = monitor.left_approvals();
        assert_eq!((left[0].id, left[0].host.as_str()), (id, "box"));
        assert_eq!(left[0].address, agent.address);
        assert!(monitor.petitions().is_empty());
        assert_eq!(monitor.hosts()[0].approval(), Some(Approval::Never));
      }
    }
  }
  mod run_out {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn it_goes_by_the_clock_on_the_wall() {
      let is_over = async |deadline| {
        let limit = Duration::from_millis(100);
        tokio::time::timeout(limit, run_out(deadline)).await.is_ok()
      };
      assert!(is_over(mako_model::now() - SPARE_MS).await);
      assert!(!is_over(mako_model::now()).await);
    }
  }
}
