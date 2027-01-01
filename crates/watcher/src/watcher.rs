use std::cmp::Reverse;

use mako_model::{
  AlertId, ChangeId, ChangeResult, Edit, EditRefusal, Fate, Instruction, Item, ItemId, Pings, PlaceId, Saved, Setup,
  TestAnswer, Unusable, WatchedHealth, WatchedHost, WatcherId, WatcherReport, Watching,
};

use crate::{
  alerts::{Alerts, Now, Report},
  deliveries::{Deliveries, Job},
  edit::{edit, with_hosts},
  message::Outcome,
  store::{Contents, Remembered, Storage, Store},
};

/// Keeps the setup, the alerts, the messages and the file in step. It has one owner, which makes one change at a time,
/// so nothing gets between a check, a save and the moment when the change counts.
///
/// It calls nobody and never asks for the time.
pub struct Watcher {
  alerts: Alerts,
  contents: Contents,
  /// Something that goes in the file may have changed since the last save, so that `step` has to look.
  is_dirty: bool,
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
      is_dirty: true,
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

  /// Makes one change that a Mako asks for. It counts only once it is saved, together with all that follows from it.
  /// One that was saved already gets the old result, and nothing happens. So a Mako can send it again when it does not
  /// know whether the first one arrived.
  pub fn change(&mut self, now: Now, id: ChangeId, instruction: Instruction) -> ChangeResult {
    if let Some(known) = self.remembered(id) {
      return ChangeResult::Saved(known);
    }
    let result = match instruction {
      Instruction::DismissLost(destination) => {
        self.dismiss(now, id, destination, |deliveries| deliveries.dismiss_lost(destination))
      }
      Instruction::DismissOldPlace(place) => self.dismiss(now, id, place, |deliveries| deliveries.dismiss_left(place)),
      Instruction::Edit(change) => self.edit(now, id, change),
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

  /// What became of a change.
  pub fn fate(&self, change: ChangeId) -> Fate {
    let Some(saved) = self.remembered(change) else {
      return Fate::NotKnown {
        changes: self.contents.changes,
      };
    };
    Fate::Saved {
      has_moved_on: saved.version.is_some() && saved.version != version(self.setup(), saved.item),
      saved,
    }
  }

  pub const fn id(&self) -> WatcherId {
    self.contents.id
  }

  /// Takes in what a host says, and whether an alert started or ended by it. If so, call `step` right after it.
  pub fn report(&mut self, now: Now, host: ItemId, report: Report) -> bool {
    let changes = self.alerts.report(now, host, report);
    let has_changed = !changes.is_empty();
    self.is_dirty |= has_changed;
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
      changes: self.contents.changes,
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

  /// Watches the hosts of Mako from now on, which no Mako has to ask for. The alerts that no longer apply end, as after a
  /// change.
  pub fn set_hosts(&mut self, now: Now, hosts: &[Item<WatchedHost>], omitted: &[ItemId]) {
    let setup = with_hosts(&self.contents.setup, hosts, omitted);
    if setup == self.contents.setup {
      return;
    }
    let changes = self.alerts.set_setup(now, setup.clone());
    self.contents.deliveries.take_changes(now, changes);
    self.contents.deliveries.set_setup(now, &setup, self.alerts.open());
    self.contents.setup = setup;
    self.is_dirty = true;
    self.keep(now);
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
    self.is_dirty |= !changes.is_empty();
    self.contents.deliveries.take_changes(now, changes);
    let jobs = self.contents.deliveries.take(now);
    self.keep(now);
    jobs
  }

  /// Asks for a test of a destination, which `step` gives out before all else. It gives the ID for `test_answer`, or
  /// nothing if there is no such destination.
  pub fn test(&mut self, now: Now, destination: ItemId) -> Option<AlertId> {
    self.contents.deliveries.test(now, destination)
  }

  /// What came of a test, or nothing while it is under way.
  pub fn test_answer(&self, now: Now, destination: ItemId, test: AlertId) -> Option<TestAnswer> {
    let deliveries = &self.contents.deliveries;
    let result = deliveries.test_result(test)?;
    let has_open_test = deliveries
      .statuses(now)
      .any(|status| status.destination == destination && status.may_have_open_test);
    Some(TestAnswer::Tested {
      may_stay_open: has_open_test && !self.can_write(),
      result,
    })
  }

  /// Takes a notice away for every Mako. One that is gone already is no fault.
  fn dismiss(
    &mut self,
    now: Now,
    id: ChangeId,
    item: ItemId,
    dismiss: impl FnOnce(&mut Deliveries),
  ) -> Result<Saved, EditRefusal> {
    let mut contents = self.contents.clone();
    dismiss(&mut contents.deliveries);
    let saved = Saved {
      item,
      version: None,
    };
    self.put(now, contents, id, saved)?;
    Ok(saved)
  }

  fn edit(&mut self, now: Now, id: ChangeId, change: Edit) -> Result<Saved, EditRefusal> {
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
    self.put(now, contents, id, saved)?;
    self.alerts = alerts;
    Ok(saved)
  }

  /// Saves what may have changed. After a save that failed, it tries again once a minute.
  fn keep(&mut self, now: Now) {
    self.is_dirty |= self.contents.deliveries.take_has_changed() || !self.can_write();
    if self.is_dirty && self.store.may_try(now.steady) {
      note_alerts(&mut self.contents, &self.alerts);
      self.is_dirty = !self.store.save(now.steady, &self.contents);
    }
  }

  /// Saves these contents, with what became of the change that led to them, and goes on with them. Or it changes nothing.
  fn put(&mut self, now: Now, mut contents: Contents, change: ChangeId, saved: Saved) -> Result<(), EditRefusal> {
    contents.changes += 1;
    contents.remembered.push_back(Remembered {
      change,
      saved,
    });
    while contents.remembered.len() > Watching::REMEMBERED {
      contents.remembered.pop_front();
    }
    if !self.store.save(now.steady, &contents) {
      return Err(EditRefusal::CannotWrite);
    }
    self.contents = contents;
    Ok(())
  }

  fn remembered(&self, change: ChangeId) -> Option<Saved> {
    let mut all = self.contents.remembered.iter();
    all.find(|known| known.change == change).map(|known| known.saved)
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

/// Makes one change to the setup for a test.
#[cfg(test)]
impl Watcher {
  pub(crate) fn try_edit(&mut self, now: Now, change: Edit) -> Result<Saved, EditRefusal> {
    self.edit(now, ChangeId::random().unwrap(), change)
  }
}

#[cfg(test)]
mod tests {
  use std::{
    io::{ErrorKind, Result},
    sync::{Arc, Mutex},
    time::Duration,
  };

  use mako_model::{
    Alert, AlertId, CallFailure, Cause, Condition, Destination, HostSource, ItemEdit, Rule, RuleHosts, Secret, Service,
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
      let hosts: Vec<_> = hosts
        .iter()
        .map(|name| {
          let host = WatchedHost::new(name, "192.0.2.1", HostSource::Agent);
          Item::new(ItemId::random().unwrap(), host)
        })
        .collect();
      watcher.set_hosts(now, &hosts, &[]);
      let hosts = hosts.iter().map(Item::id).collect();
      let mut add = |edit| watcher.try_edit(now, edit).unwrap().item;
      let place = add(Edit::Destination(ItemEdit::Add(webhook("http://box.lan/one"))));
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
          if self.watcher.can_write() {
            // Whatever the step held for unchanged is so.
            let file = self.disk.0.lock().unwrap().file.clone();
            assert!(file == self.watcher.contents.bytes().ok(), "the file is behind");
          }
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

  mod replacement {
    use super::*;

    mod apply {
      use mako_model::{Header, Region};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{ReplaceError, Replacement, store::parse};

      fn plan(lab: &Lab, place: ItemId) -> Replacement {
        let host = ItemId::random().unwrap();
        let rule = Rule::new(
          "New",
          Condition::HostDown {
            minutes: 1,
          },
          RuleHosts::Some(vec![lab.hosts[0], host]),
          vec![place],
          None,
        );
        let destination = Destination::new(
          "Place",
          Service::Webhook {
            address: None,
            header: None,
          },
        );
        Replacement {
          destinations: vec![Item::new(place, destination)],
          hosts: lab.watcher.setup().hosts.clone(),
          omitted: vec![host],
          rules: vec![Item::new(ItemId::random().unwrap(), rule)],
        }
      }

      #[test]
      fn it_ends_an_open_alert_once_also_at_a_destination_that_goes() {
        for stays in [false, true] {
          let mut lab = Lab::new(&["nas"]);
          let outside = mako_model::Outside {
            address: Secret::new("https://example.org"),
          };
          lab
            .watcher
            .try_edit(lab.now, Edit::Outside(ItemEdit::Add(outside)))
            .unwrap();
          lab.lose_all(ARRIVED);
          let alert = lab.sent[0].1;
          lab.sent.clear();
          lab.watcher.save(lab.now);
          let old = lab.disk.read().unwrap().unwrap();
          let place = if stays { lab.place } else { ItemId::random().unwrap() };
          let next = plan(&lab, place);
          let rules = next.rules.clone();
          let bytes = next.apply(Some(&old), lab.now).unwrap();
          let before = lab.watcher.contents.clone();
          lab.disk.write(&bytes).unwrap();
          lab.restart();
          assert_eq!(lab.watcher.id(), before.id);
          assert_eq!(lab.watcher.contents.changes, before.changes + 1);
          assert_eq!(lab.watcher.setup().outside, before.setup.outside);
          assert_eq!(lab.watcher.setup().rules, rules);
          assert_eq!(lab.watcher.setup().hosts, before.setup.hosts);
          assert_eq!(lab.watcher.alerts().open().count(), 0);
          lab.run(2, ARRIVED);
          assert_eq!(lab.sent, [("end nas".into(), alert)]);
          lab.sent.clear();
          lab.lose_all(ARRIVED);
          assert_eq!(lab.watcher.alerts().open().count(), 1);
          if stays {
            assert_eq!(lab.watcher.setup().destinations, before.setup.destinations);
            assert_eq!(lab.sent(), ["start nas"]);
          } else {
            assert!(lab.watcher.setup().destinations.is_empty());
            assert!(lab.sent.is_empty());
          }
        }
      }

      #[test]
      fn it_keeps_a_secret_only_for_the_same_settings_under_the_same_id() {
        let header = |name: &str, value: Option<&str>| {
          Some(Header {
            name: name.into(),
            value: value.map(Secret::new),
          })
        };
        let hook = |address: Option<&str>, header| Service::Webhook {
          address: address.map(Secret::new),
          header,
        };
        let pager = |key: Option<&str>, region| Service::PagerDuty {
          key: key.map(Secret::new),
          region,
        };
        let key = "k".repeat(32);
        let eu = pager(Some(&key), Region::Eu);
        let plain = hook(Some("https://example.org"), None);
        let signed = hook(Some("https://example.org"), header("X-Token", Some("0000")));
        for (known, shown, fits) in [
          (&eu, pager(None, Region::Eu), true),
          (&eu, pager(None, Region::Us), false),
          (&eu, hook(None, None), false),
          (&plain, hook(None, None), true),
          (&plain, hook(None, header("X-Token", None)), false),
          (&signed, hook(None, header("X-Token", None)), true),
          (&signed, hook(None, header("X-Other", None)), false),
          (&signed, hook(None, None), false),
        ] {
          let mut lab = Lab::new(&["nas"]);
          let known = Item::new(lab.place, Destination::new("Place", known.clone()));
          lab.watcher.contents.setup.destinations = vec![known.clone()];
          let old = lab.watcher.contents.bytes().unwrap();
          let mut next = plan(&lab, lab.place);
          next.destinations[0] = Item::new(lab.place, Destination::new("Place", shown.clone()));
          match next.apply(Some(&old), lab.now) {
            Ok(bytes) => {
              let saved = parse(&bytes).unwrap().setup.destinations;
              assert!(fits && saved == [known], "{shown:?}: {saved:?}");
            }
            Err(error) => assert!(!fits && matches!(error, ReplaceError::Invalid), "{shown:?}: {error}"),
          }
        }
      }

      #[test]
      fn it_keeps_an_end_that_was_waiting_for_an_answer() {
        let mut lab = Lab::new(&["nas"]);
        lab.lose_all(ARRIVED);
        let alert = lab.sent[0].1;
        lab.report(lab.hosts[0], Report::Reading(Snapshot::default().into()));
        lab.run(1, OFF);
        assert_eq!(lab.sent(), ["start nas", "end nas"]);
        lab.watcher.save(lab.now);
        let bytes = plan(&lab, lab.place)
          .apply(lab.disk.read().unwrap().as_deref(), lab.now)
          .unwrap();
        lab.disk.write(&bytes).unwrap();
        lab.restart();
        for _ in 0..12 {
          lab.report(lab.hosts[0], Report::Reading(Snapshot::default().into()));
          lab.run(10, ARRIVED);
        }
        assert_eq!(lab.sent, [("end nas".into(), alert)]);
      }

      #[test]
      fn it_refuses_bad_plans_and_tells_bad_files_apart() {
        let lab = Lab::new(&["nas"]);
        let old = lab.disk.read().unwrap().unwrap();
        let next = || plan(&lab, lab.place);
        assert!(matches!(
          next().apply(Some(b"{"), lab.now),
          Err(ReplaceError::Old(Unusable::Damaged))
        ));
        assert!(matches!(
          next().apply(Some(br#"{"format":99}"#), lab.now),
          Err(ReplaceError::Old(Unusable::Newer))
        ));
        let mut wrong = next();
        wrong.omitted.clear();
        assert!(matches!(wrong.apply(Some(&old), lab.now), Err(ReplaceError::Invalid)));
        let mut wrong = next();
        wrong.destinations[0] = Item::new(lab.place, webhook("https://other.example"));
        assert!(matches!(wrong.apply(Some(&old), lab.now), Err(ReplaceError::Invalid)));
        let mut wrong = next();
        wrong.rules[0] = Item::new(
          lab.rule,
          Rule::new(
            "Bad",
            Condition::HostDown {
              minutes: 0,
            },
            RuleHosts::Every,
            vec![],
            None,
          ),
        );
        assert!(matches!(wrong.apply(Some(&old), lab.now), Err(ReplaceError::Invalid)));
      }

      #[test]
      fn it_starts_without_a_file_and_keeps_the_ids_that_wait() {
        let mut lab = Lab::new(&["nas"]);
        let next = plan(&lab, lab.place);
        let rules = next.rules.clone();
        let bytes = next.apply(None, lab.now).unwrap();
        lab.disk.write(&bytes).unwrap();
        lab.restart();
        assert_eq!(lab.watcher.setup().rules, rules);
        assert!(lab.watcher.setup().destinations.is_empty());
      }
    }
  }

  mod watcher {
    use super::*;

    mod change {
      use pretty_assertions::assert_eq;

      use super::*;

      fn add(name: &str) -> Instruction {
        Instruction::Edit(Edit::Destination(ItemEdit::Add(named(name, "http://192.0.2.1"))))
      }

      fn named(name: &str, address: &str) -> Destination {
        Destination::new(name, webhook(address).service().clone())
      }

      #[test]
      fn it_does_the_same_change_once_whatever_happened_since() {
        let mut lab = Lab::new(&["nas"]);
        let id = ChangeId::random().unwrap();
        let first = lab.watcher.change(lab.now, id, add("pi"));
        let ChangeResult::Saved(saved) = first else {
          panic!("{first:?}");
        };
        let count = lab.watcher.contents.changes;
        let again = |lab: &mut Lab, has_moved_on| {
          for _ in 0..2 {
            let places = lab.watcher.setup().destinations.len();
            assert_eq!(lab.watcher.change(lab.now, id, add("pi")), first);
            assert_eq!(lab.watcher.setup().destinations.len(), places);
            let fate = Fate::Saved {
              has_moved_on,
              saved,
            };
            assert_eq!(lab.watcher.fate(id), fate);
            lab.restart();
          }
        };
        again(&mut lab, false);
        assert_eq!(lab.watcher.contents.changes, count);
        // Another Mako changes the destination, and later takes it away.
        let replace = ItemEdit::Replace {
          id: saved.item,
          value: named("berry", "http://192.0.2.1"),
          version: 1,
        };
        lab.watcher.try_edit(lab.now, Edit::Destination(replace)).unwrap();
        again(&mut lab, true);
        let remove = ItemEdit::Remove {
          id: saved.item,
          rules: Vec::new(),
          version: 2,
        };
        lab.watcher.try_edit(lab.now, Edit::Destination(remove)).unwrap();
        again(&mut lab, true);
        assert_eq!(lab.watcher.setup().destinations.len(), 1);
      }

      #[test]
      fn it_keeps_a_notice_until_the_change_that_takes_it_away_is_saved() {
        let mut lab = Lab::new(&["nas"]);
        lab.lose_all(ARRIVED);
        let replace = ItemEdit::Replace {
          id: lab.place,
          value: webhook("http://box.lan/two"),
          version: 1,
        };
        lab.watcher.try_edit(lab.now, Edit::Destination(replace)).unwrap();
        // Nobody hears at the old address that the alert is over, and the watcher gives up.
        lab.run(700, OFF);
        let notices = |lab: &Lab| -> Vec<_> {
          let places = lab.watcher.contents.deliveries.old_places(lab.now);
          places.map(|place| (place.id, place.until)).collect()
        };
        let before = notices(&lab);
        let [(place, None)] = before[..] else {
          panic!("{before:?}");
        };
        let count = lab.watcher.contents.changes;
        let id = ChangeId::random().unwrap();
        let dismiss = |lab: &mut Lab| lab.watcher.change(lab.now, id, Instruction::DismissOldPlace(place));
        lab.disk.0.lock().unwrap().is_full = true;
        assert_eq!(dismiss(&mut lab), ChangeResult::Refused(EditRefusal::CannotWrite));
        assert_eq!(notices(&lab), before);
        let unknown = Fate::NotKnown {
          changes: count,
        };
        assert_eq!(lab.watcher.fate(id), unknown);
        lab.disk.0.lock().unwrap().is_full = false;
        for _ in 0..2 {
          assert!(matches!(dismiss(&mut lab), ChangeResult::Saved(_)));
          lab.restart();
          assert_eq!(notices(&lab), []);
          assert_eq!(lab.watcher.contents.changes, count + 1);
        }
      }

      #[test]
      fn it_remembers_the_last_changes_and_counts_all() {
        let mut lab = Lab::new(&[]);
        let before = lab.watcher.contents.changes;
        let ids: Vec<_> = (0..=Watching::REMEMBERED)
          .map(|_| ChangeId::random().unwrap())
          .collect();
        for id in &ids {
          lab.watcher.change(lab.now, *id, Instruction::DismissLost(lab.place));
        }
        lab.restart();
        let changes = before + ids.len() as u64;
        assert_eq!(
          lab.watcher.fate(ids[0]),
          Fate::NotKnown {
            changes,
          }
        );
        for id in &ids[1..] {
          // A notice is of no version, so nothing can move on.
          assert!(matches!(
            lab.watcher.fate(*id),
            Fate::Saved {
              has_moved_on: false,
              ..
            }
          ));
        }
        // A new file knows nothing.
        let other = Watcher::open(Disk::default(), lab.now).unwrap();
        let unknown = Fate::NotKnown {
          changes: 0,
        };
        assert_eq!(other.fate(ids[5]), unknown);
      }

      #[test]
      fn it_tries_a_change_again_that_it_did_not_save() {
        let mut lab = Lab::new(&["nas"]);
        let (full, taken) = (ChangeId::random().unwrap(), ChangeId::random().unwrap());
        let refused = lab.watcher.change(lab.now, taken, add("Place"));
        assert!(matches!(refused, ChangeResult::Refused(EditRefusal::Check(_))));
        lab.disk.0.lock().unwrap().is_full = true;
        let refused = lab.watcher.change(lab.now, full, add("pi"));
        assert_eq!(refused, ChangeResult::Refused(EditRefusal::CannotWrite));
        for id in [full, taken] {
          assert!(matches!(lab.watcher.fate(id), Fate::NotKnown { .. }));
        }
        lab.disk.0.lock().unwrap().is_full = false;
        for id in [full, taken] {
          let name = id.to_string();
          let saved = lab.watcher.change(lab.now, id, add(&name[..8]));
          assert!(matches!(saved, ChangeResult::Saved(_)), "{saved:?}");
        }
      }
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
          assert_eq!(
            lab.watcher.try_edit(lab.now, edit.clone()),
            Err(EditRefusal::CannotWrite)
          );
          lab.disk.0.lock().unwrap().is_full = false;
          lab.restart();
          lab.run(30, ARRIVED);
          assert_eq!((lab.watcher.alerts().open().count(), lab.sent()), (1, Vec::new()));
          // It stops right after the save.
          let writes = lab.writes();
          lab.watcher.try_edit(lab.now, edit).unwrap();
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
      fn it_keeps_no_queue_for_an_absent_destination() {
        let mut lab = Lab::new(&["nas", "pi"]);
        let keep_nas_up = |lab: &mut Lab| {
          for _ in 0..6 {
            lab.report(lab.hosts[0], Report::Reading(Snapshot::default().into()));
            lab.run(10, ARRIVED);
          }
        };
        lab.watcher.contents.setup.destinations.clear();
        lab.watcher.save(lab.now);
        lab.restart();
        lab.lose_all(ARRIVED);
        assert_eq!(lab.watcher.alerts().open().count(), 2);
        lab.restart();
        keep_nas_up(&mut lab);
        assert!(lab.sent.is_empty());
        let WatcherReport::Watching(report) = lab.watcher.report_on(lab.now, Pings::default()) else {
          panic!("it runs")
        };
        assert_eq!(report.all_alerts, 1);
        assert!(report.destinations.is_empty() && report.old_places.is_empty());
        let fill = ItemEdit::Replace {
          id: lab.place,
          value: webhook("http://box.lan/one"),
          version: 0,
        };
        lab.watcher.try_edit(lab.now, Edit::Destination(fill)).unwrap();
        keep_nas_up(&mut lab);
        lab.restart();
        keep_nas_up(&mut lab);
        assert_eq!(lab.sent(), ["start pi"]);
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

    mod report_on {
      use mako_model::Trouble;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_counts_all_alerts_and_gives_the_newest() {
        let mut lab = Lab::new(&["nas"]);
        let condition = Condition::Disk {
          limit: 90.0,
        };
        let rule = Rule::new("Disks", condition, RuleHosts::Every, Vec::new(), None);
        let rule = lab
          .watcher
          .try_edit(lab.now, Edit::Rule(ItemEdit::Add(rule)))
          .unwrap()
          .item;
        let count = Watching::ALERTS + 1;
        let open = (0..count).map(|number| Alert {
          host: lab.hosts[0],
          host_name: "nas".into(),
          id: AlertId::random().unwrap(),
          rule,
          rule_name: "Disks".into(),
          started: number as i64,
          trouble: Trouble::DiskFull {
            disk: number.to_string(),
            limit: 90.0,
            value: Some(95.0),
          },
        });
        lab.watcher.alerts = Alerts::restore(lab.now, lab.watcher.setup().clone(), open);
        let WatcherReport::Watching(watching) = lab.watcher.report_on(lab.now, Pings::default()) else {
          panic!("it runs");
        };
        assert_eq!(watching.all_alerts, count);
        let started: Vec<_> = watching.alerts.iter().map(|alert| alert.started).collect();
        assert_eq!(started, (1..count as i64).rev().collect::<Vec<_>>());
      }
    }

    mod set_hosts {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_ends_the_alerts_of_a_host_that_is_gone() {
        let mut lab = Lab::new(&["nas", "pi"]);
        lab.lose_all(ARRIVED);
        let started = std::mem::take(&mut lab.sent);
        let pi = lab.watcher.setup().hosts[1].clone();
        lab.watcher.set_hosts(lab.now, &[pi], &[]);
        lab.run(1, ARRIVED);
        assert_eq!(lab.sent, [("end nas".into(), started[0].1)]);
      }

      #[test]
      fn it_keeps_an_omitted_host_until_it_leaves_the_settings() {
        let mut lab = Lab::new(&["nas"]);
        let hosts = lab.watcher.setup().hosts.clone();
        let rule = |name: &str| {
          Rule::new(
            name,
            Condition::HostDown {
              minutes: 1,
            },
            RuleHosts::Some(lab.hosts.clone()),
            vec![lab.place],
            None,
          )
        };
        let replace = |name: &str, version| {
          Edit::Rule(ItemEdit::Replace {
            id: lab.rule,
            value: rule(name),
            version,
          })
        };
        lab.watcher.try_edit(lab.now, replace("Down", 1)).unwrap();
        lab.watcher.set_hosts(lab.now, &[], &lab.hosts);
        lab.watcher.save(lab.now);
        let change = replace("Away", 2);
        let add = Edit::Rule(ItemEdit::Add(rule("New")));
        lab.restart();
        lab.watcher.try_edit(lab.now, change).unwrap();
        assert!(matches!(
          lab.watcher.try_edit(lab.now, add),
          Err(EditRefusal::Gone { .. })
        ));
        lab.lose_all(ARRIVED);
        assert!(lab.sent.is_empty());
        let WatcherReport::Watching(watching) = lab.watcher.report_on(lab.now, Pings::default()) else {
          panic!("it runs")
        };
        assert!(watching.sends_nothing(watching.setup.rules[0].value()));
        lab.watcher.set_hosts(lab.now, &hosts, &[]);
        lab.lose_all(ARRIVED);
        assert_eq!(lab.sent(), ["start nas"]);
        lab.watcher.set_hosts(lab.now, &[], &lab.hosts);
        lab.watcher.set_hosts(lab.now, &[], &[]);
        assert_eq!(
          lab.watcher.setup().rules[0].value().hosts(),
          &RuleHosts::Some(Vec::new())
        );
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
          assert!(lab.watcher.try_edit(lab.now, edit).is_err());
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
      fn it_looks_at_the_file_again_only_after_a_change() {
        let mut lab = Lab::new(&["nas", "pi"]);
        lab.lose_all(OFF);
        lab.run(20, OFF);
        let writes = lab.writes();
        // A step that turned the contents into JSON would see this, and write the file.
        lab.watcher.contents.changes += 1;
        for _ in 0..10 {
          lab.now.steady += Duration::from_secs(1);
          assert!(lab.watcher.step(lab.now).is_empty());
        }
        assert_eq!(lab.writes(), writes);
        // The next try is in the file before it goes out.
        lab.now.steady += Duration::from_secs(90);
        assert_eq!(lab.watcher.step(lab.now).len(), 1);
        assert_eq!(lab.writes(), writes + 1);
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

    mod test {
      use mako_model::{Region, TestResult};
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_works_while_the_file_cannot_be_written_and_says_what_can_stay_open() {
        let mut lab = Lab::new(&[]);
        let service = Service::PagerDuty {
          key: Some(Secret::new("0".repeat(32))),
          region: Region::Us,
        };
        let pager = Edit::Destination(ItemEdit::Add(Destination::new("Pager", service)));
        let pager = lab.watcher.try_edit(lab.now, pager).unwrap().item;
        for (destination, is_full, may_stay_open) in
          [(pager, false, false), (pager, true, true), (lab.place, true, false)]
        {
          lab.disk.0.lock().unwrap().is_full = is_full;
          // Long enough for another test and for another try to save.
          lab.now.steady += Duration::from_secs(61);
          let test = lab.watcher.test(lab.now, destination).unwrap();
          let jobs = lab.watcher.step(lab.now);
          assert_eq!(jobs.len(), 1);
          assert_eq!(lab.watcher.test_answer(lab.now, destination, test), None);
          lab.watcher.done(lab.now, jobs[0].place, ARRIVED);
          let expected = TestAnswer::Tested {
            may_stay_open,
            result: TestResult::Arrived(200),
          };
          assert_eq!(lab.watcher.test_answer(lab.now, destination, test), Some(expected));
          for job in lab.watcher.step(lab.now) {
            lab.watcher.done(lab.now, job.place, ARRIVED);
          }
        }
      }
    }
  }
}
