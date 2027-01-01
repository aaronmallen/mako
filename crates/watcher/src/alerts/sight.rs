use std::{collections::BTreeMap, time::Duration};

use mako_model::{App, AppState, Condition, RuleMetric, Sensor, Snapshot, Tasks, Trouble, UpdateOrders};
use mako_updater::is_older;

use super::minutes_long;

/// How long a disk or an app has to be fine, or gone, before its alert ends.
const SETTLED: Duration = Duration::from_secs(300);

/// What an agent said about itself when it greeted the watcher.
#[derive(Clone, Debug)]
pub(super) struct Agent {
  pub(super) orders: Option<UpdateOrders>,
  pub(super) version: String,
}

/// What is known about a host at the moment of a reading.
#[derive(Clone, Copy)]
pub(super) struct Facts<'a> {
  /// Nothing on a host that has no agent.
  pub(super) agent: Option<&'a Agent>,
  /// The newest release of the agent, once a look for it worked.
  pub(super) newest: Option<&'a str>,
  pub(super) snapshot: &'a Snapshot,
}

/// Where a value is, held against the limit of its rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Side {
  /// The reading lacks it.
  Missing,
  Over,
  /// At the limit counts as under it.
  Under,
}

/// What one reading says about one thing on the host.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sight {
  pub(super) side: Side,
  pub(super) trouble: Trouble,
  /// How long it has to stay on this side before an alert starts or ends.
  pub(super) wait: Duration,
}

impl Sight {
  /// For a thing that the reading no longer names, or no longer names as trouble.
  pub(super) fn gone(mut trouble: Trouble) -> Self {
    trouble.set_value(None);
    Self {
      side: Side::Under,
      trouble,
      wait: SETTLED,
    }
  }

  /// For trouble that starts an alert with the first reading that shows it.
  fn at_once(trouble: Trouble) -> Self {
    Self {
      side: Side::Over,
      trouble,
      wait: Duration::ZERO,
    }
  }

  /// For trouble that ends with the first reading without it.
  const fn no_more(trouble: Trouble) -> Self {
    Self {
      side: Side::Under,
      trouble,
      wait: Duration::ZERO,
    }
  }
}

/// What an alert is about: the host itself, its one value for the rule, or one thing on it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Subject {
  /// The agent on the host, which has an update.
  Agent,
  /// An app that crashed.
  AppCrash(String),
  /// An app that needs action.
  AppNeed(String),
  /// An app that has an update.
  AppUpdate(String),
  Disk(String),
  Host,
  Value,
}

impl Subject {
  /// What an alert with this trouble is about.
  pub(super) fn of(trouble: &Trouble) -> Self {
    match trouble {
      Trouble::AgentUpdate {
        ..
      } => Self::Agent,
      Trouble::AppCrashed {
        app,
      } => Self::AppCrash(app.clone()),
      Trouble::AppNeedsAction {
        app,
      } => Self::AppNeed(app.clone()),
      Trouble::AppUpdate {
        app, ..
      } => Self::AppUpdate(app.clone()),
      Trouble::DiskFull {
        disk, ..
      } => Self::Disk(disk.clone()),
      Trouble::HostDown {
        ..
      } => Self::Host,
      Trouble::Metric {
        ..
      }
      | Trouble::Temperature {
        ..
      } => Self::Value,
    }
  }
}

/// Holds a reading against a condition. It gives nothing while the reading cannot tell, as when TrueNAS has not sent its
/// app list yet.
pub(super) fn all(condition: Condition, facts: Facts<'_>) -> Option<BTreeMap<Subject, Sight>> {
  let snapshot = facts.snapshot;
  let sights = match condition {
    Condition::AppTrouble => app_troubles(apps(snapshot)?, snapshot.can_need_action()),
    Condition::Disk {
      limit,
    } => disks(snapshot, limit),
    Condition::Metric {
      limit,
      metric,
      minutes,
    } => {
      let value = finite(metric_value(snapshot, metric));
      let trouble = Trouble::Metric {
        limit,
        metric,
        minutes,
        value,
      };
      BTreeMap::from([(Subject::Value, timed(value, limit, minutes, trouble))])
    }
    Condition::Temperature {
      limit,
      minutes,
      sensor,
    } => {
      let value = temperature(snapshot, sensor);
      let trouble = Trouble::Temperature {
        limit,
        minutes,
        sensor,
        value,
      };
      BTreeMap::from([(Subject::Value, timed(value, limit, minutes, trouble))])
    }
    Condition::Update => match facts.agent {
      Some(agent) => BTreeMap::from([(Subject::Agent, agent_update(agent, facts.newest?))]),
      None => app_updates(apps(snapshot)?),
    },
    // This one needs no reading.
    Condition::HostDown {
      ..
    } => return None,
  };
  Some(sights)
}

/// Whether an agent is behind. Mako does not mark one with updates turned off either.
fn agent_update(agent: &Agent, newest: &str) -> Sight {
  let trouble = Trouble::AgentUpdate {
    current: agent.version.clone(),
    newest: newest.to_owned(),
  };
  if is_older(&agent.version, newest) && agent.orders != Some(UpdateOrders::Off) {
    Sight::at_once(trouble)
  } else {
    Sight::no_more(trouble)
  }
}

/// What is wrong with each app. An app without a name is left out, and two with one name count as one.
fn app_troubles(apps: &[App], can_need_action: bool) -> BTreeMap<Subject, Sight> {
  let mut sights = BTreeMap::new();
  for app in apps.iter().filter(|app| !app.name().is_empty()) {
    let name = || app.name().clone();
    if app.state() == AppState::Crashed {
      let trouble = Trouble::AppCrashed {
        app: name(),
      };
      sights.insert(Subject::AppCrash(name()), Sight::at_once(trouble));
    }
    if can_need_action && app.action_required() {
      let trouble = Trouble::AppNeedsAction {
        app: name(),
      };
      sights.insert(Subject::AppNeed(name()), Sight::at_once(trouble));
    }
  }
  sights
}

/// The update of each app, also of one that has none, since that ends an alert at once.
fn app_updates(apps: &[App]) -> BTreeMap<Subject, Sight> {
  let mut sights = BTreeMap::new();
  for app in apps.iter().filter(|app| !app.name().is_empty()) {
    let trouble = Trouble::AppUpdate {
      app: app.name().clone(),
      current: Some(app.version().clone()).filter(|version| !version.is_empty()),
      newest: app.new_version().map(str::to_owned),
    };
    let subject = Subject::AppUpdate(app.name().clone());
    if app.update().is_some() {
      sights.insert(subject, Sight::at_once(trouble));
    } else {
      sights.entry(subject).or_insert_with(|| Sight::no_more(trouble));
    }
  }
  sights
}

/// The apps, or nothing while the list is not known. A host that is no TrueNAS host has none.
fn apps(snapshot: &Snapshot) -> Option<&[App]> {
  match snapshot.tasks() {
    Tasks::Apps(_) => snapshot.apps(),
    Tasks::Processes(_) => Some(&[]),
  }
}

/// Each disk and pool that has a size. The fuller one counts for two with one name.
fn disks(snapshot: &Snapshot, limit: f64) -> BTreeMap<Subject, Sight> {
  let mut fullest = BTreeMap::new();
  for volume in snapshot.volumes().iter().filter(|volume| volume.total() > 0) {
    let percent = fullest.entry(volume.name()).or_insert(0.0_f64);
    *percent = percent.max(volume.percent());
  }
  fullest
    .into_iter()
    .map(|(disk, percent)| {
      let is_over = percent > limit;
      let sight = Sight {
        side: if is_over { Side::Over } else { Side::Under },
        trouble: Trouble::DiskFull {
          disk: disk.clone(),
          limit,
          value: Some(percent),
        },
        wait: if is_over { Duration::ZERO } else { SETTLED },
      };
      (Subject::Disk(disk.clone()), sight)
    })
    .collect()
}

fn finite(value: Option<f64>) -> Option<f64> {
  value.filter(|value| value.is_finite())
}

/// The values that Overview shows, but the network in megabits a second.
fn metric_value(snapshot: &Snapshot, metric: RuleMetric) -> Option<f64> {
  let reading = snapshot.reading();
  let megabits = |bytes: f64| bytes * 8.0 / 1_000_000.0;
  match metric {
    RuleMetric::Cpu => reading.cpu(),
    RuleMetric::Download => reading.download().map(megabits),
    RuleMetric::Gpu => reading.gpu(),
    RuleMetric::Latency => reading.latency(),
    RuleMetric::Load => reading.load(),
    RuleMetric::Memory => reading.memory(),
    RuleMetric::Upload => reading.upload().map(megabits),
  }
}

/// The temperature of the CPU, or of the hottest GPU.
fn temperature(snapshot: &Snapshot, sensor: Sensor) -> Option<f64> {
  match sensor {
    Sensor::Cpu => finite(snapshot.cpu_temperature()),
    Sensor::Gpu => snapshot
      .gpus()
      .iter()
      .filter_map(|gpu| finite(gpu.temperature()))
      .max_by(f64::total_cmp),
  }
}

/// A value that has to stay on its side for the time in the rule, towards a start and towards an end.
fn timed(value: Option<f64>, limit: f64, minutes: u32, trouble: Trouble) -> Sight {
  let side = match value {
    None => Side::Missing,
    Some(value) if value > limit => Side::Over,
    Some(_) => Side::Under,
  };
  Sight {
    side,
    trouble,
    wait: minutes_long(minutes),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod all {
    use mako_model::{Gpu, Memory, Process, Volume};
    use pretty_assertions::assert_eq;

    use super::*;

    /// An agent keeps all but the basics from the watcher, which proves no key.
    #[test]
    fn it_needs_only_the_basics_of_an_agent() {
      let agent = Agent {
        orders: Some(UpdateOrders::Accepted),
        version: "26.12.2".into(),
      };
      let whole = Snapshot::default()
        .with_apps_known(true)
        .with_can_need_action(true)
        .with_containers(Some(vec![App::default().with_name("photos".into())]))
        .with_cpu(99.0)
        .with_cpu_temperature(Some(90.0))
        .with_gpus(vec![Gpu::new("gpu", 80.0).with_temperature(Some(91.0))])
        .with_load(Some([9.0, 9.0, 9.0]))
        .with_memory(Memory::default().with_used(3).with_total(4))
        .with_tasks(Tasks::Processes(vec![Process::new(7, "sshd", "sam", 1.0, 2)]))
        .with_volumes(vec![Volume::new("tank", 95, 100)]);
      let basics = whole.basics();
      assert!(basics.tasks_withheld() && basics != whole);
      let metric = |metric| Condition::Metric {
        limit: 1.0,
        metric,
        minutes: 1,
      };
      let temperature = |sensor| Condition::Temperature {
        limit: 1.0,
        minutes: 1,
        sensor,
      };
      let conditions = [
        Condition::AppTrouble,
        Condition::Disk {
          limit: 1.0,
        },
        Condition::HostDown {
          minutes: 1,
        },
        metric(RuleMetric::Cpu),
        metric(RuleMetric::Download),
        metric(RuleMetric::Gpu),
        metric(RuleMetric::Latency),
        metric(RuleMetric::Load),
        metric(RuleMetric::Memory),
        metric(RuleMetric::Upload),
        temperature(Sensor::Cpu),
        temperature(Sensor::Gpu),
        Condition::Update,
      ];
      for condition in conditions {
        let sights = [&whole, &basics].map(|snapshot| {
          let facts = Facts {
            agent: Some(&agent),
            newest: Some("26.12.9"),
            snapshot,
          };
          all(condition, facts)
        });
        assert_eq!(sights[0], sights[1], "{condition:?}");
      }
    }
  }

  mod metric_value {
    use mako_model::{Gpu, Interface, Memory};
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_what_overview_shows() {
      let snapshot = Snapshot::default()
        .with_cpu(12.0)
        .with_gpus(vec![Gpu::new("small", 5.0), Gpu::new("big", 70.0)])
        .with_interfaces(vec![
          Interface::new("eth0", 125_000_000.0, 1_000_000.0),
          Interface::new("br0", 125_000.0, 0.0),
        ])
        .with_load(Some([1.5, 9.0, 9.0]))
        .with_memory(Memory::default().with_used(1).with_total(4));
      for (metric, value) in [
        (RuleMetric::Cpu, 12.0),
        (RuleMetric::Download, 1001.0),
        (RuleMetric::Gpu, 70.0),
        (RuleMetric::Load, 1.5),
        (RuleMetric::Memory, 25.0),
        (RuleMetric::Upload, 8.0),
      ] {
        assert_eq!(metric_value(&snapshot, metric), Some(value), "{metric:?}");
      }
    }
  }
}
