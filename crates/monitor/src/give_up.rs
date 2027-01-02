//! Gives up an approval, also when its host goes, and is honest about an approval that stays on the host.

use std::{
  sync::{Arc, Mutex},
  time::Duration,
};

use mako_config::{Host, Keyring, LeftApproval, LeftReason, Settings};
use mako_model::{ApprovalId, GaveUp, KnownAgent, Outcome, Protected};
use mako_sources::{Approval as Heard, AskKey, Event, MOST_EVENTS, ProtectedError, ProtectedRequests, Source};
use tokio::{
  sync::mpsc,
  time::{Instant, timeout_at},
};

use crate::{
  Approval, Error, HostState, LostApproval, Monitor,
  changes::lock,
  monitor::{ask_key, commit},
};

/// How long an agent may take to say how an approval stands.
pub const PATIENCE: Duration = Duration::from_secs(5);

/// How giving up an approval ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GiveUpEnd {
  /// The approval is off the saved list of the agent, and Mako has forgotten it.
  Gone,
  /// The agent did not confirm it in time, so the approval may be gone or not.
  NoAnswer,
  /// The approval is gone, and Mako could not save that, for this reason.
  NotForgotten(String),
  /// Mako cannot tell the agent now, so it sent nothing.
  NotPossible,
  /// The agent took the approval off its list and could not save that, for this reason if it gave one. The approval
  /// comes back when the agent starts again.
  NotSaved(Option<String>),
}

impl Monitor {
  /// Tells the agent of a host to take this Mako off its list, and forgets the approval once the agent confirms that.
  /// It names the ID that the user saw, so a newer approval stays. It waits a few seconds at most.
  pub fn give_up_approval(&self, name: &str, id: ApprovalId) -> GiveUpEnd {
    let Some(state) = self.state(name) else {
      return GiveUpEnd::NotPossible;
    };
    let known = state.host().approval().filter(|known| known.id == id);
    let (Some(known), Some(requests)) = (known, state.requests_to_give_up()) else {
      return GiveUpEnd::NotPossible;
    };
    let end = self.runtime.block_on(ask(requests, id, self.patience));
    match end {
      GiveUpEnd::Gone => match self.change(|| self.forget_agent(known)) {
        Ok(()) => GiveUpEnd::Gone,
        Err(error) => {
          self.mark(name, |state| state.lose_approval(id, false));
          GiveUpEnd::NotForgotten(error.to_string())
        }
      },
      GiveUpEnd::NotSaved(_) => {
        self.mark(name, |state| state.lose_approval(id, true));
        end
      }
      end => end,
    }
  }

  /// The other hosts in the list that are the same agent under another name. They have the same approval.
  pub fn same_agent(&self, name: &str) -> Vec<String> {
    same_agent(&self.settings(), name)
  }

  /// Tells an agent without holding up anything else, and keeps the note about the approval up to date.
  pub(crate) fn tell_agent(&self, host: &Host, known: KnownAgent) {
    let note = left_approval(host, &known, LeftReason::Telling);
    let entry = (note.address.clone(), note.id);
    lock(&self.telling).push(entry.clone());
    let (file, settings, telling) = (self.file.clone(), self.settings.clone(), self.telling.clone());
    let source = Source::new(host.target())
      .with_approval(Some(known))
      .with_key(key_asker(&self.keyring))
      // It wants no history.
      .with_latest(Some(mako_model::now()));
    let (name, patience) = (host.name().clone(), self.patience);
    self.runtime.spawn(async move {
      let why = match tell(source, note.id, patience).await {
        GiveUpEnd::Gone => None,
        GiveUpEnd::NotSaved(_) => Some(LeftReason::NotSaved),
        GiveUpEnd::NotPossible => Some(LeftReason::NotTold),
        _ => Some(LeftReason::NoAnswer),
      };
      let noted = tokio::task::block_in_place(|| {
        commit(&file, &settings, |settings| {
          let is_noted = |left: &LeftApproval| left.address == note.address && left.id == note.id;
          Ok(match why {
            // A new approval of the same host settled it meanwhile.
            _ if !settings.left_approvals().iter().any(is_noted) => settings,
            Some(why) => settings.with_left_approval(LeftApproval {
              why,
              ..note
            }),
            None => settings.without_left_approval(&note.address, note.id),
          })
        })
      });
      if let Err(error) = noted {
        log::warn!("{name}: cannot change the note about its approval: {error}");
      }
      lock(&telling).retain(|told| *told != entry);
    });
  }

  /// The approvals that Mako tells an agent now to take off its list, since the user removed the host.
  pub fn telling(&self) -> Vec<LeftApproval> {
    let settings = self.settings();
    let telling = lock(&self.telling);
    let left = settings.left_approvals().iter();
    left.filter(|left| is_told(&telling, left)).cloned().collect()
  }

  /// Forgets the approval of each host that is this agent. The caller holds the lock on changes.
  fn forget_agent(&self, known: &KnownAgent) -> Result<(), Error> {
    // A newer approval of the same agent stays. The settings can have an older ID than the agent said last.
    let is_same = |name: &String| {
      let state = self.state(name);
      state.is_some_and(|state| state.host().approval().is_some_and(|shown| shown.id == known.id))
    };
    let names: Vec<String> = with_agent(&self.settings(), known)
      .map(|host| host.name().clone())
      .filter(is_same)
      .collect();
    let settings = self.update_settings(|settings| {
      names
        .iter()
        .fold(settings, |settings, name| settings.without_approval(name))
    })?;
    for name in names {
      self.stop_watch(&name);
    }
    self.show_changes(settings.hosts());
    Ok(())
  }

  fn mark(&self, name: &str, mark: impl FnOnce(&mut HostState)) {
    let watches = self.watches();
    let mut states = watches.iter().map(|watch| lock(&watch.state));
    if let Some(mut state) = states.find(|state| state.host().name() == name) {
      mark(&mut state);
    }
  }
}

/// How the approval of a host stood when the user looked. A removal goes on only while it still stands so.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeenApproval {
  approval: Option<Approval>,
  id: Option<ApprovalId>,
}

impl SeenApproval {
  pub fn of(host: &HostState) -> Self {
    Self {
      approval: host.approval(),
      id: host.host().approval().map(|known| known.id),
    }
  }
}

/// The removals that tell an agent now to take an approval off its list, by the address of the host and the ID.
pub type Telling = Arc<Mutex<Vec<(String, ApprovalId)>>>;

pub fn is_told(telling: &[(String, ApprovalId)], left: &LeftApproval) -> bool {
  telling
    .iter()
    .any(|(address, id)| *address == left.address && *id == left.id)
}

pub fn left_approval(host: &Host, known: &KnownAgent, why: LeftReason) -> LeftApproval {
  LeftApproval {
    address: host.address().clone(),
    certificate: Some(known.certificate),
    host: host.name().clone(),
    id: known.id,
    key: Some(known.key),
    why,
  }
}

/// What stays on the agent of a host that Mako stops to read as an agent, or nothing when nobody has to know.
pub fn left_behind(settings: &Settings, state: &HostState, why: LeftReason) -> Option<LeftApproval> {
  let host = settings
    .hosts()
    .iter()
    .find(|host| host.name() == state.host().name())?;
  // The agent can have said a newer ID than the saved one.
  let known = host.approval().and(state.host().approval())?;
  // Another host in the list still uses it.
  if !same_agent(settings, host.name()).is_empty() {
    return None;
  }
  let why = match state.approval()? {
    Approval::Lost(LostApproval::NotListed) if state.is_unsaved() => LeftReason::NotSaved,
    Approval::Lost(LostApproval::NotListed) => return None,
    _ => why,
  };
  Some(left_approval(host, known, why))
}

/// Asks an agent to take an approval off its list. It counts as gone only when the saved list is without it.
async fn ask(requests: &ProtectedRequests, id: ApprovalId, patience: Duration) -> GiveUpEnd {
  let request = Protected::GiveUp {
    id,
  };
  match requests.ask(request, patience).await {
    Ok(Outcome::GaveUp(
      GaveUp::Gone {
        not_saved: None,
      }
      | GaveUp::NotListed {
        is_saved: true,
      },
    )) => GiveUpEnd::Gone,
    Ok(Outcome::GaveUp(GaveUp::Gone {
      not_saved,
    })) => GiveUpEnd::NotSaved(not_saved.map(|reason| mako_model::clean(&reason, 200))),
    Ok(Outcome::GaveUp(GaveUp::NotListed {
      ..
    })) => GiveUpEnd::NotSaved(None),
    Err(ProtectedError::NotSent(_)) => GiveUpEnd::NotPossible,
    Ok(_) | Err(ProtectedError::NoAnswer | ProtectedError::Refused(_)) => GiveUpEnd::NoAnswer,
  }
}

fn key_asker(keyring: &Arc<dyn Keyring>) -> AskKey {
  let keyring = keyring.clone();
  AskKey::new(move || ask_key(&*keyring))
}

fn same_agent(settings: &Settings, name: &str) -> Vec<String> {
  let hosts = settings.hosts();
  let Some(known) = hosts.iter().find(|host| host.name() == name).and_then(Host::approval) else {
    return Vec::new();
  };
  let names = with_agent(settings, known).map(|host| host.name().clone());
  names.filter(|other| other != name).collect()
}

/// Connects to an agent for this one request, since the connection for its stats has ended with the host.
async fn tell(source: Source, id: ApprovalId, patience: Duration) -> GiveUpEnd {
  let (sender, mut events) = mpsc::channel(MOST_EVENTS);
  let deadline = Instant::now() + patience;
  let telling = async {
    let greeting = async {
      let mut requests = ProtectedRequests::default();
      loop {
        match events.recv().await? {
          Event::Agent {
            protected, ..
          } => requests = protected,
          Event::Approval(Heard::Approved(_) | Heard::NotApproved) => return Some(requests),
          Event::Approval(_) => return None,
          _ => {}
        }
      }
    };
    let Ok(Some(requests)) = timeout_at(deadline, greeting).await else {
      return GiveUpEnd::NotPossible;
    };
    // The source sends nothing to the agent while its events wait for room.
    let drain = async {
      while events.recv().await.is_some() {}
      std::future::pending().await
    };
    tokio::select! {
      end = timeout_at(deadline, ask(&requests, id, patience)) => end.unwrap_or(GiveUpEnd::NoAnswer),
      end = drain => end,
    }
  };
  tokio::select! {
    end = telling => end,
    () = source.run(sender) => GiveUpEnd::NotPossible,
  }
}

/// The hosts that this agent approved. An agent has one certificate, whatever its address.
fn with_agent<'a>(settings: &'a Settings, known: &'a KnownAgent) -> impl Iterator<Item = &'a Host> {
  settings.hosts().iter().filter(|host| {
    let approval = host.approval();
    approval.is_some_and(|other| other.certificate == known.certificate && other.key == known.key)
  })
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::Ordering;

  use mako_config::SourceType;
  use mako_sources::agent_stand_in::{Reaction, StandIn as Agent};

  use super::*;
  use crate::{
    changes::until,
    monitor::tests::monitor::{Lab, block_settings, host, open_with, wait},
  };

  impl Lab {
    fn left(&self) -> Vec<LeftReason> {
      let left = self.monitor.left_approvals();
      left.iter().map(|left| left.why).collect()
    }

    fn remove(&self, name: &str, gives_up: bool) {
      let seen = SeenApproval::of(&self.state(name));
      self.monitor.remove_approved_host(name, &seen, gives_up).unwrap();
    }

    fn until_told(&self) {
      wait("still telling", || lock(&self.monitor.telling).is_empty());
    }
  }

  fn is_asked(agent: &Agent) -> bool {
    agent.script().heard.concat().contains("give_up")
  }

  mod ask {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_waits_as_long_as_it_may_for_an_agent_that_says_nothing() {
      let lab = Lab::new();
      let (agent, known) = lab.add("box");
      agent.script().reaction = Reaction::Silent;
      let state = lab.state("box");
      let requests = state.requests_to_give_up().unwrap();
      let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
      let (end, took) = runtime.block_on(async {
        let start = Instant::now();
        let patience = Duration::from_secs(3600);
        let quiet = async {
          until(|| is_asked(&agent)).await;
          // From here on nothing moves but the clock.
          tokio::time::pause();
        };
        let (end, ()) = tokio::join!(ask(requests, known.id, patience), quiet);
        (end, start.elapsed())
      });
      assert_eq!(end, GiveUpEnd::NoAnswer);
      assert_eq!(took.as_secs(), 3600);
    }
  }

  mod monitor {
    use super::*;

    mod edit_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_notes_an_approval_that_stays_with_another_source() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        lab.monitor.edit_host("box", host("crate", &agent), "").unwrap();
        assert!(lab.left().is_empty());
        lab.until_approved("crate", &known);
        let ssh = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        let path = lab.folder.path().join("config.toml");
        let settings = std::fs::read(&path).unwrap();
        block_settings(&lab.folder);
        assert!(lab.monitor.edit_host("crate", ssh.clone(), "").is_err());
        assert!(lab.left().is_empty());
        lab.until_approved("crate", &known);
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, settings).unwrap();
        lab.monitor.edit_host("crate", ssh, "").unwrap();
        let left = lab.monitor.left_approvals();
        let note = left_approval(&host("crate", &agent), &known, LeftReason::OtherSource);
        assert_eq!(left, [note]);
        assert!(!is_asked(&agent));
        assert_eq!(agent.script().approved.len(), 1);
      }
    }

    mod give_up_approval {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_forgets_the_approval_in_each_row_of_the_agent() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        lab.add_with("alias", &agent, Some(known.clone()));
        let (_other, other_known) = lab.add("other");
        lab.until_approved("alias", &known);
        assert_eq!(lab.monitor.same_agent("box"), ["alias"]);
        assert!(lab.monitor.same_agent("other").is_empty());
        assert_eq!(lab.monitor.give_up_approval("box", known.id), GiveUpEnd::Gone);
        assert!(agent.script().approved.is_empty());
        for name in ["box", "alias"] {
          assert_eq!(lab.state(name).approval(), Some(Approval::Never));
          assert_eq!(lab.saved(name), None);
          wait("no stats", || lab.state(name).is_online());
        }
        lab.until_approved("other", &other_known);
        assert!(lab.left().is_empty() && lock(&lab.keyring.own_key).is_some());
      }

      #[test]
      fn it_keeps_an_approval_that_the_agent_did_not_confirm_as_gone() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        let refused = Outcome::Refused(mako_model::Refused::Other);
        agent.script().reaction = Reaction::Say(refused);
        assert_eq!(lab.monitor.give_up_approval("box", known.id), GiveUpEnd::NoAnswer);
        agent.script().reaction = Reaction::Silent;
        assert_eq!(lab.monitor.give_up_approval("box", known.id), GiveUpEnd::NoAnswer);
        lab.until_approved("box", &known);

        let not_saved = Outcome::GaveUp(GaveUp::Gone {
          not_saved: Some("no space".into()),
        });
        agent.script().reaction = Reaction::Say(not_saved);
        let end = GiveUpEnd::NotSaved(Some("no space".into()));
        assert_eq!(lab.monitor.give_up_approval("box", known.id), end);
        lab.until_lost("box", LostApproval::NotListed);
        assert_eq!(lab.saved("box"), Some(known.clone()));
        // Another try can work, and a removal without one leaves a notice.
        let again = Outcome::GaveUp(GaveUp::NotListed {
          is_saved: false,
        });
        agent.script().reaction = Reaction::Say(again);
        assert_eq!(lab.monitor.give_up_approval("box", known.id), GiveUpEnd::NotSaved(None));
        lab.remove("box", true);
        assert_eq!(lab.left(), [LeftReason::NotSaved]);
      }

      #[test]
      fn it_says_that_it_cannot_tell_the_agent_and_asks_nothing() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        let is_not_possible = |id| assert_eq!(lab.monitor.give_up_approval("box", id), GiveUpEnd::NotPossible);
        is_not_possible(ApprovalId::random().unwrap());
        lab.keyring.is_locked.store(true, Ordering::SeqCst);
        agent.hang_up();
        lab.until_lost("box", LostApproval::KeyringLocked("the keyring is locked".into()));
        is_not_possible(known.id);
        lab.keyring.is_locked.store(false, Ordering::SeqCst);
        let presented = agent.change_certificate();
        agent.hang_up();
        let changed = LostApproval::CertificateChanged {
          known: known.certificate.to_string(),
          presented,
        };
        lab.until_lost("box", changed);
        is_not_possible(known.id);
        agent.leave();
        lab.until("box", &Approval::NotKnown);
        is_not_possible(known.id);
        assert!(!is_asked(&agent));
      }

      #[test]
      fn it_uses_an_approval_no_more_that_it_could_not_forget() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        let path = lab.folder.path().join("config.toml");
        let settings = std::fs::read(&path).unwrap();
        block_settings(&lab.folder);
        let end = lab.monitor.give_up_approval("box", known.id);
        assert!(matches!(end, GiveUpEnd::NotForgotten(_)), "{end:?}");
        assert!(agent.script().approved.is_empty());
        lab.until_lost("box", LostApproval::NotListed);
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, settings).unwrap();
        let Lab {
          folder,
          key,
          keyring,
          monitor,
          runtime,
        } = lab;
        drop(monitor);
        let lab = Lab {
          monitor: open_with(&folder, &keyring),
          folder,
          key,
          keyring,
          runtime,
        };
        lab.until_lost("box", LostApproval::NotListed);
        lab.monitor.forget_approval("box").unwrap();
        assert_eq!(lab.saved("box"), None);
      }
    }

    mod remove_approved_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_does_nothing_when_the_approval_stands_in_another_way() {
        let lab = Lab::new();
        let (agent, _known) = lab.add("box");
        let seen = SeenApproval::of(&lab.state("box"));
        agent.take_back();
        lab.until_lost("box", LostApproval::NotListed);
        assert!(lab.monitor.remove_approved_host("box", &seen, true).is_err());
        assert_eq!(lab.monitor.hosts().len(), 1);
        // The agent said that it lists this Mako no more, so nobody has to know.
        lab.remove("box", true);
        assert!(lab.monitor.hosts().is_empty() && lab.left().is_empty());
        assert!(lab.monitor.telling().is_empty() && !is_asked(&agent));
      }

      #[test]
      fn it_gives_up_the_approval_without_holding_up_anything() {
        let mut lab = Lab::new();
        // Longer than all that follows, so only the test ends the wait for the agent.
        lab.monitor.patience = Duration::from_secs(60);
        let (agent, known) = lab.add("box");
        agent.script().reaction = Reaction::Silent;
        lab.remove("box", true);
        assert!(lab.monitor.hosts().is_empty());
        assert_eq!(lab.monitor.telling()[0].id, known.id);
        assert!(lab.left().is_empty());
        // The same host is back before the agent has answered.
        lab.add_with("box", &agent, None);
        wait("the agent was not asked", || is_asked(&agent));
        let new = agent.approve(lab.key.public());
        lab.monitor.remove_host("box").unwrap();
        assert_eq!(lab.monitor.telling()[0].id, known.id);
        lab.add_with("box", &agent, Some(new.clone()));
        lab.until_approved("box", &new);
        // The new approval took the place of the old one, so the end of the wait brings no notice back.
        wait("the notice is still there", || lab.monitor.telling().is_empty());
        assert!(!lock(&lab.monitor.telling).is_empty());
        agent.hang_up();
        lab.until_told();
        assert_eq!(lab.left(), []);
        lab.until_approved("box", &new);

        agent.script().reaction = Reaction::Act;
        lab.remove("box", true);
        wait("still approved", || agent.script().approved.is_empty());
        lab.until_told();
        assert_eq!(lab.left(), []);
      }

      #[test]
      fn it_leaves_a_newer_approval_alone() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        let new = agent.approve(lab.key.public());
        lab.monitor.tell_agent(&host("box", &agent), known);
        lab.until_told();
        assert_eq!(lab.left(), []);
        assert!(is_asked(&agent));
        assert_eq!(agent.script().approved, [(*lab.key.public(), new.id)]);
        lab.until_approved("box", &new);
      }

      #[test]
      fn it_leaves_a_note_for_each_approval_that_stays() {
        let lab = Lab::new();
        let not_saved = Outcome::GaveUp(GaveUp::Gone {
          not_saved: Some("no space".into()),
        });
        for expected in [LeftReason::Removed, LeftReason::NotSaved, LeftReason::NotTold] {
          let (agent, known) = lab.add("box");
          match expected {
            LeftReason::NotSaved => agent.script().reaction = Reaction::Say(not_saved.clone()),
            LeftReason::NotTold => {
              agent.leave();
              lab.until("box", &Approval::NotKnown);
            }
            _ => {}
          }
          lab.remove("box", expected != LeftReason::Removed);
          lab.until_told();
          let left = lab.monitor.left_approvals();
          assert_eq!(left, [left_approval(&host("box", &agent), &known, expected)]);
          assert_eq!(is_asked(&agent), expected == LeftReason::NotSaved);
          lab
            .monitor
            .update_settings(|settings| settings.without_left_approval(&agent.address, known.id))
            .unwrap();
        }
      }

      #[test]
      fn it_leaves_the_approval_that_another_row_uses() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        lab.add_with("alias", &agent, Some(known.clone()));
        lab.remove("box", true);
        assert!(lab.left().is_empty() && lab.monitor.telling().is_empty());
        lab.until_approved("alias", &known);
        assert!(!is_asked(&agent));
        lab.remove("alias", true);
        lab.until_told();
        assert!(agent.script().approved.is_empty() && lab.left().is_empty());
      }

      #[test]
      fn it_still_says_so_after_mako_closed_while_it_told_the_agent() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        agent.script().reaction = Reaction::Silent;
        lab.remove("box", true);
        let Lab {
          folder,
          keyring,
          monitor,
          runtime: _runtime,
          ..
        } = lab;
        drop(monitor);
        let left = open_with(&folder, &keyring).left_approvals();
        assert_eq!(left, [left_approval(&host("box", &agent), &known, LeftReason::Telling)]);
        assert!(!left[0].why.is_certain());
      }

      #[test]
      fn it_tells_nobody_when_the_host_cannot_be_removed() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        block_settings(&lab.folder);
        let seen = SeenApproval::of(&lab.state("box"));
        assert!(lab.monitor.remove_approved_host("box", &seen, true).is_err());
        lab.until_approved("box", &known);
        assert!(lab.monitor.telling().is_empty() && lab.left().is_empty());
        assert!(!is_asked(&agent));
        assert_eq!(agent.script().approved.len(), 1);
      }
    }
  }
}
