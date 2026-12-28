use std::{collections::BTreeMap, time::Duration};

use mako_model::{Condition, RuleMetric, Sensor, Snapshot, Trouble};

use super::minutes_long;

/// How long a disk has to be fine, or gone, before its alert ends.
const SETTLED: Duration = Duration::from_secs(300);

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

/// What an alert is about: the host itself, its one value for the rule, or one thing on it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Subject {
  Disk(String),
  Host,
  Value,
}

impl Sight {
  /// For a thing that the reading no longer names.
  pub(super) fn gone(mut trouble: Trouble) -> Self {
    trouble.set_value(None);
    Self {
      side: Side::Under,
      trouble,
      wait: SETTLED,
    }
  }
}

/// Holds a reading against a condition.
pub(super) fn all(condition: Condition, snapshot: &Snapshot) -> BTreeMap<Subject, Sight> {
  match condition {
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
    _ => BTreeMap::new(),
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
