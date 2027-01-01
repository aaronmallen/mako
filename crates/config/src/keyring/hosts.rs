//! The keys of all hosts in one entry of the keyring. macOS asks the user about each entry that a new build of Mako
//! reads, so one entry means one question after an update, and not one for each host.
//!
//! Mako 26.12.2 and before kept an entry for each host. A key moves from there the first time Mako reads it, and stays
//! there too, so that an older Mako still finds it. A new key removes the old entry, so that no Mako uses one that is
//! out of date.

use std::{
  collections::BTreeMap,
  fs::File,
  path::Path,
  sync::{Mutex, MutexGuard},
};

use zeroize::{Zeroize, Zeroizing};

use crate::Error;

/// The name of the entry. The name of the entry of one host always has a space, so none can match this.
pub const NAME: &str = "hosts";

/// Lets one thread of this Mako change the entries at a time. The lock on the file is for the other Makos.
static TURN: Mutex<()> = Mutex::new(());

/// The entries of a keyring, by name.
pub trait Entries {
  fn get(&self, name: &str) -> ::keyring::Result<String>;
  fn remove(&self, name: &str) -> ::keyring::Result<()>;
  fn set(&self, name: &str, text: &str) -> ::keyring::Result<()>;
}

/// The key of each host, by the name of its old entry. It wipes the keys when it goes.
#[derive(Default)]
struct Keys(BTreeMap<String, String>);

impl Keys {
  fn key(&self, host: &str) -> Option<Zeroizing<String>> {
    self.0.get(host).cloned().map(Zeroizing::new)
  }
}

impl Drop for Keys {
  fn drop(&mut self) {
    self.0.values_mut().for_each(Zeroize::zeroize);
  }
}

/// The key of a host, or nothing when it has none.
type Loaded = Result<Option<Zeroizing<String>>, Error>;

/// Takes the key of a host out of both places.
pub fn delete(entries: &impl Entries, lock: Option<&Path>, host: &str) -> Result<(), Error> {
  let _turn = turn(lock)?;
  change(entries, |keys| {
    // The removed key wipes itself.
    keys.0.remove(host).map(Zeroizing::new).is_some()
  })?;
  match entries.remove(host) {
    Ok(()) | Err(::keyring::Error::NoEntry) => Ok(()),
    Err(error) => Err(error.into()),
  }
}

/// The key of a host, from the shared entry or else from its old one.
pub fn load(entries: &impl Entries, lock: Option<&Path>, host: &str) -> Loaded {
  match read(entries)?.key(host) {
    None => move_old(entries, lock, host),
    key => Ok(key),
  }
}

/// The same for several hosts, with one read of the shared entry for all keys that it holds.
pub fn load_all(entries: &impl Entries, lock: Option<&Path>, hosts: &[String]) -> Vec<Loaded> {
  let shared = read(entries);
  let load = |host: &String| match &shared {
    Ok(keys) => match keys.key(host) {
      None => move_old(entries, lock, host),
      key => Ok(key),
    },
    Err(error) => Err(Error::Invalid(error.to_string())),
  };
  hosts.iter().map(load).collect()
}

/// Keeps a new key for a host.
pub fn save(entries: &impl Entries, lock: Option<&Path>, host: &str, key: &str) -> Result<(), Error> {
  let _turn = turn(lock)?;
  change(entries, |keys| {
    let old = keys.0.insert(host.to_owned(), key.to_owned()).map(Zeroizing::new);
    old.is_none_or(|old| *old != key)
  })?;
  match entries.remove(host) {
    Ok(()) | Err(::keyring::Error::NoEntry) => Ok(()),
    Err(error) => {
      log::warn!("the keyring kept an old key of a host: {error}");
      Ok(())
    }
  }
}

/// Reads the shared entry, changes it and writes it back if `edit` says that it changed something. The caller holds the
/// `turn`.
fn change(entries: &impl Entries, edit: impl FnOnce(&mut Keys) -> bool) -> Result<(), Error> {
  let mut keys = read(entries)?;
  if edit(&mut keys) { write(entries, &keys) } else { Ok(()) }
}

/// Takes the key of a host from its old entry into the shared one, which did not hold it a moment ago.
fn move_old(entries: &impl Entries, lock: Option<&Path>, host: &str) -> Loaded {
  // Another thread or Mako can move or delete the key until this has the lock, so it reads the shared entry again.
  let (_turn, file) = super::turn(&TURN, lock);
  let mut keys = read(entries)?;
  if let Some(key) = keys.key(host) {
    return Ok(Some(key));
  }
  let key = match entries.get(host) {
    Ok(key) => Zeroizing::new(key),
    Err(::keyring::Error::NoEntry) => return Ok(None),
    Err(error) => return Err(error.into()),
  };
  if file.is_none() {
    // Another Mako can write the shared entry now, so the key moves at a later read.
    return Ok(Some(key));
  }
  keys.0.insert(host.to_owned(), key.to_string());
  // The old entry still holds it, so the next read tries again.
  if let Err(error) = write(entries, &keys) {
    log::warn!("the keyring did not take a key into its shared entry: {error}");
  }
  Ok(Some(key))
}

/// What the shared entry holds. A damaged one counts as empty, so the old entries still give their keys.
fn read(entries: &impl Entries) -> Result<Keys, Error> {
  let text = match entries.get(NAME) {
    Ok(text) => Zeroizing::new(text),
    Err(::keyring::Error::NoEntry) => return Ok(Keys::default()),
    Err(::keyring::Error::BadEncoding(_)) => {
      log::warn!("the shared entry of the keyring is damaged");
      return Ok(Keys::default());
    }
    Err(error) => return Err(error.into()),
  };
  Ok(serde_json::from_str(&text).map(Keys).unwrap_or_else(|_| {
    log::warn!("the shared entry of the keyring is damaged");
    Keys::default()
  }))
}

/// Waits for the turn to change the entries. The shared one is read and written as a whole. So without the lock, a Mako
/// could put back a key that another one just deleted.
fn turn(lock: Option<&Path>) -> Result<(MutexGuard<'static, ()>, File), Error> {
  let (turn, file) = super::turn(&TURN, lock);
  let file =
    file.ok_or_else(|| Error::Invalid("Mako cannot lock its file for the keys, so it changed no key".into()))?;
  Ok((turn, file))
}

fn write(entries: &impl Entries, keys: &Keys) -> Result<(), Error> {
  let text =
    Zeroizing::new(serde_json::to_string(&keys.0).map_err(|error| ::keyring::Error::PlatformFailure(error.into()))?);
  Ok(entries.set(NAME, &text)?)
}

#[cfg(test)]
mod tests {
  use std::{
    path::PathBuf,
    sync::{
      Arc, OnceLock, TryLockError,
      atomic::{AtomicBool, Ordering},
      mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
  };

  use super::*;

  /// A keyring in memory, which counts the reads of each entry.
  #[derive(Default)]
  struct Memory {
    entries: Mutex<BTreeMap<String, String>>,
    /// Where its lock is, once a test asks for it.
    folder: OnceLock<tempfile::TempDir>,
    /// Tells a test that the first thread is at the old entry of a host, and holds it there until the test lets it go on.
    gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    /// Whether the shared entry takes no write.
    is_full: AtomicBool,
    reads: Mutex<BTreeMap<String, usize>>,
  }

  impl Memory {
    fn holding(entries: &[(&str, &str)]) -> Self {
      let entries = entries
        .iter()
        .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()));
      Self {
        entries: Mutex::new(entries.collect()),
        ..Self::default()
      }
    }

    fn entry(&self, name: &str) -> Option<String> {
      self.entries.lock().unwrap().get(name).cloned()
    }

    fn lock(&self) -> PathBuf {
      let folder = self.folder.get_or_init(|| tempfile::tempdir().unwrap());
      folder.path().join("hosts.lock")
    }

    fn reads(&self, name: &str) -> usize {
      self.reads.lock().unwrap().get(name).copied().unwrap_or_default()
    }

    fn shared(&self) -> BTreeMap<String, String> {
      serde_json::from_str(&self.entry(NAME).unwrap()).unwrap()
    }

    /// Stops at the gate with the old entry of a host. Nobody may come to one without the turn.
    fn wait(&self, name: &str) {
      if name == NAME {
        return;
      }
      // Taken first, so that a thread that fails here closes its channel and the test ends at once.
      let gate = self.gate.lock().unwrap().take();
      assert!(is_taken(), "{name} is open to another thread");
      if let Some((arrived, release)) = gate {
        arrived.send(()).unwrap();
        release.recv().unwrap();
      }
    }
  }

  impl Entries for Memory {
    fn get(&self, name: &str) -> ::keyring::Result<String> {
      *self.reads.lock().unwrap().entry(name.to_owned()).or_default() += 1;
      let entry = self.entry(name);
      self.wait(name);
      entry.ok_or(::keyring::Error::NoEntry)
    }

    fn remove(&self, name: &str) -> ::keyring::Result<()> {
      self.wait(name);
      let removed = self.entries.lock().unwrap().remove(name);
      removed.map(|_| ()).ok_or(::keyring::Error::NoEntry)
    }

    fn set(&self, name: &str, text: &str) -> ::keyring::Result<()> {
      if name == NAME && self.is_full.load(Ordering::SeqCst) {
        return Err(::keyring::Error::NoStorageAccess("full".into()));
      }
      self.entries.lock().unwrap().insert(name.to_owned(), text.to_owned());
      Ok(())
    }
  }

  /// Whether a thread has the turn.
  fn is_taken() -> bool {
    matches!(TURN.try_lock(), Err(TryLockError::WouldBlock))
  }

  fn keys(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
      .iter()
      .map(|(name, key)| ((*name).to_owned(), (*key).to_owned()))
      .collect()
  }

  fn load_text(entries: &Memory, host: &str) -> Option<String> {
    load(entries, Some(&entries.lock()), host)
      .unwrap()
      .map(|key| key.to_string())
  }

  mod delete {
    use pretty_assertions::assert_eq;

    use super::*;

    /// Only ends a test that hangs.
    const PATIENCE: Duration = Duration::from_secs(60);

    fn delete_nas(entries: &Memory) {
      delete(entries, Some(&entries.lock()), "nas nas.lan").unwrap();
    }

    fn load_nas(entries: &Memory) {
      load(entries, Some(&entries.lock()), "nas nas.lan").unwrap();
    }

    /// Runs both at once, the second when the first is at the old entry, and gives the keyring they leave.
    fn race(entries: Memory, first: fn(&Memory), second: fn(&Memory)) -> Arc<Memory> {
      let ((arrived, arrival), (go_on, release)) = (channel(), channel());
      let entries = Arc::new(Memory {
        gate: Mutex::new(Some((arrived, release))),
        ..entries
      });
      let run = |act: fn(&Memory)| {
        let entries = entries.clone();
        std::thread::spawn(move || act(&entries))
      };
      let first = run(first);
      arrival.recv_timeout(PATIENCE).unwrap();
      let second = run(second);
      // So the second cannot change anything until the first is done.
      assert!(is_taken());
      go_on.send(()).unwrap();
      first.join().unwrap();
      second.join().unwrap();
      entries
    }

    #[test]
    fn it_keeps_the_key_deleted_when_a_read_comes_first() {
      let entries = Memory::holding(&[("nas nas.lan", "1-key")]);
      let entries = race(entries, load_nas, delete_nas);
      assert_eq!(load_text(&entries, "nas nas.lan"), None);
    }

    #[test]
    fn it_keeps_the_key_deleted_when_a_read_comes_in_between() {
      let entries = Memory::holding(&[(NAME, r#"{"nas nas.lan":"1-key"}"#), ("nas nas.lan", "1-key")]);
      let entries = race(entries, delete_nas, load_nas);
      assert_eq!(load_text(&entries, "nas nas.lan"), None);
    }

    #[test]
    fn it_takes_the_key_out_of_both_places() {
      let entries = Memory::holding(&[("nas nas.lan", "1-old"), ("pi pi.lan", "2-old")]);
      save(&entries, Some(&entries.lock()), "pi pi.lan", "2-new").unwrap();
      load(&entries, Some(&entries.lock()), "nas nas.lan").unwrap();
      delete(&entries, Some(&entries.lock()), "nas nas.lan").unwrap();
      delete(&entries, Some(&entries.lock()), "box box.lan").unwrap();
      assert_eq!(entries.entry("nas nas.lan"), None);
      assert_eq!(entries.shared(), keys(&[("pi pi.lan", "2-new")]));
    }
  }

  mod load {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_moves_a_key_into_the_shared_entry_and_leaves_the_old_one() {
      let entries = Memory::holding(&[("nas nas.lan", "1-key")]);
      assert_eq!(load_text(&entries, "nas nas.lan").as_deref(), Some("1-key"));
      assert_eq!(load_text(&entries, "nas nas.lan").as_deref(), Some("1-key"));
      assert_eq!(entries.reads("nas nas.lan"), 1);
      assert_eq!(entries.shared(), keys(&[("nas nas.lan", "1-key")]));
      assert_eq!(entries.entry("nas nas.lan").as_deref(), Some("1-key"));
    }

    #[test]
    fn it_moves_a_key_at_the_next_read_when_the_shared_entry_did_not_take_it() {
      let entries = Memory::holding(&[("nas nas.lan", "1-key")]);
      entries.is_full.store(true, Ordering::SeqCst);
      assert_eq!(load_text(&entries, "nas nas.lan").as_deref(), Some("1-key"));
      assert_eq!(entries.entry("nas nas.lan").as_deref(), Some("1-key"));
      assert_eq!(entries.entry(NAME), None);
      entries.is_full.store(false, Ordering::SeqCst);
      assert_eq!(load_text(&entries, "nas nas.lan").as_deref(), Some("1-key"));
      assert_eq!(entries.shared(), keys(&[("nas nas.lan", "1-key")]));
    }

    #[test]
    fn it_reads_the_old_entries_while_the_shared_one_is_damaged() {
      let entries = Memory::holding(&[(NAME, "zq-damaged"), ("nas nas.lan", "1-key")]);
      assert_eq!(load_text(&entries, "nas nas.lan").as_deref(), Some("1-key"));
      assert_eq!(load_text(&entries, "pi pi.lan"), None);
      assert_eq!(entries.shared(), keys(&[("nas nas.lan", "1-key")]));
    }
  }

  mod load_all {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_reads_the_shared_entry_once_and_the_old_one_of_a_host_that_is_not_there() {
      let shared = r#"{"box box.lan":"1-key","nas nas.lan":"2-key"}"#;
      let entries = Memory::holding(&[(NAME, shared), ("nas nas.lan", "2-old"), ("pi pi.lan", "3-key")]);
      let load = |hosts: &[&str]| -> Vec<_> {
        let hosts: Vec<_> = hosts.iter().map(ToString::to_string).collect();
        let keys = load_all(&entries, Some(&entries.lock()), &hosts).into_iter();
        keys.map(|key| key.unwrap().map(|key| key.to_string())).collect()
      };
      assert_eq!(
        load(&["nas nas.lan", "box box.lan"]),
        [Some("2-key".into()), Some("1-key".into())]
      );
      assert_eq!((entries.reads(NAME), entries.reads("nas nas.lan")), (1, 0));
      let found = load(&["box box.lan", "pi pi.lan", "attic attic.lan"]);
      assert_eq!(found, [Some("1-key".into()), Some("3-key".into()), None]);
      assert_eq!(entries.shared().len(), 3);
    }
  }

  mod save {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_each_key_that_threads_save_at_once() {
      let entries = Arc::new(Memory::default());
      let threads: Vec<_> = (0..8)
        .map(|number| {
          let entries = entries.clone();
          std::thread::spawn(move || {
            save(&*entries, Some(&entries.lock()), &format!("host-{number} a"), "key").unwrap();
          })
        })
        .collect();
      threads.into_iter().for_each(|thread| thread.join().unwrap());
      assert_eq!(entries.shared().len(), 8);
    }

    #[test]
    fn it_keeps_every_old_key_when_the_shared_entry_does_not_take_the_new_one() {
      let shared = r#"{"pi pi.lan":"2-key"}"#;
      let entries = Memory::holding(&[(NAME, shared), ("nas nas.lan", "1-old")]);
      entries.is_full.store(true, Ordering::SeqCst);
      assert!(save(&entries, Some(&entries.lock()), "nas nas.lan", "1-new").is_err());
      assert_eq!(entries.entry("nas nas.lan").as_deref(), Some("1-old"));
      assert_eq!(entries.entry(NAME).as_deref(), Some(shared));
    }

    #[test]
    fn it_leaves_the_shared_entry_alone_when_nothing_changes() {
      // Mako writes no spaces, so a write would show.
      let text = r#"{ "nas nas.lan": "1-key" }"#;
      let entries = Memory::holding(&[(NAME, text)]);
      save(&entries, Some(&entries.lock()), "nas nas.lan", "1-key").unwrap();
      delete(&entries, Some(&entries.lock()), "pi pi.lan").unwrap();
      assert_eq!(entries.entry(NAME).as_deref(), Some(text));
      save(&entries, Some(&entries.lock()), "nas nas.lan", "1-new").unwrap();
      assert_eq!(entries.shared(), keys(&[("nas nas.lan", "1-new")]));
    }

    #[test]
    fn it_puts_the_key_in_the_shared_entry_and_removes_the_old_one() {
      let entries = Memory::holding(&[("nas nas.lan", "1-old")]);
      save(&entries, Some(&entries.lock()), "nas nas.lan", "1-new").unwrap();
      assert_eq!(entries.entry("nas nas.lan"), None);
      assert_eq!(entries.shared(), keys(&[("nas nas.lan", "1-new")]));
      assert_eq!(load_text(&entries, "nas nas.lan").as_deref(), Some("1-new"));
    }
  }

  mod turn {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_changes_no_entry_without_the_lock_and_still_reads() {
      let held = [
        (NAME, r#"{"pi pi.lan":"2-key"}"#),
        ("nas nas.lan", "1-key"),
        ("pi pi.lan", "2-old"),
      ];
      let entries = Memory::holding(&held);
      // A file in the place of the folder, so nobody can open the one to lock.
      std::fs::write(entries.lock(), "").unwrap();
      let unusable = entries.lock().join("hosts.lock");
      for lock in [None, Some(unusable.as_path())] {
        for host in ["nas nas.lan", "pi pi.lan"] {
          assert!(save(&entries, lock, host, "3-key").is_err());
          assert!(delete(&entries, lock, host).is_err());
        }
        let found = load(&entries, lock, "nas nas.lan").unwrap();
        assert_eq!(found.as_deref().map(String::as_str), Some("1-key"));
        for (name, text) in held {
          assert_eq!(entries.entry(name).as_deref(), Some(text));
        }
      }
    }
  }
}
