use serde::{Deserialize, Serialize};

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
}
