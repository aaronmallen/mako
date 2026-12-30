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
  sync::{Mutex, MutexGuard, PoisonError},
};

use zeroize::{Zeroize, Zeroizing};

use crate::Error;

/// The name of the entry. The name of the entry of one host always has a space, so none can match this.
pub const NAME: &str = "hosts";

/// Lets one thread of this Mako change the entries at a time, also where the system cannot lock a file.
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

impl Drop for Keys {
  fn drop(&mut self) {
    self.0.values_mut().for_each(Zeroize::zeroize);
  }
}

/// Takes the key of a host out of both places.
pub fn delete(entries: &impl Entries, lock: Option<&Path>, host: &str) -> Result<(), Error> {
  let _turn = turn(lock);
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
pub fn load(entries: &impl Entries, lock: Option<&Path>, host: &str) -> Result<Option<Zeroizing<String>>, Error> {
  if let Some(key) = read(entries)?.0.get(host) {
    return Ok(Some(Zeroizing::new(key.clone())));
  }
  // Another thread or Mako can move or delete the key until this has the lock, so it reads the shared entry again.
  let _turn = turn(lock);
  let mut keys = read(entries)?;
  if let Some(key) = keys.0.get(host) {
    return Ok(Some(Zeroizing::new(key.clone())));
  }
  let key = match entries.get(host) {
    Ok(key) => Zeroizing::new(key),
    Err(::keyring::Error::NoEntry) => return Ok(None),
    Err(error) => return Err(error.into()),
  };
  keys.0.insert(host.to_owned(), key.to_string());
  // The old entry still holds it, so the next read tries again.
  if let Err(error) = write(entries, &keys) {
    log::warn!("the keyring did not take a key into its shared entry: {error}");
  }
  Ok(Some(key))
}

/// Keeps a new key for a host.
pub fn save(entries: &impl Entries, lock: Option<&Path>, host: &str, key: &str) -> Result<(), Error> {
  let _turn = turn(lock);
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

/// Waits until no other thread and no other Mako of this user changes the keys of the hosts.
fn turn(lock: Option<&Path>) -> (MutexGuard<'static, ()>, Option<File>) {
  let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
  let file = lock.and_then(|path| {
    let file = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))
      .and_then(|()| {
        File::options()
          .read(true)
          .write(true)
          .create(true)
          .truncate(false)
          .open(path)
      })
      .and_then(|file| file.lock().map(|()| file));
    file
      .inspect_err(|error| log::warn!("cannot lock {}: {error}", path.display()))
      .ok()
  });
  (turn, file)
}

fn write(entries: &impl Entries, keys: &Keys) -> Result<(), Error> {
  let text =
    Zeroizing::new(serde_json::to_string(&keys.0).map_err(|error| ::keyring::Error::PlatformFailure(error.into()))?);
  Ok(entries.set(NAME, &text)?)
}

#[cfg(test)]
mod tests {
  use std::{sync::Arc, time::Duration};

  use super::*;

  /// A keyring in memory, which counts the reads of each entry.
  #[derive(Default)]
  struct Memory {
    entries: Mutex<BTreeMap<String, String>>,
    /// How long it takes to give or remove the old entry of a host, so that two threads meet there.
    pause: Duration,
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

    fn reads(&self, name: &str) -> usize {
      self.reads.lock().unwrap().get(name).copied().unwrap_or_default()
    }

    fn shared(&self) -> BTreeMap<String, String> {
      serde_json::from_str(&self.entry(NAME).unwrap()).unwrap()
    }

    fn wait(&self, name: &str) {
      if name != NAME {
        std::thread::sleep(self.pause);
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
      self.entries.lock().unwrap().insert(name.to_owned(), text.to_owned());
      Ok(())
    }
  }

  fn keys(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
      .iter()
      .map(|(name, key)| ((*name).to_owned(), (*key).to_owned()))
      .collect()
  }

  fn load_text(entries: &Memory, host: &str) -> Option<String> {
    load(entries, None, host).unwrap().map(|key| key.to_string())
  }

  mod delete {
    use pretty_assertions::assert_eq;

    use super::*;

    fn delete_nas(entries: &Memory) {
      delete(entries, None, "nas nas.lan").unwrap();
    }

    fn load_nas(entries: &Memory) {
      load(entries, None, "nas nas.lan").unwrap();
    }

    /// Runs both at once, the second when the first is at the old entry, and gives the keyring they leave.
    fn race(
      entries: Memory,
      first: fn(&Memory),
      is_there: impl Fn(&Memory) -> bool,
      second: fn(&Memory),
    ) -> Arc<Memory> {
      let entries = Arc::new(Memory {
        pause: Duration::from_millis(100),
        ..entries
      });
      let thread = {
        let entries = entries.clone();
        std::thread::spawn(move || first(&entries))
      };
      while !is_there(&entries) {
        std::thread::yield_now();
      }
      second(&entries);
      thread.join().unwrap();
      entries
    }

    #[test]
    fn it_keeps_the_key_deleted_when_a_read_comes_first() {
      let entries = Memory::holding(&[("nas nas.lan", "1-key")]);
      let entries = race(
        entries,
        load_nas,
        |entries| entries.reads("nas nas.lan") > 0,
        delete_nas,
      );
      assert_eq!(load_text(&entries, "nas nas.lan"), None);
    }

    #[test]
    fn it_keeps_the_key_deleted_when_a_read_comes_in_between() {
      let entries = Memory::holding(&[(NAME, r#"{"nas nas.lan":"1-key"}"#), ("nas nas.lan", "1-key")]);
      let entries = race(entries, delete_nas, |entries| entries.shared().is_empty(), load_nas);
      assert_eq!(load_text(&entries, "nas nas.lan"), None);
    }

    #[test]
    fn it_takes_the_key_out_of_both_places() {
      let entries = Memory::holding(&[("nas nas.lan", "1-old"), ("pi pi.lan", "2-old")]);
      save(&entries, None, "pi pi.lan", "2-new").unwrap();
      load(&entries, None, "nas nas.lan").unwrap();
      delete(&entries, None, "nas nas.lan").unwrap();
      delete(&entries, None, "box box.lan").unwrap();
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
    fn it_reads_the_old_entries_while_the_shared_one_is_damaged() {
      let entries = Memory::holding(&[(NAME, "zq-damaged"), ("nas nas.lan", "1-key")]);
      assert_eq!(load_text(&entries, "nas nas.lan").as_deref(), Some("1-key"));
      assert_eq!(load_text(&entries, "pi pi.lan"), None);
      assert_eq!(entries.shared(), keys(&[("nas nas.lan", "1-key")]));
    }
  }

  mod save {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_each_key_that_threads_save_at_once() {
      let folder = tempfile::tempdir().unwrap();
      let lock = folder.path().join("hosts.lock");
      let entries = Arc::new(Memory::default());
      let threads: Vec<_> = (0..8)
        .map(|number| {
          let (entries, lock) = (entries.clone(), lock.clone());
          std::thread::spawn(move || save(&*entries, Some(&lock), &format!("host-{number} a"), "key").unwrap())
        })
        .collect();
      threads.into_iter().for_each(|thread| thread.join().unwrap());
      assert_eq!(entries.shared().len(), 8);
    }

    #[test]
    fn it_leaves_the_shared_entry_alone_when_nothing_changes() {
      // Mako writes no spaces, so a write would show.
      let text = r#"{ "nas nas.lan": "1-key" }"#;
      let entries = Memory::holding(&[(NAME, text)]);
      save(&entries, None, "nas nas.lan", "1-key").unwrap();
      delete(&entries, None, "pi pi.lan").unwrap();
      assert_eq!(entries.entry(NAME).as_deref(), Some(text));
      save(&entries, None, "nas nas.lan", "1-new").unwrap();
      assert_eq!(entries.shared(), keys(&[("nas nas.lan", "1-new")]));
    }

    #[test]
    fn it_puts_the_key_in_the_shared_entry_and_removes_the_old_one() {
      let entries = Memory::holding(&[("nas nas.lan", "1-old")]);
      save(&entries, None, "nas nas.lan", "1-new").unwrap();
      assert_eq!(entries.entry("nas nas.lan"), None);
      assert_eq!(entries.shared(), keys(&[("nas nas.lan", "1-new")]));
      assert_eq!(load_text(&entries, "nas nas.lan").as_deref(), Some("1-new"));
    }
  }
}
