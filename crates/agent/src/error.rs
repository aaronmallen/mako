#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("cannot make a certificate: {0}")]
  Certificate(#[from] rcgen::Error),
  #[error("identity.json in the state folder is damaged ({0}); delete it and start mako-agent again")]
  Damaged(#[from] serde_json::Error),
  #[error("{0}")]
  Io(#[from] std::io::Error),
  #[error("this build has no key to check an update with")]
  NoKey,
  #[error("cannot find a folder for the certificate; pass --state")]
  NoStateFolder,
  #[error("{0}")]
  Persist(#[from] tempfile::PersistError),
  #[error("the system gave no random numbers")]
  Random,
  #[error("cannot read this host: {0}")]
  Sampler(String),
  #[error("the update stopped: {0}")]
  Stopped(#[from] tokio::task::JoinError),
  #[error("{0}")]
  Tls(#[from] rustls::Error),
  #[error("{0}")]
  Update(#[from] mako_updater::Error),
}
