//! What a watcher says about itself to a Mako that may ask.

use serde::{Deserialize, Serialize};

use crate::{
  Alert, Bytes, Condition, Edit, EditRefusal, HostHealth, Item, ItemId, Reported, Rule, ServiceKind, ShownHost,
  ShownSetup, ShownSource,
};

/// Why a call to a service did not work. It holds no part of the call and none of the answer but its number.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum CallFailure {
  /// The time ran out, or the connection broke off once it was there.
  #[error("no answer in time")]
  NoAnswer,
  #[error("no connection")]
  NoConnection,
  #[error("no such address")]
  NoSuchAddress,
  /// The channel is there, and the thread in the address is not.
  #[error("no such thread")]
  NoThread,
  #[error("certificate not trusted")]
  NotTrusted,
  /// The watcher follows no redirect, since a secret would then go to another place.
  #[error("points to another address")]
  Redirect,
  #[error("answered {0}")]
  Status(u16),
}

impl CallFailure {
  /// Whether the request can have reached the other side. A message may then be there, though nobody said so.
  pub const fn may_have_arrived(self) -> bool {
    match self {
      Self::NoAnswer | Self::NoThread | Self::Redirect | Self::Status(_) => true,
      Self::NoConnection | Self::NoSuchAddress | Self::NotTrusted => false,
    }
  }
}

/// The ID that a Mako gives a change, so that both sides can speak of it later.
pub type ChangeId = Bytes<16>;

/// What came of a change to what the watcher keeps. It never holds a secret.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeResult {
  /// The watcher does not run, so nothing changed.
  NotRunning,
  Refused(EditRefusal),
  /// It is on the disk and in force.
  Saved(Saved),
}

/// How a destination does.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
  /// Messages do not arrive, and the watcher goes on trying.
  Fails,
  /// The service says that this address will never work again.
  Gone,
  NeverUsed,
  /// The key or the address is refused. The watcher tries once an hour.
  Refused,
  /// The service asked the watcher to leave it alone for a while.
  ToldToWait,
  Works,
}

/// How a destination is, as the watcher sees it. Each time is in milliseconds since 1970, by the clock of the watcher.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DestinationHealth {
  /// When a message last arrived.
  pub arrived: Option<i64>,
  pub delivery: Delivery,
  pub destination: ItemId,
  pub failing_since: Option<i64>,
  /// Why the last try failed.
  pub failure: Option<CallFailure>,
  pub lost: Option<Lost>,
  /// The end of a test did not arrive yet, so the test may still be open there.
  pub may_have_open_test: bool,
  pub next_try: Option<i64>,
  /// The last test since the watcher started, for each Mako to see.
  pub test: Option<TestState>,
  /// How many messages wait.
  pub waiting: usize,
  /// The time in the oldest one.
  pub waiting_since: Option<i64>,
}

/// What the watcher knows of a change that a Mako asked for earlier.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fate {
  /// It was never saved here, or so long ago that the watcher forgot. If `Watching::changes` went up by less than
  /// `Watching::REMEMBERED` since the Mako sent the change, it was never saved.
  NotKnown {
    /// The same number as `Watching::changes`, as it is now.
    changes: u64,
  },
  NotRunning,
  Saved {
    /// Whether somebody changed or removed the item since.
    has_moved_on: bool,
    saved: Saved,
  },
}

/// One change to what the watcher keeps, as a Mako asks for it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Instruction {
  /// Forgets how many messages never arrived at a destination.
  DismissLost(ItemId),
  /// Forgets that alerts may be open at an address that the user took away.
  DismissOldPlace(PlaceId),
  Edit(Edit),
}

/// The messages that never arrived at a destination, until the user dismisses them.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Lost {
  pub count: u64,
  /// When the last of them was given up.
  pub last: i64,
}

/// An address that the user took away from the setup, with a new address or with the whole destination.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OldPlace {
  pub id: PlaceId,
  /// How many alerts may be open there if nothing more arrives.
  pub may_be_open: usize,
  /// What the user called it.
  pub name: String,
  pub service: ServiceKind,
  /// How many ends still have to go there.
  pub to_end: usize,
  /// When the watcher gives up. It is nothing once that is over.
  pub until: Option<i64>,
}

/// One call to the outside address.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Ping {
  /// The number of an answer that counts, or why none came.
  pub answer: Result<u16, CallFailure>,
  /// When it went out, in milliseconds since 1970.
  pub at: i64,
}

/// How the calls to the outside address go. A new address starts from nothing.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Pings {
  /// When the first of the calls went out that have failed since the last good one.
  pub failing_since: Option<i64>,
  pub last: Option<Ping>,
}

impl Pings {
  pub fn add(&mut self, ping: Ping) {
    self.failing_since = ping.answer.is_err().then(|| self.failing_since.unwrap_or(ping.at));
    self.last = Some(ping);
  }
}

/// A destination with one address. With another address it is another place, though the user still calls it the same.
pub type PlaceId = Bytes<8>;

/// A change that the watcher saved.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Saved {
  /// The item that was added, changed or removed.
  pub item: ItemId,
  /// Its version after the change. It is nothing for an item that is gone, and for a notice.
  pub version: Option<u64>,
}

/// The answer to a Mako that asks for a test.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestAnswer {
  /// The setup has no such destination.
  NoDestination,
  NotRunning,
  Tested {
    /// It arrived at a service that keeps it open, and the watcher cannot write its file. If it stops now, nobody closes
    /// the test.
    may_stay_open: bool,
    result: TestResult,
  },
}

/// What came of a test.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestResult {
  /// The number of the answer.
  Arrived(u16),
  Failed(CallFailure),
  /// The address will never work again, so the destination needs another.
  Gone,
  /// The service asked to be left alone until this time, so nothing went out.
  ToldToWait(i64),
}

/// A test that is under way or over.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TestState {
  /// Somebody asked for a test while this one was under way or just over, and got this one.
  pub is_shared: bool,
  /// It is nothing while the test is under way.
  pub result: Option<TestResult>,
  pub started: i64,
}

/// Why the watcher cannot use its file. It holds no word of the error, since that can quote the file.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Unusable {
  #[error("watcher.json is damaged. To start with an empty setup, move the file away and open Mako again")]
  Damaged,
  #[error("a newer version wrote watcher.json. Update Mako, or move the file away and open Mako again")]
  Newer,
  #[error("Mako may not read watcher.json")]
  Unreadable,
}

/// How one host of the setup is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WatchedHealth {
  pub health: HostHealth,
  pub host: ItemId,
}

/// The ID of the file in which a watcher keeps its setup. It stays the same for as long as the file lives, so a Mako can
/// tell whether it still talks to the same setup.
pub type WatcherId = Bytes<16>;

/// How the watcher does.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WatcherReport {
  /// The watcher cannot use its file.
  CannotRead(Unusable),
  /// Its code failed.
  Stopped,
  Watching(Box<Watching>),
}

/// What the running watcher shows. Each time in it is by the clock of the watcher.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Watching {
  /// The newest of the open alerts, the newest first.
  pub alerts: Vec<Alert>,
  /// How many alerts are open, which can be more than `alerts` holds.
  pub all_alerts: usize,
  /// Whether the last save worked. If not, the watcher goes on from memory and takes no change.
  pub can_write: bool,
  /// How many changes the watcher has saved in this file. It only goes up.
  pub changes: u64,
  pub destinations: Vec<DestinationHealth>,
  pub hosts: Vec<WatchedHealth>,
  pub id: WatcherId,
  /// The time at the watcher when it said this, in milliseconds since 1970.
  pub now: i64,
  pub old_places: Vec<OldPlace>,
  pub pings: Pings,
  pub setup: ShownSetup,
}

impl Watching {
  /// How many open alerts a report holds at most.
  pub const ALERTS: usize = 1000;
  /// How many changes the watcher remembers, the last ones.
  pub const REMEMBERED: usize = 200;

  /// The hosts that some rule covers, which are the ones that the watcher reads.
  pub fn covered(&self) -> impl Iterator<Item = &Item<ShownHost>> {
    let rules = &self.setup.rules;
    let hosts = self.setup.hosts.iter();
    hosts.filter(move |host| rules.iter().any(|rule| rule.value().hosts().contains(host.id())))
  }

  /// The hosts that a rule is about.
  pub fn hosts_of<'a>(&'a self, rule: &'a Rule) -> impl Iterator<Item = &'a Item<ShownHost>> {
    let hosts = self.setup.hosts.iter();
    hosts.filter(move |host| rule.hosts().contains(host.id()))
  }

  /// Whether messages do not arrive at a destination now.
  pub fn is_failing(&self, destination: ItemId) -> bool {
    let health = self
      .destinations
      .iter()
      .find(|health| health.destination == destination);
    health.is_some_and(|health| !matches!(health.delivery, Delivery::NeverUsed | Delivery::Works))
  }

  /// Whether a host reports what a condition needs.
  pub fn reports(&self, host: ItemId, condition: Condition) -> Reported {
    // The watcher stops with the computer that it runs on, so it never sees that one go down.
    let is_local = |item: &Item<ShownHost>| item.id() == host && *item.value().source() == ShownSource::Local;
    if matches!(condition, Condition::HostDown { .. }) && self.setup.hosts.iter().any(is_local) {
      return Reported::No;
    }
    let health = self.hosts.iter().find(|health| health.host == host);
    health.map_or(Reported::Unknown, |host| host.health.reports.has(condition))
  }

  /// Whether nothing can ever come of a rule as it is: it covers no host, it has no destination, or no host that it
  /// covers reports what it needs.
  pub fn sends_nothing(&self, rule: &Rule) -> bool {
    let mut hosts = self.hosts_of(rule);
    !self
      .setup
      .destinations
      .iter()
      .any(|item| rule.destinations().contains(&item.id()))
      || hosts.all(|host| self.reports(host.id(), rule.condition()) == Reported::No)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn watching() -> Watching {
    Watching {
      alerts: Vec::new(),
      all_alerts: 0,
      can_write: true,
      changes: 0,
      destinations: Vec::new(),
      hosts: Vec::new(),
      id: "00000000000000000000000000000001".to_owned().try_into().unwrap(),
      now: 5,
      old_places: Vec::new(),
      pings: Pings::default(),
      setup: ShownSetup::default(),
    }
  }

  mod pings {
    use super::*;

    mod add {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_when_the_calls_began_to_fail() {
        let mut pings = Pings::default();
        let ping = |at, answer| Ping {
          answer,
          at,
        };
        let failure = Err(CallFailure::NoAnswer);
        for (at, answer, since) in [
          (1, Ok(200), None),
          (2, failure, Some(2)),
          (3, failure, Some(2)),
          (4, Ok(200), None),
        ] {
          pings.add(ping(at, answer));
          assert_eq!((pings.failing_since, pings.last), (since, Some(ping(at, answer))));
        }
      }
    }
  }

  mod watching {
    use super::*;
    use crate::{Destination, HostSource, Reports, RuleHosts, Secret, Service, WatchedHost};

    const DOWN: Condition = Condition::HostDown {
      minutes: 5,
    };

    fn health(number: u8, apps: Reported) -> WatchedHealth {
      WatchedHealth {
        health: HostHealth {
          reports: Reports {
            agent_update: Reported::Yes,
            apps,
            ..Reports::default()
          },
          ..HostHealth::default()
        },
        host: id(number),
      }
    }

    fn id(number: u8) -> ItemId {
      format!("{number:016x}").try_into().unwrap()
    }

    fn rule(hosts: RuleHosts, destinations: Vec<ItemId>, condition: Condition) -> Rule {
      Rule::new("Rule", condition, hosts, destinations, None)
    }

    /// Two hosts with an agent, of which only the second has apps, this computer, and a destination.
    fn whole() -> Watching {
      let mut watching = watching();
      let hosts = [
        ("one", "box.lan", HostSource::Agent),
        ("two", "box.lan", HostSource::Agent),
        ("desk", "", HostSource::Local),
      ];
      watching.setup.hosts = (1..)
        .zip(hosts)
        .map(|(number, (name, address, source))| Item::new(id(number), WatchedHost::new(name, address, source).shown()))
        .collect();
      watching.hosts = vec![
        health(1, Reported::No),
        health(2, Reported::Yes),
        health(3, Reported::No),
      ];
      let place = Destination::new(
        "Home",
        Service::Discord {
          address: Some(Secret::new("https://discord.com/api/webhooks/1/abc")),
        },
      );
      watching.setup.destinations.push(Item::new(id(9), place.shown()));
      watching
    }

    mod covered {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_the_hosts_of_all_rules() {
        let covered = |rules: &[RuleHosts]| {
          let mut watching = whole();
          watching.setup.rules = (20..)
            .zip(rules)
            .map(|(number, hosts)| Item::new(id(number), rule(hosts.clone(), Vec::new(), DOWN)))
            .collect();
          watching.covered().map(Item::id).collect::<Vec<_>>()
        };
        let only = |number| RuleHosts::Some(vec![id(number)]);
        assert_eq!(covered(&[]), []);
        assert_eq!(covered(&[RuleHosts::Some(Vec::new())]), []);
        assert_eq!(covered(&[only(2)]), [id(2)]);
        assert_eq!(covered(&[only(2), only(1)]), [id(1), id(2)]);
        assert_eq!(covered(&[only(2), RuleHosts::Every]), [id(1), id(2), id(3)]);
        assert_eq!(watching().covered().count(), 0);
      }
    }

    mod reports {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_says_what_each_host_reports() {
        let watching = whole();
        let apps = [1, 2].map(|number| watching.reports(id(number), Condition::AppTrouble));
        assert_eq!(apps, [Reported::No, Reported::Yes]);
        assert_eq!(watching.reports(id(4), Condition::AppTrouble), Reported::Unknown);
        // The watcher stops with the computer it runs on, so it never sees that one go down.
        let down = [1, 3].map(|number| watching.reports(id(number), DOWN));
        assert_eq!(down, [Reported::Yes, Reported::No]);
      }
    }

    mod sends_nothing {
      use super::*;

      #[test]
      fn it_looks_at_hosts_destinations_and_what_the_hosts_report() {
        let (apps, update) = (Condition::AppTrouble, Condition::Update);
        let only = |number| RuleHosts::Some(vec![id(number)]);
        let every = |condition| rule(RuleHosts::Every, vec![id(9)], condition);
        let mut watching = whole();
        assert!(!watching.sends_nothing(&every(apps)));
        assert!(!watching.sends_nothing(&rule(only(1), vec![id(9)], update)));
        assert!(watching.sends_nothing(&rule(only(1), vec![id(9)], apps)));
        assert!(watching.sends_nothing(&rule(only(3), vec![id(9)], DOWN)));
        assert!(watching.sends_nothing(&rule(RuleHosts::Every, Vec::new(), apps)));
        assert!(watching.sends_nothing(&rule(RuleHosts::Some(Vec::new()), vec![id(9)], apps)));
        // The watcher does not know yet what these hosts report.
        watching.hosts.clear();
        assert!(!watching.sends_nothing(&every(apps)));
        watching.setup.destinations.clear();
        assert!(watching.sends_nothing(&every(apps)));
        watching = whole();
        watching.setup.hosts.clear();
        assert!(watching.sends_nothing(&every(update)));
      }
    }
  }
}
