use std::path::PathBuf;

use zeroize::Zeroizing;

use crate::{Error, Host};

/// The entry for the key of this Mako. The name of an entry for a host always has a space, so none can match this.
const OWN_KEY: &str = "approval-key";
const SERVICE: &str = "dev.aaronmallen.mako";

/// Where the tokens of the hosts are kept, one for each name and address, and the key that proves which Mako this is.
pub trait Keyring: Send + Sync {
  fn delete(&self, host: &Host) -> Result<(), Error>;
  fn load(&self, host: &Host) -> Result<Option<Zeroizing<String>>, Error>;
  /// What the entry for the key of this Mako holds. `load_key` in this crate reads it.
  fn load_key(&self) -> Result<Option<Zeroizing<String>>, Error>;
  /// A file to lock while a key is made, if other processes use this keyring too.
  fn lock_path(&self) -> Option<PathBuf>;
  fn save(&self, host: &Host, token: &str) -> Result<(), Error>;
  /// Writes over the key of this Mako. Only `make_key` and `replace_key` may call it.
  fn save_key(&self, text: &str) -> Result<(), Error>;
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

  fn load_key(&self) -> Result<Option<Zeroizing<String>>, Error> {
    match own_entry()?.get_password() {
      Ok(text) => Ok(Some(Zeroizing::new(text))),
      Err(::keyring::Error::NoEntry) => Ok(None),
      // This is not text, so it is a damaged key and no silence of the keyring.
      Err(::keyring::Error::BadEncoding(_)) => Ok(Some(Zeroizing::default())),
      Err(error) => Err(error.into()),
    }
  }

  fn lock_path(&self) -> Option<PathBuf> {
    Some(dir_spec::state_home()?.join("mako/key.lock"))
  }

  fn save(&self, host: &Host, token: &str) -> Result<(), Error> {
    Ok(entry(host)?.set_password(token.trim())?)
  }

  fn save_key(&self, text: &str) -> Result<(), Error> {
    Ok(own_entry()?.set_password(text)?)
  }
}

fn entry(host: &Host) -> Result<::keyring::Entry, Error> {
  Ok(::keyring::Entry::new(
    SERVICE,
    &format!("{} {}", host.name(), host.address()),
  )?)
}

fn own_entry() -> Result<::keyring::Entry, Error> {
  Ok(::keyring::Entry::new(SERVICE, OWN_KEY)?)
}
