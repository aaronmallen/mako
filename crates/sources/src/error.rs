use mako_model::Cause;
use tokio_tungstenite::tungstenite::{self, error::ProtocolError, http::StatusCode};

use crate::Stop;

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error(transparent)]
  Address(#[from] mako_model::AddressError),
  #[error("the certificate changed since you added this host")]
  CertificateChanged { known: String, presented: String },
  #[error("connection closed")]
  Closed,
  #[error("{0}")]
  Io(#[from] std::io::Error),
  #[error("unexpected reply: {0}")]
  Json(#[from] serde_json::Error),
  #[error(
    "This key has no number in front, so TrueNAS cannot tell which one it is. Edit this host, then sign in or paste \
     all of the key."
  )]
  KeyFormat,
  #[error("cannot read this machine: {0}")]
  Local(String),
  #[error("Mako stopped the login: {0}.")]
  Login(&'static str),
  /// Only a watcher says this. Mako trusts the first certificate that a new host shows.
  #[error("no certificate of this host is trusted yet")]
  MissingCertificate,
  #[error("Mako has no saved key for this host. Edit it on Servers, then sign in or paste a key.")]
  MissingKey,
  #[error("Mako needs the name of the account that owns this key. Edit this host to add it.")]
  MissingKeyOwner,
  #[error("Mako could not save that it asks for the owner of this key, so it did not send the key")]
  NotSaved,
  #[error("This agent is too old. Run `mako-agent update` on the host and restart it.")]
  OldAgent,
  #[error(transparent)]
  Parse(#[from] mako_collector::Error),
  #[error(
    "TrueNAS cancels a key that is sent over http://. Edit this host and use https://. If Mako used this key over \
     http:// before, sign in again or paste a new one."
  )]
  PlainHttp,
  #[error("unexpected reply: {0}")]
  Protocol(String),
  #[error(
    "TrueNAS refused this key. It may be expired, revoked or deleted, or its owner may be wrong. Edit this host to \
     sign in again, paste another key or correct the owner."
  )]
  RefusedKey,
  #[error("{method} failed (RPC {code}); check the roles of this API key")]
  Rpc { code: i64, method: String },
  /// The last line of `ssh` when it got no answer, or when the connection broke.
  #[error("{0}")]
  Ssh(String),
  /// The last line of `ssh` when the host shows another key than the one that `ssh` knows.
  #[error("{0}")]
  SshHostKey(String),
  /// The last line of `ssh` when the host took none of the keys of this user.
  #[error("{0}")]
  SshLogin(String),
  /// This computer cannot start `ssh`.
  #[error("{0}")]
  SshProgram(std::io::Error),
  #[error("the login works, but the host cannot run sh: {0}")]
  SshShell(String),
  #[error("TrueNAS answered {0}")]
  Status(StatusCode),
  #[error("the host stopped answering")]
  Timeout(#[from] tokio::time::error::Elapsed),
  #[error("{0}")]
  Tls(#[from] rustls::Error),
  #[error("{0}")]
  WebSocket(#[from] Box<tungstenite::Error>),
  /// A new connection compares the clock of the host with the one of Mako again.
  #[error("unexpected reply: the time of a reading does not fit the clock of Mako")]
  WrongTime,
}

impl Error {
  /// Says what went wrong as one of a fixed list. It has no arm for the rest, so that a new error has to choose.
  pub fn cause(&self) -> Cause {
    match self {
      Self::Address(_)
      | Self::Json(_)
      | Self::Local(_)
      | Self::Login(_)
      | Self::NotSaved
      | Self::Parse(_)
      | Self::Protocol(_)
      | Self::Rpc {
        ..
      }
      | Self::SshProgram(_)
      | Self::SshShell(_)
      | Self::Status(_)
      | Self::Tls(_)
      | Self::WrongTime => Cause::CannotRead,
      Self::CertificateChanged {
        ..
      }
      | Self::MissingCertificate => Cause::CertificateChanged,
      Self::Closed | Self::Io(_) | Self::Ssh(_) | Self::Timeout(_) => Cause::NoAnswer,
      Self::KeyFormat | Self::RefusedKey => Cause::KeyRefused,
      Self::MissingKey => Cause::KeyMissing,
      Self::MissingKeyOwner => Cause::KeyOwnerMissing,
      Self::OldAgent => Cause::OldAgent,
      Self::PlainHttp => Cause::PlainHttp,
      Self::SshHostKey(_) => Cause::SshHostKeyChanged,
      Self::SshLogin(_) => Cause::SshLoginRefused,
      // A host that goes away in the middle of a message.
      Self::WebSocket(error) => match **error {
        tungstenite::Error::Protocol(
          ProtocolError::HandshakeIncomplete | ProtocolError::ResetWithoutClosingHandshake,
        ) => Cause::NoAnswer,
        _ => Cause::CannotRead,
      },
    }
  }

  /// Why another try would fail the same way, or nothing when it may not.
  pub const fn stop(&self) -> Option<Stop> {
    match self {
      Self::MissingKeyOwner => Some(Stop::KeyOwner),
      Self::PlainHttp => Some(Stop::PlainHttp),
      Self::Address(_)
      | Self::CertificateChanged {
        ..
      }
      | Self::KeyFormat
      | Self::Login(_)
      | Self::MissingCertificate
      | Self::MissingKey
      | Self::RefusedKey => Some(Stop::Other),
      _ => None,
    }
  }
}

impl From<tungstenite::Error> for Error {
  fn from(error: tungstenite::Error) -> Self {
    match error {
      tungstenite::Error::AlreadyClosed | tungstenite::Error::ConnectionClosed => Self::Closed,
      tungstenite::Error::Io(error) => Self::Io(error),
      error => Self::WebSocket(Box::new(error)),
    }
  }
}
