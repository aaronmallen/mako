#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("{0}")]
  Invalid(String),
  #[error(transparent)]
  Io(#[from] std::io::Error),
  #[error("your system keyring: {0}")]
  Keyring(#[from] ::keyring::Error),
  #[error(transparent)]
  Load(#[from] compote::Error),
  #[error(transparent)]
  Persist(#[from] tempfile::PersistError),
  #[error("cannot write the settings: {0}")]
  Serialize(#[from] toml_edit::ser::Error),
  #[error(transparent)]
  Toml(#[from] toml_edit::TomlError),
  #[error("cannot find your {0} directory")]
  XdgDirNotFound(&'static str),
}

impl From<mako_model::AddressError> for Error {
  fn from(error: mako_model::AddressError) -> Self {
    Self::Invalid(error.to_string())
  }
}
