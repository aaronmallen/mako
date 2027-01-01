use getset::{CopyGetters, Getters};
use serde::{Deserialize, Serialize};

use super::{
  Item, ItemId, ListKind, Named,
  check::{self, CheckError, Field, Limits, Problem},
};

/// What a rule alerts on.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
  /// A TrueNAS app crashed or needs action.
  AppTrouble,
  /// Any one disk or pool is fuller than this many percent.
  Disk {
    limit: f64,
  },
  HostDown {
    minutes: u32,
  },
  Metric {
    limit: f64,
    metric: RuleMetric,
    minutes: u32,
  },
  /// The limit is in °C, whatever unit Mako shows.
  Temperature {
    limit: f64,
    minutes: u32,
    sensor: Sensor,
  },
  /// An agent or a TrueNAS app has a newer version.
  Update,
}

impl Condition {
  /// Whether both are about the same trouble, whatever their numbers. An open alert goes on when only a number changes.
  pub fn is_same_trouble(self, other: Self) -> bool {
    match (self, other) {
      (
        Self::Metric {
          metric: left, ..
        },
        Self::Metric {
          metric: right, ..
        },
      ) => left == right,
      (
        Self::Temperature {
          sensor: left, ..
        },
        Self::Temperature {
          sensor: right, ..
        },
      ) => left == right,
      _ => std::mem::discriminant(&self) == std::mem::discriminant(&other),
    }
  }

  /// The limits that this condition takes, if it has one.
  pub const fn limits(self) -> Option<Limits> {
    match self {
      Self::AppTrouble
      | Self::HostDown {
        ..
      }
      | Self::Update => None,
      Self::Disk {
        ..
      } => Some(Limits::PERCENT),
      Self::Metric {
        metric, ..
      } => Some(metric.limits()),
      Self::Temperature {
        ..
      } => Some(Limits::CELSIUS),
    }
  }

  fn check(self) -> Result<(), CheckError> {
    let (limit, minutes) = match self {
      Self::AppTrouble | Self::Update => (None, None),
      Self::Disk {
        limit,
      } => (Some(limit), None),
      Self::HostDown {
        minutes,
      } => (None, Some(minutes)),
      Self::Metric {
        limit,
        minutes,
        ..
      }
      | Self::Temperature {
        limit,
        minutes,
        ..
      } => (Some(limit), Some(minutes)),
    };
    if let (Some(range), Some(limit)) = (self.limits(), limit) {
      let wrong = |problem| CheckError::new(Field::Limit, problem);
      range.check(limit).map_err(wrong)?;
    }
    if let Some(minutes) = minutes {
      let wrong = |problem| CheckError::new(Field::Minutes, problem);
      Limits::MINUTES.check(f64::from(minutes)).map_err(wrong)?;
    }
    Ok(())
  }
}

/// What is worth an alert, on which hosts, and where it goes. It holds no secret, so Mako sees all of it.
#[derive(Clone, CopyGetters, Debug, Deserialize, Getters, PartialEq, Serialize)]
pub struct Rule {
  #[getset(get_copy = "pub")]
  condition: Condition,
  /// It may be empty. The rule then sends nothing.
  #[getset(get = "pub")]
  destinations: Vec<ItemId>,
  #[getset(get = "pub")]
  hosts: RuleHosts,
  #[getset(get = "pub")]
  name: String,
  /// The starter rule that it came from. It stays when the rule changes, so Mako does not offer that one again.
  #[getset(get_copy = "pub")]
  starter: Option<Starter>,
}

impl Rule {
  pub fn new(
    name: &str,
    condition: Condition,
    hosts: RuleHosts,
    destinations: Vec<ItemId>,
    starter: Option<Starter>,
  ) -> Self {
    Self {
      condition,
      destinations,
      hosts,
      name: name.trim().to_owned(),
      starter,
    }
  }

  pub fn check(&self) -> Result<(), CheckError> {
    check::line(Field::Name, &self.name, check::NAME)?;
    self.condition.check()
  }

  /// Checks that no other rule came from the same starter.
  pub fn check_starter(&self, id: Option<ItemId>, rules: &[Item<Self>]) -> Result<(), CheckError> {
    let is_same = |rule: &Item<Self>| Some(rule.id) != id && rule.value.starter == self.starter;
    if self.starter.is_some() && rules.iter().any(is_same) {
      return Err(CheckError::new(Field::Starter, Problem::Taken));
    }
    Ok(())
  }
}

impl Named for Rule {
  const LIST: ListKind = ListKind::Rules;

  fn name(&self) -> &str {
    &self.name
  }
}

/// The hosts that a rule covers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleHosts {
  /// Also those that are added later.
  Every,
  /// It may be empty. The rule then sends nothing.
  Some(Vec<ItemId>),
}

impl RuleHosts {
  pub fn contains(&self, host: ItemId) -> bool {
    match self {
      Self::Every => true,
      Self::Some(hosts) => hosts.contains(&host),
    }
  }
}

/// A value that a rule can hold against a limit. Download and upload count in megabits a second.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleMetric {
  Cpu,
  Download,
  Gpu,
  Latency,
  Load,
  Memory,
  Upload,
}

impl RuleMetric {
  pub const fn limits(self) -> Limits {
    match self {
      Self::Cpu | Self::Gpu | Self::Memory => Limits::PERCENT,
      Self::Download | Self::Upload => Limits::whole(1.0, 100_000.0),
      Self::Latency => Limits::whole(1.0, 5000.0),
      Self::Load => Limits {
        decimals: 1,
        highest: 1000.0,
        lowest: 0.1,
      },
    }
  }
}

/// The part of a computer whose temperature counts.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sensor {
  Cpu,
  Gpu,
}

/// The rules that Mako offers to start with.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Starter {
  AppTrouble,
  CpuTemperature,
  DiskFull,
  HostDown,
}

impl Starter {
  /// In the order in which Mako offers them.
  pub const ALL: [Self; 4] = [Self::HostDown, Self::DiskFull, Self::CpuTemperature, Self::AppTrouble];
  /// The temperature of a CPU that is worth an alert, in °C.
  pub const HOT: f64 = 85.0;

  pub const fn condition(self) -> Condition {
    match self {
      Self::AppTrouble => Condition::AppTrouble,
      Self::CpuTemperature => Condition::Temperature {
        limit: Self::HOT,
        minutes: 5,
        sensor: Sensor::Cpu,
      },
      Self::DiskFull => Condition::Disk {
        limit: 90.0,
      },
      Self::HostDown => Condition::HostDown {
        minutes: 5,
      },
    }
  }

  pub const fn name(self) -> &'static str {
    match self {
      Self::AppTrouble => "App trouble",
      Self::CpuTemperature => "High CPU temperature",
      Self::DiskFull => "Disk nearly full",
      Self::HostDown => "Host down",
    }
  }

  /// The rule that it makes, which covers every host.
  pub fn rule(self, name: &str, destinations: Vec<ItemId>) -> Rule {
    Rule::new(name, self.condition(), RuleHosts::Every, destinations, Some(self))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod condition {
    use super::*;

    mod check {
      use pretty_assertions::assert_eq;

      use super::*;

      fn metric(metric: RuleMetric, limit: f64, minutes: u32) -> Option<(Field, Problem)> {
        let condition = Condition::Metric {
          limit,
          metric,
          minutes,
        };
        condition.check().err().map(|error| (error.field, error.problem))
      }

      #[test]
      fn it_takes_a_minute_to_a_day() {
        let lowest = Problem::TooLow {
          lowest: 1.0,
        };
        let highest = Problem::TooHigh {
          highest: 1440.0,
        };
        for (minutes, problem) in [(0, Some(lowest)), (1, None), (1440, None), (1441, Some(highest))] {
          let expected = problem.map(|problem| CheckError::new(Field::Minutes, problem));
          let sensor = Sensor::Gpu;
          for condition in [
            Condition::HostDown {
              minutes,
            },
            Condition::Temperature {
              limit: 85.0,
              minutes,
              sensor,
            },
          ] {
            assert_eq!(condition.check().err(), expected);
          }
        }
      }

      #[test]
      fn it_takes_a_temperature_that_was_typed_in_any_unit() {
        use crate::Temperature;

        for unit in [
          Temperature::Celsius,
          Temperature::Fahrenheit,
          Temperature::Kelvin,
          Temperature::Rankine,
        ] {
          for typed in unit.limits() {
            let condition = Condition::Temperature {
              limit: unit.limit_to_celsius(typed),
              minutes: 5,
              sensor: Sensor::Cpu,
            };
            assert_eq!(condition.check(), Ok(()), "{typed} {unit:?}");
          }
        }
      }

      #[test]
      fn it_takes_the_numbers_up_to_both_ends() {
        for (kind, lowest, highest) in [
          (RuleMetric::Cpu, 1.0, 99.0),
          (RuleMetric::Gpu, 1.0, 99.0),
          (RuleMetric::Memory, 1.0, 99.0),
          (RuleMetric::Latency, 1.0, 5000.0),
          (RuleMetric::Load, 0.1, 1000.0),
          (RuleMetric::Download, 1.0, 100_000.0),
          (RuleMetric::Upload, 1.0, 100_000.0),
        ] {
          assert_eq!(metric(kind, lowest, 1), None);
          assert_eq!(metric(kind, highest, 1440), None);
          let too_low = Problem::TooLow {
            lowest,
          };
          assert_eq!(metric(kind, 0.0, 1), Some((Field::Limit, too_low)));
          let too_high = Problem::TooHigh {
            highest,
          };
          assert_eq!(metric(kind, highest + 1.0, 1), Some((Field::Limit, too_high)));
        }
        let decimals = |most| {
          Some((
            Field::Limit,
            Problem::TooManyDecimals {
              most,
            },
          ))
        };
        assert_eq!(metric(RuleMetric::Load, 0.7, 5), None);
        assert_eq!(metric(RuleMetric::Load, 8.25, 5), decimals(1));
        assert_eq!(metric(RuleMetric::Latency, 1.5, 5), decimals(0));
        assert_eq!(metric(RuleMetric::Cpu, 90.5, 5), decimals(0));
      }
    }

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_ignores_a_field_and_names_a_kind_that_it_does_not_know() {
        let known = r#"{"host_down":{"minutes":5,"moon":"full"}}"#;
        assert_eq!(
          serde_json::from_str::<Condition>(known).unwrap(),
          Condition::HostDown {
            minutes: 5
          }
        );
        let error = serde_json::from_str::<Condition>(r#"{"moon_phase":{}}"#).unwrap_err();
        assert!(error.to_string().contains("moon_phase"), "{error}");
      }
    }

    mod is_same_trouble {
      use super::*;

      const fn metric(metric: RuleMetric, limit: f64, minutes: u32) -> Condition {
        Condition::Metric {
          limit,
          metric,
          minutes,
        }
      }

      const fn temperature(sensor: Sensor, limit: f64, minutes: u32) -> Condition {
        Condition::Temperature {
          limit,
          minutes,
          sensor,
        }
      }

      #[test]
      fn it_looks_at_what_is_measured_and_not_at_the_numbers() {
        let (cpu, hot) = (metric(RuleMetric::Cpu, 90.0, 5), temperature(Sensor::Cpu, 85.0, 5));
        assert!(cpu.is_same_trouble(metric(RuleMetric::Cpu, 95.0, 5)));
        assert!(cpu.is_same_trouble(metric(RuleMetric::Cpu, 90.0, 6)));
        assert!(!cpu.is_same_trouble(metric(RuleMetric::Memory, 90.0, 5)));
        assert!(hot.is_same_trouble(temperature(Sensor::Cpu, 80.0, 6)));
        assert!(!hot.is_same_trouble(temperature(Sensor::Gpu, 85.0, 5)));
        assert!(!hot.is_same_trouble(cpu));
      }
    }
  }

  mod rule_hosts {
    use super::*;

    mod contains {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_covers_every_host_or_those_on_the_list() {
        let [one, two]: [ItemId; 2] = [[1; 8], [2; 8]].map(Into::into);
        for (hosts, covered) in [
          (RuleHosts::Every, [true, true]),
          (RuleHosts::Some(Vec::new()), [false, false]),
          (RuleHosts::Some(vec![one]), [true, false]),
        ] {
          assert_eq!([one, two].map(|host| hosts.contains(host)), covered, "{hosts:?}");
        }
      }
    }
  }
}
