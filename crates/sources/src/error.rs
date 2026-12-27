use tokio_tungstenite::tungstenite::{self, http::StatusCode};

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("the certificate changed since you added this host")]
  CertificateChanged { known: String, presented: String },
  #[error("connection closed")]
  Closed,
  #[error(transparent)]
  Configuration(#[from] mako_config::Error),
  #[error("{0}")]
  Io(#[from] std::io::Error),
  #[error("unexpected reply: {0}")]
  Json(#[from] serde_json::Error),
  #[error(
    "This key has no number in front, so TrueNAS cannot tell which one it is. Edit this host and paste all of it."
  )]
  KeyFormat,
  #[error("cannot read this machine: {0}")]
  Local(String),
  #[error("Mako stopped the login: {0}.")]
  Login(&'static str),
  #[error("Mako has no saved key for this host. Edit it on Servers and paste the key again.")]
  MissingKey,
  #[error("Mako needs the name of the account that owns this key. Edit this host to add it.")]
  MissingKeyOwner,
  #[error("This agent is too old. Run `mako-agent update` on the host and restart it.")]
  OldAgent,
  #[error(transparent)]
  Parse(#[from] mako_collector::Error),
  #[error(
    "TrueNAS cancels a key that is sent over http://. Edit this host and use https://. If Mako used this key over \
     http:// before, it needs a new key."
  )]
  PlainHttp,
  #[error("unexpected reply: {0}")]
  Protocol(String),
  #[error(
    "TrueNAS refused this key. It may be expired, revoked or deleted, or its owner may be wrong. Edit this host to \
     change them."
  )]
  RefusedKey,
  #[error("Mako could not save that it asks for the owner of this key, so it did not send the key")]
  NotSaved,
  #[error("{method} failed (RPC {code}); check the roles of this API key")]
  Rpc { code: i64, method: String },
  #[error("{0}")]
  Ssh(String),
  #[error("TrueNAS answered {0}")]
  Status(StatusCode),
  #[error("the host stopped answering")]
  Timeout(#[from] tokio::time::error::Elapsed),
  #[error("{0}")]
  Tls(#[from] rustls::Error),
  #[error("{0}")]
  WebSocket(#[from] Box<tungstenite::Error>),
}

impl Error {
  pub const fn is_final(&self) -> bool {
    matches!(
      self,
      Self::CertificateChanged { .. }
        | Self::Configuration(_)
        | Self::KeyFormat
        | Self::Login(_)
        | Self::MissingKey
        | Self::MissingKeyOwner
        | Self::PlainHttp
        | Self::RefusedKey
    )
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
