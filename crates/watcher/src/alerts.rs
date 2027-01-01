mod reported;
mod sight;
mod track;
mod watched;

use std::{
  collections::{BTreeMap, HashMap},
  time::Duration,
};

use mako_model::{
  Alert, AlertId, Cause, Condition, HostHealth, HostSource, Item, ItemId, Rule, Setup, Snapshot, Trouble, UpdateOrders,
  WatchedHost,
};
use sight::{Facts, Side, Sight, Subject};
use track::{GAP, Track};
use watched::Watched;

/// Decides which alerts start and end. It takes in the setup, what each host reports and the time. It sends nothing,
/// reads no file and never asks for the time itself.
#[derive(Clone, Default)]
pub struct Alerts {
  /// The hosts that a rule covers.
  hosts: HashMap<ItemId, Watched>,
  /// When it last heard the time.
  last: Option<Now>,
  /// The newest release of the agent that is known.
  newest: Option<String>,
  setup: Setup,
  /// What each rule knows about each host that it covers.
  tracks: HashMap<(ItemId, ItemId), RuleTrack>,
}

impl Alerts {
  /// Goes on after a restart, with the setup and the open alerts from the file.
  pub fn restore(now: Now, setup: Setup, open: impl IntoIterator<Item = Alert>) -> Self {
    let mut alerts = Self::default();
    alerts.set_setup(now, setup);
    for alert in open {
      let (rule, host) = (alert.rule, alert.host);
      let is_covered = find(&alerts.setup.rules, rule).is_some_and(|rule| rule.hosts().contains(host));
      if is_covered && let Some(track) = alerts.tracks.get_mut(&(rule, host)) {
        let subject = Subject::of(&alert.trouble);
        track.parts.entry(subject).or_default().open = Some(alert);
      }
    }
    alerts
  }

  /// The hosts that a rule covers. The watcher reads only those, so with no rule it calls nobody.
  pub fn covered(&self) -> Vec<Item<WatchedHost>> {
    let hosts = self.setup.hosts.iter().filter(|host| self.is_covered(host.id()));
    hosts.cloned().collect()
  }

  /// How each host of the setup is, and what it reports.
  pub fn health(&self, now: Now) -> impl Iterator<Item = (ItemId, HostHealth)> {
    let hosts = self.setup.hosts.iter().filter(|host| self.is_covered(host.id()));
    hosts.filter_map(move |host| Some((host.id(), self.hosts.get(&host.id())?.health(now))))
  }

  /// Whether a rule about updates covers an agent, so that somebody has to look for the newest release.
  pub fn needs_newest(&self) -> bool {
    let is_agent = |host: &&Item<WatchedHost>| *host.value().source() == HostSource::Agent;
    self
      .setup
      .rules
      .iter()
      .filter(|rule| rule.value().condition() == Condition::Update)
      .any(|rule| {
        self
          .setup
          .hosts
          .iter()
          .filter(is_agent)
          .any(|host| rule.value().hosts().contains(host.id()))
      })
  }

  /// The alerts that are open now.
  pub fn open(&self) -> impl Iterator<Item = &Alert> {
    self
      .tracks
      .values()
      .flat_map(|track| track.parts.values())
      .filter_map(|part| part.open.as_ref())
  }

  /// Takes in what the source of a host says. One that no rule covers counts for nothing.
  pub fn report(&mut self, now: Now, host: ItemId, report: Report) -> Vec<Change> {
    self.keep_time(now);
    let Some(watched) = self.hosts.get_mut(&host) else {
      return Vec::new();
    };
    watched.take(now, &report);
    self.look(now, Some(host), Some(&report))
  }

  /// Takes in the newest release of the agent. The next reading of each agent is held against it.
  pub fn set_newest(&mut self, version: String) {
    self.newest = Some(version);
  }

  /// Watches what this setup says from now on. An alert whose rule or host no longer covers it ends at once, and one
  /// that still holds stays the same alert.
  pub fn set_setup(&mut self, now: Now, setup: Setup) -> Vec<Change> {
    self.keep_time(now);
    let mut changes = Vec::new();
    let old = std::mem::replace(&mut self.setup, setup);
    let mut known = std::mem::take(&mut self.hosts);
    let mut hosts = HashMap::new();
    // Nobody reads the others, so what one of them said last can be wrong by the time that a rule covers it again.
    for host in self.setup.hosts.iter().filter(|host| self.is_covered(host.id())) {
      let before = find(&old.hosts, host.id());
      let watched = known.remove(&host.id()).filter(|_| {
        // What a host said at another address, or with another source, says nothing about this one.
        before.is_some_and(|before| {
          before.address() == host.value().address() && is_same_kind(before.source(), host.value().source())
        })
      });
      let mut watched = watched.unwrap_or_else(|| Watched::new(now));
      if before.is_some_and(|before| before.source() != host.value().source()) {
        // The login may work now.
        watched.start_again();
      }
      hosts.insert(host.id(), watched);
    }
    self.hosts = hosts;
    for ((rule_id, host_id), mut track) in std::mem::take(&mut self.tracks) {
      let rule = find(&self.setup.rules, rule_id).filter(|rule| rule.hosts().contains(host_id));
      let host = find(&self.setup.hosts, host_id);
      let before = find(&old.hosts, host_id);
      let (Some(rule), Some(host), Some(before)) = (rule, host, before) else {
        track.end_all(now, &mut changes);
        continue;
      };
      let is_same_alert = is_same_kind(before.source(), host.source())
        && find(&old.rules, rule_id).is_some_and(|old| old.condition().is_same_trouble(rule.condition()));
      if !is_same_alert {
        track.end_all(now, &mut changes);
        continue;
      }
      if before.address() != host.address() {
        track.forget_time(now);
        track.parts.values_mut().for_each(|part| part.last = None);
      }
      if find(&old.rules, rule_id).is_some_and(|old| old.condition() != rule.condition()) {
        track.forget_time(now);
        track.set_condition(now, rule.condition(), &mut changes);
      }
      for alert in track.parts.values_mut().filter_map(|part| part.open.as_mut()) {
        alert.host_name.clone_from(host.name());
        alert.rule_name.clone_from(rule.name());
      }
      self.tracks.insert((rule_id, host_id), track);
    }
    changes.append(&mut self.look(now, None, None));
    changes
  }

  /// Lets time pass. Call it at least every few seconds, since a host that is down says nothing.
  pub fn step(&mut self, now: Now) -> Vec<Change> {
    self.keep_time(now);
    self.look(now, None, None)
  }

  fn is_covered(&self, host: ItemId) -> bool {
    self.setup.rules.iter().any(|rule| rule.value().hosts().contains(host))
  }

  /// Starts all counting at zero after a gap on either clock. The computer of the watcher slept, or somebody set its
  /// clock forward, and on some systems the two look alike. The hosts did nothing wrong meanwhile.
  fn keep_time(&mut self, now: Now) {
    let has_gap = self.last.replace(now).is_some_and(|last| {
      let wall = u64::try_from(now.wall.saturating_sub(last.wall)).unwrap_or_default();
      now.steady.saturating_sub(last.steady).max(Duration::from_millis(wall)) >= GAP
    });
    if has_gap {
      self.hosts.values_mut().for_each(|host| host.forget_time(now));
      self.tracks.values_mut().for_each(|track| track.forget_time(now));
    }
  }

  /// Holds the hosts against the rules that cover them: one host or all, and with or without a new report.
  fn look(&mut self, now: Now, only: Option<ItemId>, report: Option<&Report>) -> Vec<Change> {
    let snapshot = match report {
      Some(Report::Reading(snapshot)) => Some(&**snapshot),
      _ => None,
    };
    let is_here = matches!(report, Some(Report::Reading(_) | Report::Slow));
    let mut changes = Vec::new();
    for host in self
      .setup
      .hosts
      .iter()
      .filter(|host| only.is_none_or(|only| host.id() == only))
    {
      let Some(watched) = self.hosts.get(&host.id()) else {
        continue;
      };
      for rule in self
        .setup
        .rules
        .iter()
        .filter(|rule| rule.value().hosts().contains(host.id()))
      {
        let track = self
          .tracks
          .entry((rule.id(), host.id()))
          .or_insert_with(|| RuleTrack::new(now));
        let mut look = Look {
          changes: &mut changes,
          host,
          is_here,
          newest: self.newest.as_deref(),
          now,
          rule,
          snapshot,
          track,
          watched,
        };
        look.take();
      }
    }
    changes
  }
}

/// An alert that started or ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
  /// The facts as they are now. An end has no value when none caused it.
  pub alert: Alert,
  /// When it happened, by the clock of the system.
  pub at: i64,
  pub is_end: bool,
}

impl Change {
  const fn end(alert: Alert, now: Now) -> Self {
    Self {
      alert,
      at: now.wall,
      is_end: true,
    }
  }
}

/// One host held against one rule.
struct Look<'a> {
  changes: &'a mut Vec<Change>,
  host: &'a Item<WatchedHost>,
  /// Whether the host answered just now, with a reading or without.
  is_here: bool,
  newest: Option<&'a str>,
  now: Now,
  rule: &'a Item<Rule>,
  /// The reading that the host sent just now.
  snapshot: Option<&'a Snapshot>,
  track: &'a mut RuleTrack,
  watched: &'a Watched,
}

impl Look<'_> {
  fn end(&mut self, subject: &Subject, value: Option<f64>) {
    let Some(mut alert) = self.track.parts.remove(subject).and_then(|part| part.open) else {
      return;
    };
    alert.trouble.set_value(value);
    self.changes.push(Change::end(alert, self.now));
  }

  /// Counts how long one thing is on this side of the limit, and starts or ends its alert once that is long enough.
  fn see(&mut self, subject: Subject, sight: Sight) {
    let track = self.track.parts.entry(subject.clone()).or_default();
    let is_open = track.open.is_some();
    track.last = sight.trouble.value().or(track.last);
    if track.held(self.now.steady, sight.side) < sight.wait || is_open == (sight.side == Side::Over) {
      return;
    }
    if is_open {
      self.end(&subject, sight.trouble.value());
    } else {
      self.start(subject, sight.trouble);
    }
  }

  fn start(&mut self, subject: Subject, trouble: Trouble) {
    let alert = Alert {
      host: self.host.id(),
      host_name: self.host.value().name().clone(),
      id: AlertId::random().expect("the system gives random numbers"),
      rule: self.rule.id(),
      rule_name: self.rule.value().name().clone(),
      started: self.now.wall,
      trouble,
    };
    self.track.parts.entry(subject).or_default().open = Some(alert.clone());
    self.changes.push(Change {
      alert,
      at: self.now.wall,
      is_end: false,
    });
  }

  fn take(&mut self) {
    match (self.rule.value().condition(), self.snapshot) {
      (
        Condition::HostDown {
          minutes,
        },
        _,
      ) => self.take_host_down(minutes),
      (condition, Some(snapshot)) => {
        let facts = Facts {
          agent: self.watched.agent.as_ref(),
          newest: self.newest,
          snapshot,
        };
        let Some(mut sights) = sight::all(condition, facts) else {
          return;
        };
        for (subject, track) in &self.track.parts {
          if let Some(alert) = &track.open
            && !sights.contains_key(subject)
          {
            sights.insert(subject.clone(), Sight::gone(alert.trouble.clone()));
          }
        }
        for (subject, sight) in sights {
          self.see(subject, sight);
        }
        // Only the one value of a rule counts towards a start. A thing on a host starts an alert at once.
        self
          .track
          .parts
          .retain(|subject, track| track.open.is_some() || *subject == Subject::Value);
      }
      // While a host is down, nobody knows how it is.
      (_, None) => {}
    }
  }

  fn take_host_down(&mut self, minutes: u32) {
    let is_open = self.track.is_open(&Subject::Host);
    if self.is_here {
      self.end(&Subject::Host, None);
    } else if !is_open && let Some(reason) = self.watched.down(self.now, self.track.since, minutes) {
      self.start(
        Subject::Host,
        Trouble::HostDown {
          reason,
        },
      );
    }
  }
}

/// The time by two clocks. The one of the system goes into messages and can jump. The other one never goes back, so all
/// counting uses that.
#[derive(Clone, Copy, Debug, Default)]
pub struct Now {
  /// The time since some moment in the past, which stays the same moment while the watcher runs.
  pub steady: Duration,
  /// Milliseconds since 1970.
  pub wall: i64,
}

/// What the source of a host says about it. No error text fits in here.
#[derive(Clone, Debug)]
pub enum Report {
  /// An agent said this about itself. It comes before the readings of each connection.
  Agent {
    orders: Option<UpdateOrders>,
    version: String,
  },
  /// Whether the agent installs an update now, after which it goes away for a moment.
  Installing(bool),
  Lost(Cause),
  Reading(Box<Snapshot>),
  /// Its agent answers, and takes long to read the host.
  Slow,
}

/// What a rule knows about one host.
#[derive(Clone)]
struct RuleTrack {
  parts: BTreeMap<Subject, Track>,
  /// Since when this rule covers this host.
  since: Duration,
}

impl RuleTrack {
  const fn new(now: Now) -> Self {
    Self {
      parts: BTreeMap::new(),
      since: now.steady,
    }
  }

  /// Ends each open alert, since the rule no longer covers it. No value caused that.
  fn end_all(self, now: Now, changes: &mut Vec<Change>) {
    for mut alert in self.parts.into_values().filter_map(|part| part.open) {
      alert.trouble.set_value(None);
      changes.push(Change::end(alert, now));
    }
  }

  /// Starts all counting at zero. Open alerts stay open.
  fn forget_time(&mut self, now: Now) {
    self.since = now.steady;
    self.parts.values_mut().for_each(Track::forget_time);
  }

  fn is_open(&self, subject: &Subject) -> bool {
    self.parts.get(subject).is_some_and(|part| part.open.is_some())
  }

  /// Holds the open alerts against another limit or time of the same rule.
  fn set_condition(&mut self, now: Now, condition: Condition, changes: &mut Vec<Change>) {
    self.parts.retain(|_, part| {
      let Some(alert) = &mut part.open else {
        return true;
      };
      let limit = alert.trouble.set_condition(condition);
      // Without a new limit or a last value, the next readings tell.
      if let (Some(limit), Some(last)) = (limit, part.last)
        && last <= limit
      {
        alert.trouble.set_value(Some(last));
        changes.push(Change::end(alert.clone(), now));
        return false;
      }
      true
    });
  }
}

fn find<T>(items: &[Item<T>], id: ItemId) -> Option<&T> {
  items.iter().find(|item| item.id() == id).map(Item::value)
}

fn is_same_kind(left: &HostSource, right: &HostSource) -> bool {
  std::mem::discriminant(left) == std::mem::discriminant(right)
}

const fn minutes_long(minutes: u32) -> Duration {
  Duration::from_secs(minutes as u64 * 60)
}

#[cfg(test)]
mod tests {
  use mako_model::RuleHosts;

  use super::*;

  const NONE: [String; 0] = [];

  /// Watches made-up hosts with a clock that a test moves.
  struct Lab {
    alerts: Alerts,
    now: Now,
    setup: Setup,
  }

  impl Lab {
    /// Watches one agent.
    fn new() -> Self {
      let mut lab = Self {
        alerts: Alerts::default(),
        now: Now {
          steady: Duration::from_secs(1000),
          wall: 1_800_000_000_000,
        },
        setup: Setup::default(),
      };
      lab.add_host(1);
      lab
    }

    fn add_host(&mut self, number: u8) {
      let host = WatchedHost::new(&format!("host-{number}"), "192.0.2.1", HostSource::Agent);
      self.setup.hosts.push(Item::new(id(number), host));
      assert_eq!(self.apply(), NONE);
    }

    /// Adds a rule for every host.
    fn add_rule(&mut self, number: u8, condition: Condition) {
      let rule = Rule::new(&format!("rule-{number}"), condition, RuleHosts::Every, Vec::new(), None);
      self.setup.rules.push(Item::new(id(number), rule));
      assert_eq!(self.apply(), NONE);
    }

    /// Puts the setup in force.
    fn apply(&mut self) -> Vec<String> {
      let changes = self.alerts.set_setup(self.now, self.setup.clone());
      self.tell(&changes)
    }

    fn lose(&mut self, cause: Cause) -> Vec<String> {
      self.report(Report::Lost(cause))
    }

    /// Lets so many seconds pass, one by one.
    fn pass(&mut self, seconds: u64) -> Vec<String> {
      self.pass_with(seconds, |_, _| None)
    }

    /// Lets so many seconds pass. In each of them the first host may say something.
    fn pass_with(&mut self, seconds: u64, mut say: impl FnMut(&Self, u64) -> Option<Report>) -> Vec<String> {
      let mut told = Vec::new();
      for second in 1..=seconds {
        self.now.steady += Duration::from_secs(1);
        self.now.wall += 1000;
        let changes = self.alerts.step(self.now);
        told.extend(self.tell(&changes));
        if let Some(report) = say(self, second) {
          told.extend(self.report(report));
        }
      }
      told
    }

    fn read(&mut self, snapshot: Snapshot) -> Vec<String> {
      self.report(Report::Reading(Box::new(snapshot)))
    }

    fn report(&mut self, report: Report) -> Vec<String> {
      let changes = self.alerts.report(self.now, id(1), report);
      self.tell(&changes)
    }

    /// Says what started and ended in few words, and checks what holds for each change.
    fn tell(&self, changes: &[Change]) -> Vec<String> {
      changes
        .iter()
        .map(|change| {
          assert_eq!(change.at, self.now.wall);
          let is_open = self.alerts.open().any(|alert| alert.id == change.alert.id);
          assert_eq!(is_open, !change.is_end);
          let word = if change.is_end { "end" } else { "start" };
          format!("{word} {}", words(&change.alert.trouble))
        })
        .collect()
    }
  }

  fn id(number: u8) -> ItemId {
    format!("{number:016x}").try_into().unwrap()
  }

  fn words(trouble: &Trouble) -> String {
    let shown = |value: &Option<f64>| value.map_or("?".into(), |value| value.to_string());
    match trouble {
      Trouble::AgentUpdate {
        current,
        newest,
      } => format!("agent {current} to {newest}"),
      Trouble::AppCrashed {
        app,
      } => format!("{app} crashed"),
      Trouble::AppNeedsAction {
        app,
      } => format!("{app} needs action"),
      Trouble::AppUpdate {
        app,
        current,
        newest,
      } => format!("{app} {current:?} to {newest:?}"),
      Trouble::DiskFull {
        disk,
        limit,
        value,
      } => format!("{disk} over {limit}: {}", shown(value)),
      Trouble::HostDown {
        reason,
      } => format!("down: {reason:?}"),
      Trouble::Metric {
        limit,
        metric,
        minutes,
        value,
      } => format!("{metric:?} over {limit} for {minutes}: {}", shown(value)),
      Trouble::Temperature {
        limit,
        minutes,
        sensor,
        value,
      } => format!("{sensor:?} over {limit} °C for {minutes}: {}", shown(value)),
    }
  }

  mod alerts {
    use super::*;

    mod health {
      use mako_model::Contact;
      use pretty_assertions::assert_eq;

      use super::*;

      fn health(lab: &Lab) -> HostHealth {
        lab.alerts.health(lab.now).next().unwrap().1
      }

      /// Watches one agent that a rule covers.
      fn lab() -> Lab {
        let mut lab = Lab::new();
        lab.add_rule(
          9,
          Condition::HostDown {
            minutes: 60,
          },
        );
        lab
      }

      fn told(lab: &Lab) -> (Contact, Option<i64>) {
        let health = health(lab);
        (health.contact, health.lost_since)
      }

      #[test]
      fn it_gives_a_restart_two_minutes() {
        let mut lab = lab();
        lab.read(Snapshot::default());
        let read = lab.now.wall;
        lab.report(Report::Installing(true));
        lab.pass(5);
        let left = Some(lab.now.wall);
        lab.lose(Cause::NoAnswer);
        assert_eq!(told(&lab), (Contact::Restarting, left));
        lab.pass(119);
        lab.lose(Cause::NoAnswer);
        assert_eq!(told(&lab), (Contact::Restarting, left));
        lab.pass(1);
        assert_eq!(told(&lab), (Contact::NoAnswer, left));
        assert_eq!(health(&lab).last_reading, Some(read));
        lab.read(Snapshot::default());
        assert_eq!(told(&lab), (Contact::Connected, None));
      }

      #[test]
      fn it_says_nothing_of_a_host_that_no_rule_covers() {
        let mut lab = Lab::new();
        assert_eq!(lab.alerts.health(lab.now).count(), 0);
        assert!(lab.alerts.covered().is_empty());
        lab.add_rule(
          9,
          Condition::HostDown {
            minutes: 60,
          },
        );
        assert_eq!(lab.alerts.health(lab.now).count(), 1);
        assert_eq!(lab.alerts.covered(), lab.setup.hosts);
      }

      #[test]
      fn it_starts_anew_when_a_rule_covers_the_host_again() {
        for report in [Report::Lost(Cause::SshLoginRefused), Report::Reading(Box::default())] {
          let mut lab = Lab::new();
          lab.add_rule(8, Condition::AppTrouble);
          assert_eq!(lab.report(report.clone()), NONE);
          assert_ne!(health(&lab).contact, Contact::Waiting);
          lab.setup.rules.clear();
          assert_eq!(lab.apply(), NONE);
          // A last word that was still on its way.
          assert_eq!(lab.report(report), NONE);
          lab.add_rule(
            9,
            Condition::HostDown {
              minutes: 60,
            },
          );
          assert_eq!(health(&lab), HostHealth::default());
          assert_eq!(lab.pass(60), NONE);
        }
      }

      #[test]
      fn it_waits_for_the_first_contact_also_after_a_change() {
        let mut lab = lab();
        assert_eq!(health(&lab), HostHealth::default());
        lab.lose(Cause::KeyRefused);
        assert_eq!(told(&lab), (Contact::KeyRefused, Some(lab.now.wall)));
        lab.setup.hosts[0] = Item::new(id(1), WatchedHost::new("other", "192.0.2.1", HostSource::Agent));
        lab.apply();
        assert_eq!(health(&lab).contact, Contact::KeyRefused);
        lab.setup.hosts[0] = Item::new(id(1), WatchedHost::new("other", "192.0.2.2", HostSource::Agent));
        lab.apply();
        assert_eq!(health(&lab), HostHealth::default());
      }
    }

    mod keep_time {
      use mako_model::RuleMetric;
      use pretty_assertions::assert_eq;

      use super::*;

      const HOUR: i64 = 3600;

      /// Moves the two clocks by so many seconds, each its own way.
      fn jump(lab: &mut Lab, steady: i64, wall: i64) -> Vec<String> {
        lab.now.steady += Duration::from_secs(steady.unsigned_abs());
        lab.now.wall += wall * 1000;
        let changes = lab.alerts.step(lab.now);
        lab.tell(&changes)
      }

      fn lab() -> Lab {
        let mut lab = Lab::new();
        let metric = RuleMetric::Cpu;
        lab.add_rule(
          8,
          Condition::Metric {
            limit: 50.0,
            metric,
            minutes: 1,
          },
        );
        lab.add_rule(
          9,
          Condition::HostDown {
            minutes: 1,
          },
        );
        lab
      }

      /// Lets seconds pass, with a reading every ten of them. The clock of the host is a day behind.
      fn stay(lab: &mut Lab, seconds: u64, percent: f64) -> Vec<String> {
        lab.pass_with(seconds, |lab, second| {
          let snapshot = Snapshot::default()
            .with_at(lab.now.wall - 24 * HOUR * 1000)
            .with_cpu(percent);
          second.is_multiple_of(10).then(|| Report::Reading(Box::new(snapshot)))
        })
      }

      #[test]
      fn it_counts_from_zero_after_a_gap_on_either_clock() {
        for (steady, wall) in [(HOUR, HOUR), (0, HOUR), (HOUR, 0), (30, 1), (1, 30)] {
          // Towards a start, and then towards an end.
          let mut lab = lab();
          assert_eq!(stay(&mut lab, 60, 95.0), NONE);
          assert_eq!(jump(&mut lab, steady, wall), NONE);
          assert_eq!(stay(&mut lab, 60, 95.0), NONE);
          assert_eq!(stay(&mut lab, 10, 95.0), ["start Cpu over 50 for 1: 95"]);
          assert_eq!(jump(&mut lab, steady, wall), NONE);
          assert_eq!(stay(&mut lab, 60, 10.0), NONE);
          assert_eq!(jump(&mut lab, steady, wall), NONE);
          assert_eq!(stay(&mut lab, 60, 10.0), NONE);
          assert_eq!(stay(&mut lab, 10, 10.0), ["end Cpu over 50 for 1: 10"]);
          // A host that is silent.
          lab.lose(Cause::NoAnswer);
          assert_eq!(lab.pass(50), NONE);
          assert_eq!(jump(&mut lab, steady, wall), NONE);
          assert_eq!(lab.pass(59), NONE);
          assert_eq!(lab.pass(1), ["start down: NoAnswer"]);
          assert_eq!(jump(&mut lab, steady, wall), NONE);
          lab.read(Snapshot::default());
          // An agent that restarts after an update.
          lab.report(Report::Installing(true));
          lab.lose(Cause::NoAnswer);
          assert_eq!(lab.pass(110), NONE);
          assert_eq!(jump(&mut lab, steady, wall), NONE);
          assert_eq!(lab.pass(119), NONE);
          assert_eq!(lab.pass(1), ["start down: NoAnswer"]);
        }
      }

      #[test]
      fn it_goes_on_counting_when_the_clock_of_the_system_goes_back() {
        let mut lab = lab();
        assert_eq!(stay(&mut lab, 60, 95.0), NONE);
        assert_eq!(jump(&mut lab, 0, -24 * HOUR), NONE);
        assert_eq!(stay(&mut lab, 10, 95.0), ["start Cpu over 50 for 1: 95"]);
        assert_eq!(stay(&mut lab, 60, 10.0), NONE);
        assert_eq!(jump(&mut lab, 0, -24 * HOUR), NONE);
        assert_eq!(stay(&mut lab, 10, 10.0), ["end Cpu over 50 for 1: 10"]);
        lab.lose(Cause::NoAnswer);
        assert_eq!(lab.pass(50), NONE);
        assert_eq!(jump(&mut lab, 0, -24 * HOUR), NONE);
        assert_eq!(lab.pass(10), ["start down: NoAnswer"]);
        lab.read(Snapshot::default());
        lab.report(Report::Installing(true));
        lab.lose(Cause::NoAnswer);
        assert_eq!(lab.pass(60), NONE);
        assert_eq!(jump(&mut lab, 0, -24 * HOUR), NONE);
        assert_eq!(lab.pass(59), NONE);
        assert_eq!(lab.pass(1), ["start down: NoAnswer"]);
      }
    }

    mod needs_newest {
      use super::*;

      #[test]
      fn it_needs_the_newest_release_only_for_an_agent_in_such_a_rule() {
        let mut lab = Lab::new();
        assert!(!lab.alerts.needs_newest());
        lab.add_rule(8, Condition::AppTrouble);
        assert!(!lab.alerts.needs_newest());
        lab.add_rule(9, Condition::Update);
        assert!(lab.alerts.needs_newest());
        lab.setup.hosts[0] = Item::new(id(1), WatchedHost::new("host-1", "192.0.2.1", HostSource::Ssh));
        lab.apply();
        assert!(!lab.alerts.needs_newest());
      }
    }

    mod report {
      use super::*;

      mod app_trouble {
        use mako_model::{App, AppState, Tasks};
        use pretty_assertions::assert_eq;

        use super::*;

        fn app(name: &str, state: AppState, needs_action: bool) -> App {
          App::default()
            .with_name(name.into())
            .with_state(state)
            .with_action_required(needs_action)
        }

        fn lab() -> Lab {
          let mut lab = Lab::new();
          lab.add_rule(9, Condition::AppTrouble);
          lab
        }

        fn list(apps: &[App]) -> Snapshot {
          Snapshot::default()
            .with_apps_known(true)
            .with_can_need_action(true)
            .with_tasks(Tasks::Apps(apps.to_vec()))
        }

        /// Lets seconds pass, with this reading every ten of them.
        fn stay(lab: &mut Lab, seconds: u64, snapshot: &Snapshot) -> Vec<String> {
          lab.pass_with(seconds, |_, second| {
            second
              .is_multiple_of(10)
              .then(|| Report::Reading(Box::new(snapshot.clone())))
          })
        }

        #[test]
        fn it_ends_after_five_minutes_in_a_row_without_the_trouble() {
          let mut lab = lab();
          let bad = list(&[app("photos", AppState::Crashed, true)]);
          assert_eq!(
            stay(&mut lab, 10, &bad),
            ["start photos crashed", "start photos needs action"]
          );
          let half = list(&[app("photos", AppState::Running, true)]);
          for _ in 0..5 {
            assert_eq!(stay(&mut lab, 300, &half), NONE);
            assert_eq!(stay(&mut lab, 10, &bad), NONE);
          }
          assert_eq!(stay(&mut lab, 310, &half), ["end photos crashed"]);
          let good = list(&[app("photos", AppState::Running, false)]);
          assert_eq!(stay(&mut lab, 310, &good), ["end photos needs action"]);
        }

        #[test]
        fn it_ends_when_the_app_or_all_of_truenas_is_gone() {
          for after in [list(&[]), Snapshot::default()] {
            let mut lab = lab();
            stay(&mut lab, 10, &list(&[app("photos", AppState::Crashed, false)]));
            assert_eq!(stay(&mut lab, 300, &after), NONE);
            assert_eq!(stay(&mut lab, 10, &after), ["end photos crashed"]);
          }
        }

        #[test]
        fn it_leaves_out_what_is_no_app_with_a_name() {
          let mut lab = lab();
          let crashed = |name| app(name, AppState::Crashed, false);
          let snapshot = list(&[
            crashed(""),
            crashed("photos"),
            app("photos", AppState::Running, false),
            crashed("photos"),
          ])
          .with_containers(Some(vec![crashed("box")]));
          assert_eq!(lab.read(snapshot), ["start photos crashed"]);
          // This TrueNAS cannot say that an app needs action.
          let old = list(&[app("music", AppState::Running, true)]).with_can_need_action(false);
          assert_eq!(lab.read(old), NONE);
        }

        #[test]
        fn it_waits_until_the_list_is_known() {
          let mut lab = lab();
          let bad = list(&[app("photos", AppState::Crashed, false)]);
          stay(&mut lab, 10, &bad);
          lab.lose(Cause::NoAnswer);
          assert_eq!(lab.pass(3600), NONE);
          let unknown = list(&[]).with_apps_known(false);
          assert_eq!(stay(&mut lab, 3600, &unknown), NONE);
          assert_eq!(stay(&mut lab, 10, &bad), NONE);
          let early = bad.with_apps_known(false);
          let mut other = super::app_trouble::lab();
          assert_eq!(stay(&mut other, 3600, &early), NONE);
        }
      }

      mod disk {
        use mako_model::Volume;
        use pretty_assertions::assert_eq;

        use super::*;

        fn lab() -> Lab {
          let mut lab = Lab::new();
          lab.add_rule(
            9,
            Condition::Disk {
              limit: 90.0,
            },
          );
          lab
        }

        /// Lets seconds pass, with these disks and how full they are in a reading every ten of them.
        fn stay(lab: &mut Lab, seconds: u64, disks: &[(&str, u64)]) -> Vec<String> {
          let volumes: Vec<Volume> = disks
            .iter()
            .map(|(name, percent)| Volume::new(*name, *percent, 100))
            .collect();
          lab.pass_with(seconds, |_, second| {
            let snapshot = Snapshot::default().with_volumes(volumes.clone());
            second.is_multiple_of(10).then(|| Report::Reading(Box::new(snapshot)))
          })
        }

        #[test]
        fn it_ends_after_five_minutes_in_a_row_at_the_limit() {
          let mut lab = lab();
          assert_eq!(stay(&mut lab, 10, &[("/srv", 91)]), ["start /srv over 90: 91"]);
          for _ in 0..5 {
            assert_eq!(stay(&mut lab, 300, &[("/srv", 90)]), NONE);
            assert_eq!(stay(&mut lab, 10, &[("/srv", 95)]), NONE);
          }
          assert_eq!(stay(&mut lab, 300, &[("/srv", 90)]), NONE);
          assert_eq!(stay(&mut lab, 10, &[("/srv", 89)]), ["end /srv over 90: 89"]);
        }

        #[test]
        fn it_ends_without_a_value_when_the_disk_is_gone() {
          let mut lab = lab();
          stay(&mut lab, 10, &[("tank", 95), ("C:\\", 96)]);
          assert_eq!(stay(&mut lab, 300, &[("C:\\", 96)]), NONE);
          // It is back in time.
          assert_eq!(stay(&mut lab, 10, &[("tank", 95), ("C:\\", 96)]), NONE);
          assert_eq!(stay(&mut lab, 300, &[("C:\\", 96)]), NONE);
          assert_eq!(stay(&mut lab, 10, &[("C:\\", 96)]), ["end tank over 90: ?"]);
        }

        #[test]
        fn it_looks_at_each_disk_by_itself() {
          let mut lab = lab();
          let volumes = vec![
            Volume::new("/", 99, 100),
            Volume::new("/media", 0, 100_000),
            Volume::new("/none", 5, 0),
            Volume::new("/twice", 1, 100),
            Volume::new("/twice", 92, 100),
            Volume::new("/twice", 3, 100),
          ];
          let snapshot = Snapshot::default().with_volumes(volumes);
          assert!(snapshot.reading().disk().unwrap() < 1.0);
          assert_eq!(lab.read(snapshot), ["start / over 90: 99", "start /twice over 90: 92"]);
        }

        #[test]
        fn it_waits_while_the_host_is_down() {
          let mut lab = lab();
          stay(&mut lab, 10, &[("/", 95)]);
          assert_eq!(stay(&mut lab, 290, &[("/", 10)]), NONE);
          lab.lose(Cause::NoAnswer);
          assert_eq!(lab.pass(3600), NONE);
          assert_eq!(stay(&mut lab, 300, &[("/", 10)]), NONE);
          assert_eq!(stay(&mut lab, 10, &[("/", 10)]), ["end / over 90: 10"]);
        }
      }

      mod metric {
        use mako_model::{Gpu, Latency, RuleMetric, Sensor};
        use pretty_assertions::assert_eq;

        use super::*;

        fn busy(percent: f64) -> Option<Report> {
          Some(Report::Reading(Box::new(Snapshot::default().with_cpu(percent))))
        }

        fn cpu(limit: f64, minutes: u32) -> Condition {
          Condition::Metric {
            limit,
            metric: RuleMetric::Cpu,
            minutes,
          }
        }

        fn lab(condition: Condition) -> Lab {
          let mut lab = Lab::new();
          lab.add_rule(9, condition);
          lab
        }

        /// Lets seconds pass, with a reading every ten of them.
        fn stay(lab: &mut Lab, seconds: u64, percent: f64) -> Vec<String> {
          lab.pass_with(seconds, |_, second| {
            second.is_multiple_of(10).then(|| busy(percent)).flatten()
          })
        }

        #[test]
        fn it_ends_after_the_same_time_at_or_under_the_limit() {
          let mut lab = lab(cpu(90.0, 5));
          assert_eq!(stay(&mut lab, 310, 95.0), ["start Cpu over 90 for 5: 95"]);
          let id = lab.alerts.open().next().unwrap().id;
          // It moves around the limit for an hour.
          for _ in 0..12 {
            assert_eq!(stay(&mut lab, 290, 90.0), NONE);
            assert_eq!(stay(&mut lab, 10, 91.0), NONE);
          }
          assert_eq!(lab.alerts.open().next().unwrap().id, id);
          assert_eq!(stay(&mut lab, 300, 90.0), NONE);
          assert_eq!(stay(&mut lab, 10, 40.0), ["end Cpu over 90 for 5: 40"]);
        }

        #[test]
        fn it_ends_without_a_value_when_the_host_lost_it() {
          let mut lab = lab(Condition::Temperature {
            limit: 80.0,
            minutes: 1,
            sensor: Sensor::Gpu,
          });
          let hot = |_: &Lab, second: u64| {
            let gpus = vec![
              Gpu::new("cool", 100.0).with_temperature(Some(40.0)),
              Gpu::new("hot", 0.0).with_temperature(Some(85.5)),
              Gpu::new("mute", 0.0),
            ];
            let snapshot = Snapshot::default().with_gpus(gpus);
            second.is_multiple_of(10).then(|| Report::Reading(Box::new(snapshot)))
          };
          assert_eq!(lab.pass_with(70, hot), ["start Gpu over 80 °C for 1: 85.5"]);
          assert_eq!(stay(&mut lab, 60, 0.0), NONE);
          // The host was away for a while, so that time does not count.
          assert_eq!(lab.pass(30), NONE);
          assert_eq!(stay(&mut lab, 60, 0.0), NONE);
          assert_eq!(stay(&mut lab, 10, 0.0), ["end Gpu over 80 °C for 1: ?"]);
        }

        #[test]
        fn it_gives_the_same_result_at_each_pace() {
          for pace in [1, 2, 10] {
            let mut lab = lab(cpu(90.0, 1));
            let mut at = Vec::new();
            for second in 1..=400 {
              let told = lab.pass_with(1, |_, _| {
                let percent = if (100..=250).contains(&second) { 95.0 } else { 10.0 };
                (second % pace == 0).then(|| busy(percent)).flatten()
              });
              at.extend(told.into_iter().map(|told| (second, told)));
            }
            let ended = if pace == 1 {
              311
            } else if pace == 2 {
              312
            } else {
              320
            };
            assert_eq!(
              at,
              [
                (160, "start Cpu over 90 for 1: 95".to_owned()),
                (ended, "end Cpu over 90 for 1: 10".to_owned()),
              ]
            );
          }
        }

        #[test]
        fn it_keeps_two_limits_apart() {
          let mut lab = lab(cpu(50.0, 1));
          lab.add_rule(8, cpu(90.0, 2));
          assert_eq!(
            stay(&mut lab, 130, 95.0),
            ["start Cpu over 50 for 1: 95", "start Cpu over 90 for 2: 95"]
          );
          assert_eq!(stay(&mut lab, 300, 60.0), ["end Cpu over 90 for 2: 60"]);
        }

        #[test]
        fn it_needs_every_value_over_the_limit_for_the_whole_time() {
          let mut lab = lab(cpu(90.0, 5));
          assert_eq!(stay(&mut lab, 600, 90.0), NONE);
          assert_eq!(stay(&mut lab, 300, 90.1), NONE);
          assert_eq!(stay(&mut lab, 10, 90.0), NONE);
          assert_eq!(stay(&mut lab, 300, 100.0), NONE);
          assert_eq!(stay(&mut lab, 10, 99.0), ["start Cpu over 90 for 5: 99"]);
        }

        #[test]
        fn it_never_alerts_about_what_a_host_does_not_report() {
          let mut lab = Lab::new();
          for (number, metric) in [(2, RuleMetric::Gpu), (3, RuleMetric::Load), (4, RuleMetric::Memory)] {
            lab.add_rule(
              number,
              Condition::Metric {
                limit: 1.0,
                metric,
                minutes: 1,
              },
            );
          }
          for (number, sensor) in [(5, Sensor::Cpu), (6, Sensor::Gpu)] {
            lab.add_rule(
              number,
              Condition::Temperature {
                limit: 1.0,
                minutes: 1,
                sensor,
              },
            );
          }
          assert_eq!(stay(&mut lab, 600, 100.0), NONE);
        }

        #[test]
        fn it_starts_and_ends_latency_alerts_across_missed_replies() {
          let mut lab = lab(Condition::Metric {
            limit: 5000.0,
            metric: RuleMetric::Latency,
            minutes: 1,
          });
          let mut pass = |seconds, latency| {
            lab.pass_with(seconds, |_, second| {
              second
                .is_multiple_of(10)
                .then(|| Report::Reading(Box::new(Snapshot::default().with_latency(latency))))
            })
          };
          let high = Latency::Milliseconds(6000.0);
          let low = Latency::Milliseconds(5000.0);
          assert_eq!(pass(70, Latency::Pending), NONE);
          assert_eq!(pass(30, high), NONE);
          assert_eq!(pass(30, Latency::Busy), NONE);
          assert_eq!(pass(30, high), NONE);
          assert_eq!(pass(10, Latency::NoAnswer), NONE);
          assert_eq!(pass(30, high), ["start Latency over 5000 for 1: 6000"]);
          assert_eq!(pass(60, low), NONE);
          assert_eq!(pass(10, low), ["end Latency over 5000 for 1: 5000"]);
          assert_eq!(pass(70, high), ["start Latency over 5000 for 1: 6000"]);
          assert_eq!(pass(60, Latency::NoAnswer), NONE);
          assert_eq!(pass(10, Latency::NoAnswer), ["end Latency over 5000 for 1: ?"]);
        }

        #[test]
        fn it_starts_the_time_again_after_thirty_seconds_without_a_value() {
          let mut lab = lab(cpu(90.0, 1));
          // Readings that lack the value are no better than none, so these two high values prove nothing.
          lab.pass_with(1, |_, _| busy(95.0));
          assert_eq!(stay(&mut lab, 180, f64::NAN), NONE);
          assert_eq!(stay(&mut lab, 10, 95.0), NONE);
          // 29 seconds are still fine.
          assert_eq!(lab.pass(19), NONE);
          assert_eq!(stay(&mut lab, 10, 95.0), NONE);
          assert_eq!(stay(&mut lab, 40, 95.0), ["start Cpu over 90 for 1: 95"]);
          // The same holds towards an end.
          assert_eq!(stay(&mut lab, 50, 10.0), NONE);
          assert_eq!(lab.pass(20), NONE);
          assert_eq!(stay(&mut lab, 60, 10.0), NONE);
          assert_eq!(stay(&mut lab, 10, 10.0), ["end Cpu over 90 for 1: 10"]);
        }
      }

      mod update {
        use mako_model::{App, Tasks};
        use pretty_assertions::assert_eq;

        use super::*;

        fn app(name: &str, version: &str, update: Option<&str>) -> App {
          App::default()
            .with_name(name.into())
            .with_version(version.into())
            .with_update(update.map(str::to_owned))
        }

        /// An agent greets the watcher and sends a reading.
        fn greet(lab: &mut Lab, version: &str, orders: UpdateOrders) -> Vec<String> {
          let told = lab.report(Report::Agent {
            orders: Some(orders),
            version: version.into(),
          });
          assert_eq!(told, NONE);
          lab.read(Snapshot::default())
        }

        fn lab() -> Lab {
          let mut lab = Lab::new();
          lab.add_rule(9, Condition::Update);
          lab
        }

        fn list(apps: &[App]) -> Snapshot {
          Snapshot::default()
            .with_apps_known(true)
            .with_tasks(Tasks::Apps(apps.to_vec()))
        }

        #[test]
        fn it_counts_the_agents_that_mako_marks_as_behind() {
          for (version, orders, is_behind) in [
            ("26.12.2", UpdateOrders::Accepted, true),
            ("26.12.2", UpdateOrders::Impossible, true),
            ("26.12.2", UpdateOrders::Off, false),
            ("26.12.9", UpdateOrders::Accepted, false),
            ("27.1.0", UpdateOrders::Accepted, false),
            ("nonsense", UpdateOrders::Accepted, false),
          ] {
            let mut lab = lab();
            assert_eq!(greet(&mut lab, version, orders), NONE);
            lab.alerts.set_newest("26.12.9".into());
            // Only a reading shows that the agent is still there.
            assert_eq!(lab.pass(20), NONE);
            let told = lab.read(Snapshot::default());
            assert_eq!(
              told,
              if is_behind {
                vec!["start agent 26.12.2 to 26.12.9"]
              } else {
                vec![]
              }
            );
          }
        }

        #[test]
        fn it_ends_at_the_first_reading_of_an_agent_that_is_not_behind() {
          for (version, orders) in [
            ("26.12.9", UpdateOrders::Accepted),
            ("27.1.0", UpdateOrders::Accepted),
            ("26.12.2", UpdateOrders::Off),
          ] {
            let mut lab = lab();
            lab.alerts.set_newest("26.12.9".into());
            assert_eq!(
              greet(&mut lab, "26.12.2", UpdateOrders::Accepted),
              ["start agent 26.12.2 to 26.12.9"]
            );
            lab.lose(Cause::NoAnswer);
            assert_eq!(lab.pass(3600), NONE);
            assert_eq!(greet(&mut lab, version, orders), ["end agent 26.12.2 to 26.12.9"]);
          }
        }

        #[test]
        fn it_follows_the_updates_of_each_app() {
          let mut lab = lab();
          let apps = [
            app("photos", "1.0", Some("1.1")),
            app("music", "", Some(App::NEWER_VERSION)),
            app("files", "3", Some(App::NEWER_IMAGE)),
            app("", "3", Some("4")),
            app("mail", "5", None),
          ];
          assert_eq!(lab.read(list(&apps).with_apps_known(false)), NONE);
          assert_eq!(
            lab.read(list(&apps)),
            [
              "start files Some(\"3\") to None",
              "start music None to None",
              "start photos Some(\"1.0\") to Some(\"1.1\")",
            ]
          );
          // A still newer one is no news. An app that is up to date ends its alert at once, and one that is gone later.
          let apps = [app("photos", "1.0", Some("1.2")), app("music", "9", None)];
          assert_eq!(lab.read(list(&apps)), ["end music None to None"]);
          let told = lab.pass_with(300, |_, second| {
            second
              .is_multiple_of(10)
              .then(|| Report::Reading(Box::new(list(&apps))))
          });
          assert_eq!(told, ["end files Some(\"3\") to None"]);
          lab.lose(Cause::NoAnswer);
          assert_eq!(lab.pass(3600), NONE);
          assert_eq!(lab.alerts.open().count(), 1);
        }

        #[test]
        fn it_stays_one_alert_when_a_still_newer_release_comes() {
          let mut lab = lab();
          // Nothing is known yet, or the look failed.
          assert_eq!(greet(&mut lab, "26.12.2", UpdateOrders::Accepted), NONE);
          lab.alerts.set_newest("26.12.9".into());
          assert_eq!(lab.read(Snapshot::default()), ["start agent 26.12.2 to 26.12.9"]);
          lab.alerts.set_newest("26.12.10".into());
          assert_eq!(lab.read(Snapshot::default()), NONE);
          assert_eq!(greet(&mut lab, "26.12.9", UpdateOrders::Accepted), NONE);
          assert_eq!(
            greet(&mut lab, "26.12.10", UpdateOrders::Accepted),
            ["end agent 26.12.2 to 26.12.9"]
          );
        }
      }
    }

    mod set_setup {
      use mako_model::{App, AppState, RuleMetric, Tasks, Volume};
      use pretty_assertions::assert_eq;

      use super::*;

      const ALL_ENDED: [&str; 5] = [
        "end / over 90: ?",
        "end Cpu over 50 for 1: ?",
        "end down: NoAnswer",
        "end photos None to Some(\"2\")",
        "end photos crashed",
      ];

      fn cpu(limit: f64, minutes: u32) -> Condition {
        Condition::Metric {
          limit,
          metric: RuleMetric::Cpu,
          minutes,
        }
      }

      /// The IDs of the open alerts, by rule.
      fn ids(lab: &Lab) -> Vec<(ItemId, AlertId)> {
        let mut ids: Vec<_> = lab.alerts.open().map(|alert| (alert.rule, alert.id)).collect();
        ids.sort_by_key(|(rule, _)| rule.to_string());
        ids
      }

      /// Lets a minute and ten seconds pass, with this reading every ten of them.
      fn minute(lab: &mut Lab, snapshot: &Snapshot) -> Vec<String> {
        lab.pass_with(70, |_, second| {
          second
            .is_multiple_of(10)
            .then(|| Report::Reading(Box::new(snapshot.clone())))
        })
      }

      /// A host in trouble of each kind, with a rule for each and all alerts open.
      fn open_lab() -> Lab {
        let mut lab = Lab::new();
        lab.add_rule(3, Condition::AppTrouble);
        lab.add_rule(
          4,
          Condition::Disk {
            limit: 90.0,
          },
        );
        lab.add_rule(5, cpu(50.0, 1));
        lab.add_rule(
          6,
          Condition::HostDown {
            minutes: 1,
          },
        );
        lab.add_rule(7, Condition::Update);
        minute(&mut lab, &trouble());
        lab.pass(70);
        assert_eq!(lab.alerts.open().count(), 5);
        lab
      }

      fn set_host(lab: &mut Lab, name: &str, address: &str, source: HostSource) -> Vec<String> {
        lab.setup.hosts[0] = Item::new(id(1), WatchedHost::new(name, address, source));
        sorted(lab.apply())
      }

      fn set_rule(lab: &mut Lab, number: u8, name: &str, condition: Condition, hosts: RuleHosts) -> Vec<String> {
        let place = lab.setup.rules.iter().position(|rule| rule.id() == id(number)).unwrap();
        lab.setup.rules[place] = Item::new(id(number), Rule::new(name, condition, hosts, Vec::new(), None));
        lab.apply()
      }

      fn sorted(mut told: Vec<String>) -> Vec<String> {
        told.sort();
        told
      }

      fn trouble() -> Snapshot {
        let app = App::default()
          .with_name("photos".into())
          .with_state(AppState::Crashed)
          .with_update(Some("2".into()));
        Snapshot::default()
          .with_cpu(95.0)
          .with_volumes(vec![Volume::new("/", 95, 100)])
          .with_apps_known(true)
          .with_tasks(Tasks::Apps(vec![app]))
      }

      #[test]
      fn it_covers_a_host_that_is_added_later() {
        let mut lab = Lab::new();
        lab.add_rule(
          9,
          Condition::HostDown {
            minutes: 1,
          },
        );
        lab.pass_with(300, |_, _| Some(Report::Reading(Box::default())));
        lab.add_host(2);
        let told = lab.pass_with(59, |_, _| Some(Report::Reading(Box::default())));
        assert_eq!(told, NONE);
        let told = lab.pass_with(60, |_, _| Some(Report::Reading(Box::default())));
        assert_eq!(told, ["start down: NoAnswer"]);
        assert_eq!(lab.alerts.open().next().unwrap().host, id(2));
      }

      #[test]
      fn it_does_nothing_for_a_rule_without_a_host() {
        let mut lab = Lab::new();
        lab.add_rule(9, cpu(50.0, 1));
        set_rule(&mut lab, 9, "rule", cpu(50.0, 1), RuleHosts::Some(Vec::new()));
        assert_eq!(minute(&mut lab, &trouble()), NONE);
      }

      #[test]
      fn it_ends_all_alerts_of_what_is_gone() {
        let mut lab = open_lab();
        lab.setup.hosts.clear();
        assert_eq!(sorted(lab.apply()), ALL_ENDED);
        let mut lab = open_lab();
        lab.setup.rules.clear();
        assert_eq!(sorted(lab.apply()), ALL_ENDED);
        let mut lab = open_lab();
        let told = set_rule(&mut lab, 5, "rule", cpu(50.0, 1), RuleHosts::Some(vec![id(2)]));
        assert_eq!(told, ["end Cpu over 50 for 1: ?"]);
        assert_eq!(lab.alerts.open().count(), 4);
      }

      #[test]
      fn it_ends_all_alerts_when_the_source_is_another_one() {
        let mut lab = open_lab();
        assert_eq!(set_host(&mut lab, "nas", "192.0.2.1", HostSource::Ssh), ALL_ENDED);
        assert_eq!(lab.pass(59), NONE);
        assert_eq!(lab.pass(1), ["start down: NoAnswer"]);
      }

      #[test]
      fn it_holds_an_open_alert_against_the_new_limit() {
        let mut lab = open_lab();
        let before = ids(&lab);
        assert_eq!(set_rule(&mut lab, 5, "cpu", cpu(94.0, 7), RuleHosts::Every), NONE);
        assert_eq!(ids(&lab), before);
        let alert = lab.alerts.open().find(|alert| alert.rule == id(5)).unwrap();
        assert_eq!(words(&alert.trouble), "Cpu over 94 for 7: 95");
        let told = set_rule(&mut lab, 5, "cpu", cpu(95.0, 7), RuleHosts::Every);
        assert_eq!(told, ["end Cpu over 95 for 7: 95"]);
        let disk = Condition::Disk {
          limit: 96.0,
        };
        assert_eq!(
          set_rule(&mut lab, 4, "disk", disk, RuleHosts::Every),
          ["end / over 96: 95"]
        );
      }

      #[test]
      fn it_holds_no_value_from_the_old_address_against_a_new_limit() {
        let mut lab = open_lab();
        assert_eq!(set_host(&mut lab, "nas", "192.0.2.9", HostSource::Agent), NONE);
        let before = ids(&lab);
        assert_eq!(set_rule(&mut lab, 5, "cpu", cpu(96.0, 1), RuleHosts::Every), NONE);
        assert_eq!(ids(&lab), before);
        let told = minute(&mut lab, &Snapshot::default().with_cpu(95.0));
        assert_eq!(told, ["end down: NoAnswer", "end Cpu over 96 for 1: 95"]);
      }

      #[test]
      fn it_starts_new_alerts_for_another_condition() {
        let mut lab = open_lab();
        let memory = Condition::Metric {
          limit: 50.0,
          metric: RuleMetric::Memory,
          minutes: 1,
        };
        let told = set_rule(&mut lab, 5, "rule", memory, RuleHosts::Every);
        assert_eq!(told, ["end Cpu over 50 for 1: ?"]);
        let told = set_rule(&mut lab, 4, "rule", Condition::Update, RuleHosts::Every);
        assert_eq!(told, ["end / over 90: ?"]);
        let told = lab.read(trouble());
        assert_eq!(told, ["start photos None to Some(\"2\")", "end down: NoAnswer"]);
      }

      #[test]
      fn it_starts_what_counts_at_zero_with_a_new_limit_time_or_address() {
        type Edit = fn(&mut Lab) -> Vec<String>;
        let edits: [Edit; 3] = [
          |lab| set_rule(lab, 9, "rule", cpu(60.0, 1), RuleHosts::Every),
          |lab| set_rule(lab, 9, "rule", cpu(50.0, 2), RuleHosts::Every),
          |lab| set_host(lab, "host", "192.0.2.9", HostSource::Agent),
        ];
        for (number, (edit, seconds)) in edits.into_iter().zip([60, 120, 60]).enumerate() {
          for is_open in [false, true] {
            let mut lab = Lab::new();
            lab.add_rule(9, cpu(50.0, 1));
            let mut percent = 95.0;
            let stay = |lab: &mut Lab, seconds: u64, percent: f64| {
              lab.pass_with(seconds, |_, second| {
                second
                  .is_multiple_of(10)
                  .then(|| Report::Reading(Box::new(Snapshot::default().with_cpu(percent))))
              })
            };
            if is_open {
              assert_eq!(stay(&mut lab, 70, percent).len(), 1);
              percent = 10.0;
            }
            assert_eq!(stay(&mut lab, 50, percent), NONE);
            let told = edit(&mut lab);
            if is_open && number == 0 {
              // Its last value was not over the new limit either.
              assert_eq!(told, ["end Cpu over 60 for 1: 10"]);
              continue;
            }
            assert_eq!(told, NONE);
            assert_eq!(stay(&mut lab, seconds, percent), NONE);
            assert_eq!(stay(&mut lab, 10, percent).len(), 1);
          }
        }
      }

      #[test]
      fn it_stays_the_same_alert_with_a_new_name_address_or_key() {
        let mut lab = open_lab();
        let before = ids(&lab);
        assert_eq!(set_host(&mut lab, "nas", "192.0.2.1", HostSource::Agent), NONE);
        assert_eq!(set_rule(&mut lab, 5, "busy", cpu(50.0, 1), RuleHosts::Every), NONE);
        assert_eq!(set_host(&mut lab, "nas", "192.0.2.9", HostSource::Agent), NONE);
        assert_eq!(ids(&lab), before);
        let alert = lab.alerts.open().find(|alert| alert.rule == id(5)).unwrap();
        assert_eq!((alert.host_name.as_str(), alert.rule_name.as_str()), ("nas", "busy"));
        // The host at the new address has no such app or disk.
        assert_eq!(lab.read(Snapshot::default().with_cpu(95.0)), ["end down: NoAnswer"]);
        let told = lab.pass_with(290, |_, second| {
          second
            .is_multiple_of(10)
            .then(|| Report::Reading(Box::new(Snapshot::default().with_cpu(95.0))))
        });
        assert_eq!(told, NONE);
        let told = lab.pass_with(10, |_, second| {
          (second == 10).then(|| Report::Reading(Box::new(Snapshot::default().with_cpu(95.0))))
        });
        assert_eq!(
          sorted(told),
          [
            "end / over 90: ?",
            "end photos None to Some(\"2\")",
            "end photos crashed",
          ]
        );
      }

      #[test]
      fn it_waits_for_a_reading_after_a_new_key() {
        let source = |owner: &str| HostSource::TrueNas {
          certificate: "ab".into(),
          key: None,
          key_owner: owner.into(),
        };
        let mut lab = Lab::new();
        set_host(&mut lab, "nas", "192.0.2.1", source("root"));
        lab.add_rule(
          9,
          Condition::HostDown {
            minutes: 5,
          },
        );
        assert_eq!(lab.lose(Cause::KeyRefused), ["start down: LoginRefused"]);
        assert_eq!(set_host(&mut lab, "nas", "192.0.2.1", source("mako")), NONE);
        assert_eq!(lab.pass(1000), NONE);
        assert_eq!(lab.read(Snapshot::default()), ["end down: LoginRefused"]);
      }
    }

    mod step {
      use std::time::Instant;

      use pretty_assertions::assert_eq;

      use super::*;

      /// Two hundred hosts and a hundred rules for all of them.
      fn full_lab() -> Lab {
        let mut lab = Lab::new();
        for number in 2..=200 {
          lab.add_host(number);
        }
        for number in 1..=100 {
          lab.add_rule(
            number,
            Condition::HostDown {
              minutes: 5,
            },
          );
        }
        lab
      }

      mod host_down {
        use pretty_assertions::assert_eq;

        use super::*;

        fn lab(minutes: u32) -> Lab {
          let mut lab = Lab::new();
          lab.add_rule(
            9,
            Condition::HostDown {
              minutes,
            },
          );
          lab
        }

        fn reading(_: &Lab, second: u64) -> Option<Report> {
          second.is_multiple_of(10).then(|| Report::Reading(Box::default()))
        }

        #[test]
        fn it_counts_a_host_that_sends_nonsense() {
          let mut lab = lab(5);
          lab.read(Snapshot::default());
          assert_eq!(lab.lose(Cause::CannotRead), NONE);
          assert_eq!(lab.pass(299), NONE);
          assert_eq!(lab.pass(1), ["start down: CannotRead"]);
        }

        #[test]
        fn it_counts_a_host_that_was_never_there_from_when_the_watch_began() {
          let mut lab = lab(5);
          assert_eq!(lab.pass(299), NONE);
          assert_eq!(lab.pass(1), ["start down: NoAnswer"]);
          assert_eq!(lab.pass(10_000), NONE);
        }

        #[test]
        fn it_counts_from_when_the_agent_left_once_the_two_minutes_are_over() {
          let mut lab = lab(5);
          lab.read(Snapshot::default());
          lab.pass(8);
          lab.report(Report::Installing(true));
          lab.lose(Cause::NoAnswer);
          assert_eq!(lab.pass(299), NONE);
          assert_eq!(lab.pass(1), ["start down: NoAnswer"]);
        }

        #[test]
        fn it_ends_with_the_first_reading_and_keeps_its_id() {
          let mut lab = lab(1);
          lab.pass(60);
          let started = lab.alerts.open().next().unwrap().clone();
          assert_eq!(
            (started.host_name.as_str(), started.rule_name.as_str()),
            ("host-1", "rule-9")
          );
          assert_eq!(started.id.to_string().len(), 32);
          lab.pass(5);
          let changes = lab.alerts.report(lab.now, id(1), Report::Reading(Box::default()));
          assert_eq!(changes.len(), 1);
          assert!(changes[0].is_end);
          assert_eq!(changes[0].alert, started);
          assert_eq!(lab.pass(59), NONE);
          assert_eq!(lab.pass(1), ["start down: NoAnswer"]);
          assert_ne!(lab.alerts.open().next().unwrap().id, started.id);
        }

        #[test]
        fn it_gives_an_agent_two_minutes_to_restart_after_an_update() {
          let mut lab = lab(1);
          let update = |lab: &mut Lab| {
            lab.read(Snapshot::default());
            lab.report(Report::Installing(true));
            lab.lose(Cause::NoAnswer);
          };
          update(&mut lab);
          assert_eq!(lab.pass(119), NONE);
          assert_eq!(lab.read(Snapshot::default()), NONE);
          update(&mut lab);
          lab.pass(30);
          // It tries again meanwhile.
          lab.lose(Cause::NoAnswer);
          assert_eq!(lab.pass(89), NONE);
          assert_eq!(lab.pass(1), ["start down: NoAnswer"]);
          lab.read(Snapshot::default());
          // The next time it goes without a word.
          lab.lose(Cause::NoAnswer);
          assert_eq!(lab.pass(60), ["start down: NoAnswer"]);
        }

        #[test]
        fn it_starts_at_once_when_only_the_user_can_help() {
          for (cause, reason) in [
            (Cause::CertificateChanged, "CertificateChanged"),
            (Cause::KeyMissing, "LoginRefused"),
            (Cause::KeyOwnerMissing, "LoginRefused"),
            (Cause::KeyRefused, "LoginRefused"),
            (Cause::OldAgent, "AgentTooOld"),
            (Cause::SshHostKeyChanged, "CannotRead"),
            (Cause::SshLoginRefused, "LoginRefused"),
          ] {
            let mut lab = lab(1440);
            lab.read(Snapshot::default());
            assert_eq!(lab.lose(cause), [format!("start down: {reason}")]);
            // Another reason does not make it another alert.
            assert_eq!(lab.lose(Cause::NoAnswer), NONE);
            assert_eq!(lab.pass(3600), NONE);
            assert_eq!(lab.read(Snapshot::default()), [format!("end down: {reason}")]);
          }
        }

        #[test]
        fn it_starts_nothing_for_a_host_that_comes_and_goes() {
          let mut lab = lab(5);
          let told = lab.pass_with(3600, |_, second| match second % 60 {
            0 => Some(Report::Lost(Cause::NoAnswer)),
            30 => Some(Report::Reading(Box::default())),
            _ => None,
          });
          assert_eq!(told, NONE);
          assert_eq!(lab.pass_with(3600, reading), NONE);
        }

        #[test]
        fn it_starts_nothing_for_a_host_that_is_slow_to_read() {
          let mut lab = lab(1);
          lab.read(Snapshot::default());
          let told = lab.pass_with(3600, |_, second| second.is_multiple_of(20).then_some(Report::Slow));
          assert_eq!(told, NONE);
          assert_eq!(lab.pass(59), NONE);
          assert_eq!(lab.pass(1), ["start down: NoAnswer"]);
          // It is there again, also before it has a reading.
          assert_eq!(lab.report(Report::Slow), ["end down: NoAnswer"]);
        }
      }

      #[ignore = "it measures time, so run it alone and in a release build"]
      #[test]
      fn it_is_fast_with_a_full_setup() {
        let mut lab = full_lab();
        let samples = (0..20).map(|_| {
          lab.now.steady += Duration::from_secs(1);
          lab.now.wall += 1000;
          let started = Instant::now();
          lab.alerts.step(lab.now);
          started.elapsed()
        });
        // Something else on the computer can hold up one of them, but not all.
        let took = samples.min().unwrap();
        // Only a release build has to be fast.
        assert!(cfg!(debug_assertions) || took < Duration::from_millis(10), "{took:?}");
        println!("one step took {took:?}");
      }

      #[test]
      fn it_starts_nothing_early_with_a_full_setup() {
        let mut lab = full_lab();
        assert_eq!(lab.pass(299), NONE);
        lab.now.steady += Duration::from_secs(1);
        lab.now.wall += 1000;
        assert_eq!(lab.alerts.step(lab.now).len(), 200 * 100);
      }
    }
  }
}
