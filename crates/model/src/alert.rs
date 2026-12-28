use serde::{Deserialize, Serialize};

use crate::{Bytes, Cause, Condition, ItemId, RuleMetric, Sensor};

/// One alert that is open, and the facts that may be told about it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Alert {
  pub host: ItemId,
  /// The name of the host in the setup.
  pub host_name: String,
  /// It is random and says nothing about the host. The start and the end of an alert share it.
  pub id: AlertId,
  pub rule: ItemId,
  pub rule_name: String,
  /// When it started, by the clock of the watcher, in milliseconds since 1970.
  pub started: i64,
  pub trouble: Trouble,
}

pub type AlertId = Bytes<16>;

/// Why a host is down, in one of the ways that an alert may say it. No error text fits in here.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DownReason {
  AgentTooOld,
  CannotRead,
  CertificateChanged,
  LoginRefused,
  NoAnswer,
}

impl From<Cause> for DownReason {
  fn from(cause: Cause) -> Self {
    match cause {
      Cause::CannotRead | Cause::PlainHttp | Cause::SshHostKeyChanged => Self::CannotRead,
      Cause::CertificateChanged => Self::CertificateChanged,
      Cause::KeyMissing | Cause::KeyOwnerMissing | Cause::KeyRefused | Cause::SshLoginRefused => Self::LoginRefused,
      Cause::NoAnswer => Self::NoAnswer,
      Cause::OldAgent => Self::AgentTooOld,
    }
  }
}

/// What is wrong. A `value` is the one that started the alert, or after its end the one that ended it, and nothing if no
/// value did.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
  /// An agent is older than the newest release.
  AgentUpdate {
    current: String,
    newest: String,
  },
  AppCrashed {
    app: String,
  },
  AppNeedsAction {
    app: String,
  },
  /// TrueNAS reports a newer version of an app. It does not always say which one.
  AppUpdate {
    app: String,
    current: Option<String>,
    newest: Option<String>,
  },
  /// One disk or pool, by the name that Mako shows.
  DiskFull {
    disk: String,
    limit: f64,
    value: Option<f64>,
  },
  HostDown {
    reason: DownReason,
  },
  Metric {
    limit: f64,
    metric: RuleMetric,
    minutes: u32,
    value: Option<f64>,
  },
  /// The limit and the value are in °C.
  Temperature {
    limit: f64,
    minutes: u32,
    sensor: Sensor,
    value: Option<f64>,
  },
}

impl Trouble {
  /// Takes over the limit and the time of a condition of the same kind, and gives that limit if it is another one.
  pub fn set_condition(&mut self, condition: Condition) -> Option<f64> {
    match (self, condition) {
      (
        Self::DiskFull {
          limit, ..
        },
        Condition::Disk {
          limit: new,
        },
      ) => (std::mem::replace(limit, new) != new).then_some(new),
      (
        Self::Metric {
          limit,
          minutes,
          ..
        },
        Condition::Metric {
          limit: new,
          minutes: new_minutes,
          ..
        },
      )
      | (
        Self::Temperature {
          limit,
          minutes,
          ..
        },
        Condition::Temperature {
          limit: new,
          minutes: new_minutes,
          ..
        },
      ) => {
        *minutes = new_minutes;
        (std::mem::replace(limit, new) != new).then_some(new)
      }
      _ => None,
    }
  }

  /// Puts another value in, where there is a place for one.
  pub fn set_value(&mut self, new: Option<f64>) {
    match self {
      Self::AgentUpdate {
        ..
      }
      | Self::AppCrashed {
        ..
      }
      | Self::AppNeedsAction {
        ..
      }
      | Self::AppUpdate {
        ..
      }
      | Self::HostDown {
        ..
      } => {}
      Self::DiskFull {
        value, ..
      }
      | Self::Metric {
        value, ..
      }
      | Self::Temperature {
        value, ..
      } => *value = new,
    }
  }

  /// The value, when there is one.
  pub const fn value(&self) -> Option<f64> {
    match self {
      Self::AgentUpdate {
        ..
      }
      | Self::AppCrashed {
        ..
      }
      | Self::AppNeedsAction {
        ..
      }
      | Self::AppUpdate {
        ..
      }
      | Self::HostDown {
        ..
      } => None,
      Self::DiskFull {
        value, ..
      }
      | Self::Metric {
        value, ..
      }
      | Self::Temperature {
        value, ..
      } => *value,
    }
  }
}
