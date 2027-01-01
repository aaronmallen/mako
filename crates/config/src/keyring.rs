#[cfg(any(target_os = "macos", test))]
mod hosts;

use std::{
  fs::File,
  path::{Path, PathBuf},
  sync::{Mutex, MutexGuard, PoisonError},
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
  /// The same for several hosts, in their order. A keyring that has them in one place reads it once.
  fn load_all(&self, hosts: &[&Host]) -> Vec<Result<Option<Zeroizing<String>>, Error>> {
    hosts.iter().map(|host| self.load(host)).collect()
  }
  /// What the entry for the key of this Mako holds. `load_key` in this crate reads it.
  fn load_key(&self) -> Result<Option<Zeroizing<String>>, Error>;
  /// The same from the keyring itself, for a keyring that remembers the key.
  fn load_key_anew(&self) -> Result<Option<Zeroizing<String>>, Error> {
    self.load_key()
  }
  /// A file to lock while a key is made, if other processes use this keyring too.
  fn lock_path(&self) -> Option<PathBuf>;
  fn save(&self, host: &Host, token: &str) -> Result<(), Error>;
  /// Writes over the key of this Mako. Only `make_key` and `replace_key` may call it.
  fn save_key(&self, text: &str) -> Result<(), Error>;
}

/// A keyring that gives the key of this Mako from memory for a while after it read it. All hosts ask for that key each
/// time they connect, and the system can ask the user each time it is read. Reads that come at once wait for one.
pub struct Remembering<K> {
  /// The last key that the keyring gave, and when.
  kept: Mutex<Option<(Instant, Zeroizing<String>)>>,
  keyring: K,
  /// How long a key stays. Mako sees a key that somebody else changed in the keyring after this time.
  time: Duration,
}

impl<K: Keyring> Remembering<K> {
  pub const fn new(keyring: K, time: Duration) -> Self {
    Self {
      kept: Mutex::new(None),
      keyring,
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

  fn load_all(&self, hosts: &[&Host]) -> Vec<Result<Option<Zeroizing<String>>, Error>> {
    self.keyring.load_all(hosts)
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

  fn load_key_anew(&self) -> Result<Option<Zeroizing<String>>, Error> {
    self.forget();
    self.load_key()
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

/// The entries of the keyring of macOS, by name.
#[cfg(target_os = "macos")]
struct SystemEntries;

#[cfg(target_os = "macos")]
impl hosts::Entries for SystemEntries {
  fn get(&self, name: &str) -> ::keyring::Result<String> {
    ::keyring::Entry::new(SERVICE, name)?.get_password()
  }

  fn remove(&self, name: &str) -> ::keyring::Result<()> {
    ::keyring::Entry::new(SERVICE, name)?.delete_credential()
  }

  fn set(&self, name: &str, text: &str) -> ::keyring::Result<()> {
    ::keyring::Entry::new(SERVICE, name)?.set_password(text)
  }
}

/// The keyring of the operating system.
pub struct SystemKeyring;

impl Keyring for SystemKeyring {
  #[cfg(target_os = "macos")]
  fn delete(&self, host: &Host) -> Result<(), Error> {
    hosts::delete(&SystemEntries, hosts_lock().as_deref(), &account(host))
  }

  #[cfg(not(target_os = "macos"))]
  fn delete(&self, host: &Host) -> Result<(), Error> {
    match again(|| entry(host)?.delete_credential()) {
      Ok(()) | Err(::keyring::Error::NoEntry) => Ok(()),
      Err(error) => Err(error.into()),
    }
  }

  #[cfg(target_os = "macos")]
  fn load(&self, host: &Host) -> Result<Option<Zeroizing<String>>, Error> {
    hosts::load(&SystemEntries, hosts_lock().as_deref(), &account(host))
  }

  #[cfg(not(target_os = "macos"))]
  fn load(&self, host: &Host) -> Result<Option<Zeroizing<String>>, Error> {
    match again(|| entry(host)?.get_password()) {
      Ok(token) => Ok(Some(Zeroizing::new(token))),
      Err(::keyring::Error::NoEntry) => Ok(None),
      Err(error) => Err(error.into()),
    }
  }

  #[cfg(target_os = "macos")]
  fn load_all(&self, hosts: &[&Host]) -> Vec<Result<Option<Zeroizing<String>>, Error>> {
    let names: Vec<_> = hosts.iter().map(|host| account(host)).collect();
    hosts::load_all(&SystemEntries, hosts_lock().as_deref(), &names)
  }

  fn load_key(&self) -> Result<Option<Zeroizing<String>>, Error> {
    match again(|| own_entry()?.get_password()) {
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

  #[cfg(target_os = "macos")]
  fn save(&self, host: &Host, token: &str) -> Result<(), Error> {
    hosts::save(&SystemEntries, hosts_lock().as_deref(), &account(host), token.trim())
  }

  #[cfg(not(target_os = "macos"))]
  fn save(&self, host: &Host, token: &str) -> Result<(), Error> {
    Ok(again(|| entry(host)?.set_password(token.trim()))?)
  }

  fn save_key(&self, text: &str) -> Result<(), Error> {
    Ok(again(|| own_entry()?.set_password(text))?)
  }
}

/// Waits until no other thread has the mutex and no other process has the file. On a system that cannot lock the file it
/// goes on without.
pub fn turn(mutex: &'static Mutex<()>, path: Option<&Path>) -> (MutexGuard<'static, ()>, Option<File>) {
  let turn = mutex.lock().unwrap_or_else(PoisonError::into_inner);
  let file = path.and_then(|path| {
    let file = open(path).and_then(|file| file.lock().map(|()| file));
    file
      .inspect_err(|error| log::warn!("cannot lock {}: {error}", path.display()))
      .ok()
  });
  (turn, file)
}

/// The name of the entry of a host, which Mako 26.12.2 and before kept each key in.
fn account(host: &Host) -> String {
  format!("{} {}", host.name(), host.address())
}

/// Calls the keyring, and once more over a new connection when the first one broke. On Linux the connection to the
/// Secret Service ends when that service restarts, and every later call would fail with it.
fn again<T>(call: impl Fn() -> ::keyring::Result<T>) -> ::keyring::Result<T> {
  retried(call, reconnect)
}

#[cfg(not(target_os = "macos"))]
fn entry(host: &Host) -> ::keyring::Result<::keyring::Entry> {
  ::keyring::Entry::new(SERVICE, &account(host))
}

/// The file that the Makos of this user lock while one changes the shared entry of the hosts.
#[cfg(target_os = "macos")]
fn hosts_lock() -> Option<PathBuf> {
  Some(dir_spec::state_home()?.join("mako/hosts.lock"))
}

/// Windows locks no file that is open only to append.
fn open(path: &Path) -> std::io::Result<File> {
  std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
  File::options()
    .read(true)
    .write(true)
    .create(true)
    .truncate(false)
    .open(path)
}

fn own_entry() -> ::keyring::Result<::keyring::Entry> {
  ::keyring::Entry::new(SERVICE, OWN_KEY)
}

/// Puts a new connection to the Secret Service in the place of the old one. It says whether there is one.
#[cfg(all(unix, not(target_os = "macos")))]
fn reconnect() -> bool {
  match zbus_secret_service_keyring_store::Store::new() {
    Ok(store) => {
      keyring_core::set_default_store(store);
      true
    }
    Err(_) => false,
  }
}

/// The keychain of macOS and the store of Windows keep no connection that could break.
#[cfg(not(all(unix, not(target_os = "macos"))))]
const fn reconnect() -> bool {
  false
}

fn retried<T>(call: impl Fn() -> ::keyring::Result<T>, reconnect: impl FnOnce() -> bool) -> ::keyring::Result<T> {
  match call() {
    Err(::keyring::Error::PlatformFailure(error)) => {
      if reconnect() {
        log::info!("the keyring failed ({error}), so Mako connects to it anew");
        call()
      } else {
        Err(::keyring::Error::PlatformFailure(error))
      }
    }
    result => result,
  }
}

#[cfg(test)]
mod tests {
  use std::sync::{
    Arc, TryLockError,
    atomic::{AtomicUsize, Ordering},
    mpsc::{Receiver, Sender, channel},
  };

  use super::*;

  /// Holds the key of this Mako alone, and counts the reads of it.
  #[derive(Default)]
  struct Counting {
    /// Tells a test that the first read has begun, and holds it until the test lets it go on.
    gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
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
      let gate = self.gate.lock().unwrap().take();
      if let Some((arrived, release)) = gate {
        arrived.send(()).unwrap();
        release.recv().unwrap();
      }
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
    use super::*;

    fn key(keyring: &impl Keyring) -> Option<String> {
      keyring.load_key().unwrap().map(|key| key.as_str().to_owned())
    }

    mod load_key {
      use pretty_assertions::assert_eq;

      use super::*;

      /// Only ends a test that hangs.
      const PATIENCE: Duration = Duration::from_secs(60);

      #[test]
      fn it_reads_again_after_a_save_after_nothing_and_after_its_time() {
        let counting = Arc::new(Counting::default());
        let mut keyring = Remembering::new(counting.clone(), Duration::MAX);
        assert_eq!(key(&keyring), None);
        assert_eq!(key(&keyring), None);
        assert_eq!(counting.reads.load(Ordering::SeqCst), 2);
        keyring.save_key("zq-old").unwrap();
        assert_eq!(key(&keyring).as_deref(), Some("zq-old"));
        assert_eq!(counting.reads.load(Ordering::SeqCst), 3);
        // The old one is still in memory here.
        keyring.save_key("zq-new").unwrap();
        assert_eq!(key(&keyring).as_deref(), Some("zq-new"));
        *counting.key.lock().unwrap() = Some("zq-other".into());
        assert_eq!(key(&keyring).as_deref(), Some("zq-new"));
        assert_eq!(counting.reads.load(Ordering::SeqCst), 4);
        keyring.time = Duration::ZERO;
        assert_eq!(key(&keyring).as_deref(), Some("zq-other"));
      }

      #[test]
      fn it_reads_the_key_once_for_hosts_that_ask_at_once() {
        let ((arrived, arrival), (go_on, release)) = (channel(), channel());
        let counting = Arc::new(Counting {
          gate: Mutex::new(Some((arrived, release))),
          key: Mutex::new(Some("zq-key".into())),
          ..Counting::default()
        });
        let keyring = Arc::new(Remembering::new(counting.clone(), Duration::MAX));
        let ask = || {
          let keyring = keyring.clone();
          std::thread::spawn(move || key(&*keyring))
        };
        let first = ask();
        arrival.recv_timeout(PATIENCE).unwrap();
        // The others need this lock too, so they wait until the first one has the key.
        assert!(matches!(keyring.kept.try_lock(), Err(TryLockError::WouldBlock)));
        let others = [ask(), ask()];
        go_on.send(()).unwrap();
        for thread in others.into_iter().chain([first]) {
          assert_eq!(thread.join().unwrap().as_deref(), Some("zq-key"));
        }
        assert_eq!(counting.reads.load(Ordering::SeqCst), 1);
      }
    }
  }

  mod retried {
    use std::cell::Cell;

    use pretty_assertions::assert_eq;

    use super::*;

    fn broken() -> ::keyring::Error {
      ::keyring::Error::PlatformFailure("org.freedesktop.Secret.Error.NoSession".into())
    }

    #[test]
    fn it_calls_once_more_over_a_new_connection_after_a_broken_one() {
      let calls = Cell::new(0);
      let call = || {
        calls.set(calls.get() + 1);
        if calls.get() == 1 { Err(broken()) } else { Ok(7) }
      };
      assert_eq!(retried(call, || true).unwrap(), 7);
      assert_eq!(calls.get(), 2);
    }

    #[test]
    fn it_does_not_call_again_for_a_locked_keyring_or_a_missing_entry() {
      for error in [
        ::keyring::Error::NoStorageAccess("locked".into()),
        ::keyring::Error::NoEntry,
      ] {
        let calls = Cell::new(0);
        let call = || -> ::keyring::Result<u8> {
          calls.set(calls.get() + 1);
          Err(match &error {
            ::keyring::Error::NoEntry => ::keyring::Error::NoEntry,
            _ => ::keyring::Error::NoStorageAccess("locked".into()),
          })
        };
        let _ = retried(call, || panic!("it connected anew"));
        assert_eq!(calls.get(), 1);
      }
    }

    #[test]
    fn it_gives_the_error_when_no_new_connection_comes() {
      let calls = Cell::new(0);
      let call = || -> ::keyring::Result<u8> {
        calls.set(calls.get() + 1);
        Err(broken())
      };
      assert!(matches!(
        retried(call, || false),
        Err(::keyring::Error::PlatformFailure(_))
      ));
      assert_eq!(calls.get(), 1);
    }
  }
}
