use serde::{Deserialize, Serialize};

use crate::{Condition, RuleMetric, Sensor};

/// How the watcher and a host get on.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Contact {
  /// The host answers, and what it says is of no use.
  CannotRead,
  CertificateChanged,
  Connected,
  /// Nobody knows which TrueNAS account the key belongs to.
  KeyOwnerMissing,
  KeyRefused,
  NoAnswer,
  /// The agent is too old for the watcher.
  OldAgent,
  /// The agent went away after an update, and has two minutes to come back.
  Restarting,
  SshHostKeyChanged,
  SshLoginRefused,
  /// The watcher has not reached it yet.
  #[default]
  Waiting,
}

/// How a host is, as the watcher sees it. It has no room for the text of an error.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct HostHealth {
  pub contact: Contact,
  /// When the last reading came, by the clock of the watcher, in milliseconds since 1970.
  pub last_reading: Option<i64>,
  /// Since when the host is lost, by the same clock.
  pub lost_since: Option<i64>,
  #[serde(default)]
  pub reports: Reports,
}

/// Whether a host reports something, so that a rule about it can ever start an alert.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reported {
  No,
  #[default]
  Unknown,
  Yes,
}

/// What a host reports, of the things that not every host has.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Reports {
  /// An agent that can be behind. One with updates turned off cannot.
  pub agent_update: Reported,
  /// Apps on TrueNAS, with whether they crashed and have updates.
  pub apps: Reported,
  pub cpu_temperature: Reported,
  pub gpu: Reported,
  pub gpu_temperature: Reported,
  pub latency: Reported,
  pub load: Reported,
  /// Whether an app needs action, which TrueNAS says from version 27 on.
  pub needs_action: Reported,
}

impl Reports {
  /// Whether it has what a condition needs.
  pub const fn has(&self, condition: Condition) -> Reported {
    match condition {
      Condition::AppTrouble => self.apps,
      Condition::Disk {
        ..
      }
      | Condition::HostDown {
        ..
      } => Reported::Yes,
      Condition::Metric {
        metric, ..
      } => match metric {
        RuleMetric::Cpu | RuleMetric::Download | RuleMetric::Memory | RuleMetric::Upload => Reported::Yes,
        RuleMetric::Gpu => self.gpu,
        RuleMetric::Latency => self.latency,
        RuleMetric::Load => self.load,
      },
      Condition::Temperature {
        sensor, ..
      } => match sensor {
        Sensor::Cpu => self.cpu_temperature,
        Sensor::Gpu => self.gpu_temperature,
      },
      Condition::Update => match (self.agent_update, self.apps) {
        (Reported::Yes, _) | (_, Reported::Yes) => Reported::Yes,
        (Reported::No, Reported::No) => Reported::No,
        _ => Reported::Unknown,
      },
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod reports {
    use super::*;

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_leaves_latency_unknown_for_an_older_watcher() {
        let reports: Reports = serde_json::from_str(r#"{"load":"yes"}"#).unwrap();
        assert_eq!((reports.load, reports.latency), (Reported::Yes, Reported::Unknown));
      }
    }
  }
}
