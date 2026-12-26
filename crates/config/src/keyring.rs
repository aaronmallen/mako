use zeroize::Zeroizing;

use crate::{Error, Host};

pub struct Keyring;

impl Keyring {
  pub fn delete(host: &Host) -> Result<(), Error> {
    match entry(host)?.delete_credential() {
      Ok(()) | Err(::keyring::Error::NoEntry) => Ok(()),
      Err(error) => Err(error.into()),
    }
  }

  pub fn load(host: &Host) -> Result<Option<Zeroizing<String>>, Error> {
    match entry(host)?.get_password() {
      Ok(token) => Ok(Some(Zeroizing::new(token))),
      Err(::keyring::Error::NoEntry) => Ok(None),
      Err(error) => Err(error.into()),
    }
  }

  pub fn save(host: &Host, token: &str) -> Result<(), Error> {
    Ok(entry(host)?.set_password(token.trim())?)
  }
}

fn entry(host: &Host) -> Result<::keyring::Entry, Error> {
  Ok(::keyring::Entry::new(
    "dev.aaronmallen.mako",
    &format!("{} {}", host.name(), host.address()),
  )?)
}
