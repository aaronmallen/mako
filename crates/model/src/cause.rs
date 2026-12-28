use serde::{Deserialize, Serialize};

/// Why a host cannot be read. It holds none of the words of an error, since those can name an address.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
  /// The host answers, and what it says is of no use.
  CannotRead,
  /// The host shows another certificate than the one that is known.
  CertificateChanged,
  KeyMissing,
  /// Nobody knows which TrueNAS account the key belongs to.
  KeyOwnerMissing,
  KeyRefused,
  NoAnswer,
  /// An agent at 26.12.1 asks for a secret that nobody has.
  OldAgent,
  /// The address starts with `http://`, where no key may go.
  PlainHttp,
  SshHostKeyChanged,
  SshLoginRefused,
}

impl Cause {
  /// Whether the host stays lost until the user changes something, so that waiting is of no use.
  pub const fn needs_user(self) -> bool {
    match self {
      Self::CannotRead | Self::NoAnswer => false,
      Self::CertificateChanged
      | Self::KeyMissing
      | Self::KeyOwnerMissing
      | Self::KeyRefused
      | Self::OldAgent
      | Self::PlainHttp
      | Self::SshHostKeyChanged
      | Self::SshLoginRefused => true,
    }
  }
}
