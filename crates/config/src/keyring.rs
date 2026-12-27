use zeroize::Zeroizing;

use crate::{Error, Host};

/// Where the tokens of the hosts are kept, one for each name and address.
pub trait Keyring: Send + Sync {
  fn delete(&self, host: &Host) -> Result<(), Error>;
  fn load(&self, host: &Host) -> Result<Option<Zeroizing<String>>, Error>;
  fn save(&self, host: &Host, token: &str) -> Result<(), Error>;
}

/// The keyring of the operating system.
pub struct SystemKeyring;

impl Keyring for SystemKeyring {
  fn delete(&self, host: &Host) -> Result<(), Error> {
    match entry(host)?.delete_credential() {
      Ok(()) | Err(::keyring::Error::NoEntry) => Ok(()),
      Err(error) => Err(error.into()),
    }
  }

  fn load(&self, host: &Host) -> Result<Option<Zeroizing<String>>, Error> {
    match entry(host)?.get_password() {
      Ok(token) => Ok(Some(Zeroizing::new(token))),
      Err(::keyring::Error::NoEntry) => Ok(None),
      Err(error) => Err(error.into()),
    }
  }

  fn save(&self, host: &Host, token: &str) -> Result<(), Error> {
    Ok(entry(host)?.set_password(token.trim())?)
  }
}

fn entry(host: &Host) -> Result<::keyring::Entry, Error> {
  Ok(::keyring::Entry::new(
    "dev.aaronmallen.mako",
    &format!("{} {}", host.name(), host.address()),
  )?)
}
