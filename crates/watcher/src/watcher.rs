use std::cmp::Reverse;

use mako_model::{
  ChangeResult, Edit, EditRefusal, Instruction, Item, ItemId, Pings, PlaceId, Saved, Setup, Unusable, WatchedHealth,
  WatcherId, WatcherReport, Watching,
};

use crate::{
  alerts::{Alerts, Now, Report},
  deliveries::{Deliveries, Job},
  edit::edit,
  message::Outcome,
  store::{Contents, Storage, Store},
};

/// Keeps the setup, the alerts, the messages and the file in step. It has one owner, which makes one change at a time,
/// so nothing gets between a check, a save and the moment when the change counts.
///
/// It calls nobody and never asks for the time.
pub struct Watcher {
  alerts: Alerts,
  contents: Contents,
  store: Store,
}

impl Watcher {
  /// Goes on from the file, or starts with an empty setup when there is none.
  pub fn open(storage: impl Storage + 'static, now: Now) -> Result<Self, Unusable> {
    let (store, mut contents) = Store::open(storage, now.steady)?;
    let alerts = Alerts::restore(now, contents.setup.clone(), contents.alerts.iter().cloned());
    contents.deliveries.resume(now);
    contents.deliveries.set_setup(now, &contents.setup, alerts.open());
    Ok(Self {
      alerts,
      contents,
      store,
    })
  }

  pub const fn alerts(&self) -> &Alerts {
    &self.alerts
  }

  /// Whether the last save worked. If not, the watcher goes on from memory.
  pub const fn can_write(&self) -> bool {
    self.store.can_write()
  }

  /// Makes one change that a Mako asks for. It counts only once it is saved.
  pub fn change(&mut self, now: Now, instruction: Instruction) -> ChangeResult {
    let result = match instruction {
      Instruction::DismissLost(destination) => {
        self.dismiss(now, destination, |deliveries| deliveries.dismiss_lost(destination))
      }
      Instruction::DismissOldPlace(place) => self.dismiss(now, place, |deliveries| deliveries.dismiss_left(place)),
      Instruction::Edit(change) => self.edit(now, change),
    };
    match result {
      Ok(saved) => ChangeResult::Saved(saved),
      Err(refusal) => ChangeResult::Refused(refusal),
    }
  }

  /// Takes in what came of a message. Call `step` right after it, which saves that and gives the next message.
  pub fn done(&mut self, now: Now, place: PlaceId, outcome: Outcome) {
    self.contents.deliveries.done(now, place, outcome);
  }

  /// Makes one change to the setup. It counts only once it is saved, together with all that follows from it.
  pub fn edit(&mut self, now: Now, change: Edit) -> Result<Saved, EditRefusal> {
    let edited = edit(&self.contents.setup, change)?;
    let mut alerts = self.alerts.clone();
    let mut contents = self.contents.clone();
    let changes = alerts.set_setup(now, edited.setup.clone());
    contents.deliveries.take_changes(now, changes);
    contents.deliveries.set_setup(now, &edited.setup, alerts.open());
    contents.setup = edited.setup;
    note_alerts(&mut contents, &alerts);
    let saved = Saved {
      item: edited.id,
      version: version(&contents.setup, edited.id),
    };
    self.put(now, contents)?;
    self.alerts = alerts;
    Ok(saved)
  }

  pub const fn id(&self) -> WatcherId {
    self.contents.id
  }

  /// Takes in what a host says, and whether an alert started or ended by it. If so, call `step` right after it.
  pub fn report(&mut self, now: Now, host: ItemId, report: Report) -> bool {
    let changes = self.alerts.report(now, host, report);
    let has_changed = !changes.is_empty();
    self.contents.deliveries.take_changes(now, changes);
    has_changed
  }

  /// How the watcher does, for a Mako that may know.
  pub fn report_on(&self, now: Now, pings: Pings) -> WatcherReport {
    let mut alerts: Vec<_> = self.alerts.open().collect();
    let all_alerts = alerts.len();
    alerts.sort_by_key(|alert| Reverse(alert.started));
    alerts.truncate(Watching::ALERTS);
    let deliveries = &self.contents.deliveries;
    let hosts = self.alerts.health(now).map(|(host, health)| WatchedHealth {
      health,
      host,
    });
    WatcherReport::Watching(Box::new(Watching {
      alerts: alerts.into_iter().cloned().collect(),
      all_alerts,
      can_write: self.can_write(),
      destinations: deliveries.statuses(now).collect(),
      hosts: hosts.collect(),
      id: self.id(),
      now: now.wall,
      old_places: deliveries.old_places(now).collect(),
      pings,
      setup: self.setup().shown(),
    }))
  }

  /// Saves what is new without a step, for a watcher that stops now.
  pub fn save(&mut self, now: Now) {
    note_alerts(&mut self.contents, &self.alerts);
    self.store.save(now.steady, &self.contents);
  }

  /// Takes in the newest release of the agent.
  pub fn set_newest(&mut self, version: String) {
    self.alerts.set_newest(version);
  }

  pub const fn setup(&self) -> &Setup {
    &self.contents.setup
  }

  /// Lets time pass, saves what is new and gives the messages that go out now. Call it at least every few seconds.
  ///
  /// If the save fails, the messages go out all the same, since silence is worse than a message that comes twice.
  pub fn step(&mut self, now: Now) -> Vec<Job> {
    let changes = self.alerts.step(now);
    self.contents.deliveries.take_changes(now, changes);
    let jobs = self.contents.deliveries.take(now);
    note_alerts(&mut self.contents, &self.alerts);
    self.store.keep(now.steady, &self.contents);
    jobs
  }

  /// Takes a notice away for every Mako. One that is gone already is no fault.
  fn dismiss(&mut self, now: Now, item: ItemId, dismiss: impl FnOnce(&mut Deliveries)) -> Result<Saved, EditRefusal> {
    let mut contents = self.contents.clone();
    dismiss(&mut contents.deliveries);
    self.put(now, contents)?;
    Ok(Saved {
      item,
      version: None,
    })
  }

  /// Saves these contents and goes on with them, or changes nothing.
  fn put(&mut self, now: Now, contents: Contents) -> Result<(), EditRefusal> {
    if !self.store.save(now.steady, &contents) {
      return Err(EditRefusal::CannotWrite);
    }
    self.contents = contents;
    Ok(())
  }
}

/// Writes down which alerts are open, always in the same order.
fn note_alerts(contents: &mut Contents, alerts: &Alerts) {
  contents.alerts = alerts.open().cloned().collect();
  contents.alerts.sort_by_cached_key(|alert| alert.id.to_string());
}

/// The version of an item, whatever kind it is.
fn version(setup: &Setup, id: ItemId) -> Option<u64> {
  fn find<T>(items: &[Item<T>], id: ItemId) -> Option<u64> {
    items.iter().find(|item| item.id() == id).map(Item::version)
  }

  find(&setup.destinations, id)
    .or_else(|| find(&setup.hosts, id))
    .or_else(|| find(&setup.rules, id))
    .or_else(|| find(setup.outside.as_slice(), id))
}

#[cfg(test)]
mod tests {
  use std::{
    io::{ErrorKind, Result},
    sync::{Arc, Mutex},
    time::Duration,
  };

  use mako_model::{
    AlertId, CallFailure, Cause, Condition, Destination, HostSource, ItemEdit, Rule, RuleHosts, Secret, Service,
    Snapshot, WatchedHost,
  };

  use super::*;
  use crate::message::{State, Verdict};

  const ARRIVED: Outcome = Outcome {
    answer: Ok(200),
    verdict: Verdict::Arrived(None),
  };
  const NOTHING: [&str; 0] = [];
  const OFF: Outcome = Outcome {
    answer: Err(CallFailure::NoConnection),
    verdict: Verdict::TryLater(None),
  };

  /// A disk in memory, which outlives the watcher and can be full.
  #[derive(Clone, Default)]
  struct Disk(Arc<Mutex<Held>>);

  impl Storage for Disk {
    fn read(&self) -> Result<Option<Vec<u8>>> {
      Ok(self.0.lock().unwrap().file.clone())
    }

    fn write(&self, contents: &[u8]) -> Result<()> {
      let mut held = self.0.lock().unwrap();
      if held.is_full {
        return Err(ErrorKind::StorageFull.into());
      }
      held.file = Some(contents.to_vec());
      held.writes += 1;
      Ok(())
    }
  }

  #[derive(Default)]
  struct Held {
    file: Option<Vec<u8>>,
    is_full: bool,
    writes: usize,
  }

  /// A watcher with one rule about hosts that are down, one webhook and a clock that the test moves.
  struct Lab {
    disk: Disk,
    hosts: Vec<ItemId>,
    now: Now,
    place: ItemId,
    rule: ItemId,
    /// What went out: the state, the host and the ID of the alert.
    sent: Vec<(String, AlertId)>,
    watcher: Watcher,
  }

  impl Lab {
    fn new(hosts: &[&str]) -> Self {
      let disk = Disk::default();
      let now = Now {
        steady: Duration::from_secs(1000),
        wall: 1_800_000_000_000,
      };
      let mut watcher = Watcher::open(disk.clone(), now).unwrap();
      let mut add = |edit| watcher.edit(now, edit).unwrap().item;
      let place = add(Edit::Destination(ItemEdit::Add(webhook("http://box.lan/one"))));
      let hosts = hosts
        .iter()
        .map(|name| {
          add(Edit::Host(ItemEdit::Add(WatchedHost::new(
            name,
            "192.0.2.1",
            HostSource::Agent,
          ))))
        })
        .collect();
      let condition = Condition::HostDown {
        minutes: 1,
      };
      let rule = Rule::new("Down", condition, RuleHosts::Every, vec![place], None);
      let rule = add(Edit::Rule(ItemEdit::Add(rule)));
      Self {
        disk,
        hosts,
        now,
        place,
        rule,
        sent: Vec::new(),
        watcher,
      }
    }

    /// Lets one host after the other go away for long enough.
    fn lose_all(&mut self, outcome: Outcome) {
      let hosts = self.hosts.clone();
      for host in &hosts {
        self.report(*host, Report::Reading(Snapshot::default().into()));
      }
      for host in hosts {
        self.report(host, Report::Lost(Cause::NoAnswer));
        self.run(61, outcome);
      }
    }

    fn report(&mut self, host: ItemId, report: Report) {
      self.watcher.report(self.now, host, report);
    }

    /// Stops the watcher as a crash does, and starts it again a minute later.
    fn restart(&mut self) {
      self.now.steady = Duration::from_secs(5);
      self.now.wall += 60_000;
      self.watcher = Watcher::open(self.disk.clone(), self.now).unwrap();
    }

    /// Lets so many seconds pass, with this answer to each message.
    fn run(&mut self, seconds: u64, outcome: Outcome) {
      for _ in 0..seconds {
        loop {
          let jobs = self.watcher.step(self.now);
          if jobs.is_empty() {
            break;
          }
          for job in jobs {
            self.see(&job);
            self.watcher.done(self.now, job.place, outcome);
          }
        }
        self.now.steady += Duration::from_secs(1);
        self.now.wall += 1000;
      }
    }

    fn see(&mut self, job: &Job) {
      let (word, facts) = match job.message.state() {
        State::Ended(facts) => ("end", facts),
        State::Started(facts) => ("start", facts),
        State::Test => unreachable!("nobody tests"),
      };
      self.sent.push((format!("{word} {}", facts.host()), job.message.id()));
    }

    /// What went out since the last call.
    fn sent(&mut self) -> Vec<String> {
      std::mem::take(&mut self.sent)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
    }

    fn writes(&self) -> usize {
      self.disk.0.lock().unwrap().writes
    }
  }

  fn webhook(address: &str) -> Destination {
    let service = Service::Webhook {
      address: Some(Secret::new(address)),
      header: None,
    };
    Destination::new("Place", service)
  }

  mod edit {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_saves_a_change_and_what_follows_from_it_at_once() {
      let remove_rule = |lab: &Lab| {
        Edit::Rule(ItemEdit::Remove {
          id: lab.rule,
          rules: Vec::new(),
          version: 1,
        })
      };
      let new_address = |lab: &Lab| {
        Edit::Destination(ItemEdit::Replace {
          id: lab.place,
          value: webhook("http://box.lan/two"),
          version: 1,
        })
      };
      let remove_place = |lab: &Lab| {
        Edit::Destination(ItemEdit::Remove {
          id: lab.place,
          rules: vec![lab.rule],
          version: 1,
        })
      };
      /// What the change is, how many alerts stay open and what goes out.
      type Try<'a> = (fn(&Lab) -> Edit, usize, &'a [&'a str]);
      let edits: [Try<'_>; 3] = [
        (remove_rule, 0, &["end nas"]),
        (new_address, 1, &["end nas", "start nas"]),
        (remove_place, 1, &["end nas"]),
      ];
      for (edit, open, sent) in edits {
        let mut lab = Lab::new(&["nas"]);
        lab.lose_all(ARRIVED);
        assert_eq!(lab.sent(), ["start nas"]);
        let edit = edit(&lab);
        // It stops before the save.
        lab.disk.0.lock().unwrap().is_full = true;
        assert_eq!(lab.watcher.edit(lab.now, edit.clone()), Err(EditRefusal::CannotWrite));
        lab.disk.0.lock().unwrap().is_full = false;
        lab.restart();
        lab.run(30, ARRIVED);
        assert_eq!((lab.watcher.alerts().open().count(), lab.sent()), (1, Vec::new()));
        // It stops right after the save.
        let writes = lab.writes();
        lab.watcher.edit(lab.now, edit).unwrap();
        assert_eq!(lab.writes(), writes + 1);
        lab.restart();
        lab.run(30, ARRIVED);
        assert_eq!(lab.watcher.alerts().open().count(), open);
        // The old and the new address have a line each, so their order says nothing.
        let mut told = lab.sent();
        told.sort_unstable();
        assert_eq!(told, sent);
      }
    }
  }

  mod open {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_ends_after_a_restart_what_ended_meanwhile() {
      let mut lab = Lab::new(&["nas", "pi"]);
      lab.lose_all(ARRIVED);
      let started = std::mem::take(&mut lab.sent);
      lab.restart();
      // Both are still away for all that the watcher knows.
      lab.report(lab.hosts[1], Report::Lost(Cause::NoAnswer));
      lab.run(300, ARRIVED);
      assert_eq!(lab.sent(), NOTHING);
      lab.report(lab.hosts[0], Report::Reading(Snapshot::default().into()));
      lab.run(60, ARRIVED);
      assert_eq!(lab.sent, [("end nas".into(), started[0].1)]);
    }

    #[test]
    fn it_keeps_the_order_of_what_waits() {
      let mut lab = Lab::new(&["nas", "pi", "tower"]);
      lab.lose_all(OFF);
      lab.sent.clear();
      lab.restart();
      lab.run(900, ARRIVED);
      assert_eq!(lab.sent(), ["start nas", "start pi", "start tower"]);
    }

    #[test]
    fn it_repeats_only_the_message_whose_answer_it_missed() {
      let mut lab = Lab::new(&["nas", "pi"]);
      lab.lose_all(ARRIVED);
      lab.sent.clear();
      lab.report(lab.hosts[0], Report::Reading(Snapshot::default().into()));
      let jobs = lab.watcher.step(lab.now);
      lab.see(&jobs[0]);
      let first = lab.sent[0].clone();
      lab.restart();
      lab.run(60, ARRIVED);
      assert_eq!(lab.sent, [first.clone(), first]);
    }
  }

  mod step {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_goes_on_while_it_cannot_write() {
      for is_saved_in_time in [false, true] {
        let mut lab = Lab::new(&["nas"]);
        lab.disk.0.lock().unwrap().is_full = true;
        lab.lose_all(ARRIVED);
        assert_eq!((lab.sent(), lab.watcher.can_write()), (vec!["start nas".into()], false));
        let edit = Edit::Destination(ItemEdit::Add(webhook("http://box.lan/two")));
        assert!(lab.watcher.edit(lab.now, edit).is_err());
        lab.disk.0.lock().unwrap().is_full = false;
        if is_saved_in_time {
          lab.run(61, ARRIVED);
          assert!(lab.watcher.can_write());
        }
        lab.restart();
        lab.report(lab.hosts[0], Report::Lost(Cause::NoAnswer));
        lab.run(300, ARRIVED);
        // The file knows nothing of a start that it could not hold, so the alert starts once more.
        assert_eq!(lab.sent().len(), usize::from(!is_saved_in_time));
      }
    }

    #[test]
    fn it_writes_nothing_when_only_readings_come() {
      let mut lab = Lab::new(&["nas", "pi"]);
      lab.lose_all(ARRIVED);
      lab.report(lab.hosts[0], Report::Reading(Snapshot::default().into()));
      lab.run(1, ARRIVED);
      let writes = lab.writes();
      for _ in 0..60 {
        lab.report(
          lab.hosts[0],
          Report::Reading(Snapshot::default().with_load(Some([1.0; 3])).into()),
        );
        lab.run(1, ARRIVED);
      }
      assert_eq!(lab.writes(), writes);
    }
  }
}
