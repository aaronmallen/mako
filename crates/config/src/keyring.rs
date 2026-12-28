use std::{
  path::PathBuf,
  sync::{Mutex, PoisonError},
  time::{Duration, Instant},
};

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

/// A keyring that gives the key of this Mako from memory for a while after it read it. All hosts ask for that key each
/// time they connect, and the system can ask the user each time it is read. Reads that come at once wait for one.
pub struct Remembering<K> {
  keyring: K,
  /// The last key that the keyring gave, and when.
  kept: Mutex<Option<(Instant, Zeroizing<String>)>>,
  /// How long a key stays. Mako sees a key that somebody else changed in the keyring after this time.
  time: Duration,
}

impl<K: Keyring> Remembering<K> {
  pub const fn new(keyring: K, time: Duration) -> Self {
    Self {
      keyring,
      kept: Mutex::new(None),
      time,
    }
  }

  fn forget(&self) {
    *self.kept.lock().unwrap_or_else(PoisonError::into_inner) = None;
  }
}

impl<K: Keyring> Keyring for Remembering<K> {
  fn delete(&self, host: &Host) -> Result<(), Error> {
    self.keyring.delete(host)
  }

  fn load(&self, host: &Host) -> Result<Option<Zeroizing<String>>, Error> {
    self.keyring.load(host)
  }

  fn load_key(&self) -> Result<Option<Zeroizing<String>>, Error> {
    // It holds the lock while it reads, so the others wait and take what it read.
    let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, key)) = kept.as_ref()
      && at.elapsed() < self.time
    {
      return Ok(Some(key.clone()));
    }
    let key = self.keyring.load_key()?;
    // Nothing, or an error, is read again next time, so a key that comes later counts at once.
    *kept = key.clone().map(|key| (Instant::now(), key));
    Ok(key)
  }

  fn lock_path(&self) -> Option<PathBuf> {
    self.keyring.lock_path()
  }

  fn save(&self, host: &Host, token: &str) -> Result<(), Error> {
    self.keyring.save(host, token)
  }

  fn save_key(&self, text: &str) -> Result<(), Error> {
    // What the keyring kept is what counts, so the next read asks it.
    self.forget();
    let saved = self.keyring.save_key(text);
    self.forget();
    saved
  }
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

#[cfg(test)]
mod tests {
  use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
  };

  use super::*;

  /// Holds the key of this Mako alone, and counts the reads of it.
  #[derive(Default)]
  struct Counting {
    key: Mutex<Option<String>>,
    reads: AtomicUsize,
  }

  impl Keyring for Arc<Counting> {
    fn delete(&self, _: &Host) -> Result<(), Error> {
      Ok(())
    }

    fn load(&self, _: &Host) -> Result<Option<Zeroizing<String>>, Error> {
      Ok(None)
    }

    fn load_key(&self) -> Result<Option<Zeroizing<String>>, Error> {
      self.reads.fetch_add(1, Ordering::SeqCst);
      // A slow keyring, so that reads overlap.
      std::thread::sleep(Duration::from_millis(20));
      Ok(self.key.lock().unwrap().clone().map(Zeroizing::new))
    }

    fn lock_path(&self) -> Option<PathBuf> {
      None
    }

    fn save(&self, _: &Host, _: &str) -> Result<(), Error> {
      Ok(())
    }

    fn save_key(&self, text: &str) -> Result<(), Error> {
      *self.key.lock().unwrap() = Some(text.into());
      Ok(())
    }
  }

  mod remembering {
    use pretty_assertions::assert_eq;

    use super::*;

    fn key(keyring: &impl Keyring) -> Option<String> {
      keyring.load_key().unwrap().map(|key| key.as_str().to_owned())
    }

    #[test]
    fn it_reads_the_key_once_for_hosts_that_ask_at_once() {
      let counting = Arc::new(Counting::default());
      *counting.key.lock().unwrap() = Some("zq-key".into());
      let keyring = Arc::new(Remembering::new(counting.clone(), Duration::from_secs(600)));
      let threads: Vec<_> = (0..6)
        .map(|_| {
          let keyring = keyring.clone();
          std::thread::spawn(move || key(&*keyring))
        })
        .collect();
      for thread in threads {
        assert_eq!(thread.join().unwrap().as_deref(), Some("zq-key"));
      }
      assert_eq!(counting.reads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn it_reads_again_after_a_save_after_nothing_and_after_its_time() {
      let counting = Arc::new(Counting::default());
      let keyring = Remembering::new(counting.clone(), Duration::from_millis(300));
      assert_eq!(key(&keyring), None);
      assert_eq!(key(&keyring), None);
      assert_eq!(counting.reads.load(Ordering::SeqCst), 2);
      keyring.save_key("zq-new").unwrap();
      assert_eq!(key(&keyring).as_deref(), Some("zq-new"));
      *counting.key.lock().unwrap() = Some("zq-other".into());
      assert_eq!(key(&keyring).as_deref(), Some("zq-new"));
      assert_eq!(counting.reads.load(Ordering::SeqCst), 3);
      std::thread::sleep(Duration::from_millis(400));
      assert_eq!(key(&keyring).as_deref(), Some("zq-other"));
    }
  }
}
