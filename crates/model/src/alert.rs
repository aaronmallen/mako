use serde::{Deserialize, Serialize};

use crate::{Bytes, Cause, ItemId};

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

/// What is wrong.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Trouble {
  HostDown { reason: DownReason },
}
