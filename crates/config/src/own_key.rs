//! The key that proves to an agent which Mako this is. There is one for each user on each computer, for all agents.

use std::{
  fs::File,
  sync::{Mutex, MutexGuard},
};

use mako_model::Key;
use zeroize::Zeroizing;

use crate::{Error, Keyring, keyring};

/// Lets one thread of this Mako make a key at a time, also where the system cannot lock a file.
static TURN: Mutex<()> = Mutex::new(());

/// Why there is no key to use.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum KeyError {
  /// Something is in the entry, but it is no key.
  #[error("the key of this Mako in your system keyring is damaged")]
  Damaged,
  /// The keyring is locked or does not answer, so nobody knows whether it holds a key.
  #[error("{0}")]
  NoAnswer(String),
  /// Mako made a key, and the keyring did not keep it.
  #[error("{0}")]
  NotSaved(String),
}

/// The key of this Mako, or nothing when it has none yet.
pub fn load_key(keyring: &dyn Keyring) -> Result<Option<Key>, KeyError> {
  parse(keyring.load_key())
}

/// The key of this Mako, which this makes when there is none. It never writes over anything.
pub fn make_key(keyring: &dyn Keyring) -> Result<Key, KeyError> {
  let _turn = turn(keyring);
  match load_key(keyring)? {
    Some(key) => Ok(key),
    None => save_new(keyring),
  }
}

/// Puts a new key in the place of a damaged one. The user has to agree first, since each agent then has to approve this
/// Mako again. A sound key stays, so of two Makos that both do this the second one gets the key of the first.
pub fn replace_key(keyring: &dyn Keyring) -> Result<Key, KeyError> {
  let _turn = turn(keyring);
  // Another Mako can have made the key since this one saw the damage.
  match parse(keyring.load_key_anew()) {
    Ok(Some(key)) => Ok(key),
    Ok(None) | Err(KeyError::Damaged) => save_new(keyring),
    Err(error) => Err(error),
  }
}

fn parse(text: Result<Option<Zeroizing<String>>, Error>) -> Result<Option<Key>, KeyError> {
  let text = text.map_err(|error| KeyError::NoAnswer(error.to_string()))?;
  text.map(|text| text.parse().map_err(|_| KeyError::Damaged)).transpose()
}

/// Gives what the keyring kept, since that is what the next start of Mako reads.
fn save_new(keyring: &dyn Keyring) -> Result<Key, KeyError> {
  let not_saved = |error: &dyn std::fmt::Display| KeyError::NotSaved(error.to_string());
  let key = Key::random().map_err(|error| not_saved(&error))?;
  keyring.save_key(&key.to_text()).map_err(|error| not_saved(&error))?;
  match load_key(keyring) {
    Ok(Some(key)) => Ok(key),
    Ok(None) | Err(KeyError::Damaged) => Err(not_saved(&"your system keyring did not keep the key")),
    Err(error) => Err(not_saved(&error)),
  }
}

/// Waits until no other thread and no other Mako of this user makes a key. No keyring can save only when nothing is
/// there, so two of them could otherwise write over each other. On a system that cannot lock the file it goes on: an
/// approval names its key, so such a mix-up shows and lets nobody in.
fn turn(keyring: &dyn Keyring) -> (MutexGuard<'static, ()>, Option<File>) {
  keyring::turn(&TURN, keyring.lock_path().as_deref())
}

#[cfg(test)]
mod tests {
  use std::{
    fs::TryLockError,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
      Arc,
      atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
  };

  use super::*;
  use crate::{Host, Remembering};

  /// Where the second process finds the folder that both use.
  const FOLDER: &str = "MAKO_TEST_KEY_FOLDER";

  /// A keyring in a folder, which two processes can share.
  struct Shelf {
    folder: PathBuf,
    /// Whether a save is lost without a word.
    is_leaky: bool,
    /// What stops each call, by its name.
    stopped: Arc<Mutex<Vec<&'static str>>>,
    /// Runs in the middle of a save.
    while_saving: Box<dyn Fn() + Send + Sync>,
  }

  impl Shelf {
    fn new(folder: &Path) -> Self {
      Self {
        folder: folder.into(),
        is_leaky: false,
        stopped: Arc::default(),
        while_saving: Box::new(|| ()),
      }
    }

    fn check(&self, call: &str) -> Result<(), Error> {
      if self.stopped.lock().unwrap().contains(&call) {
        return Err(Error::Invalid(format!("cannot {call}")));
      }
      Ok(())
    }

    fn entry(&self) -> PathBuf {
      self.folder.join("key")
    }
  }

  impl Keyring for Shelf {
    fn delete(&self, _: &Host) -> Result<(), Error> {
      Ok(())
    }

    fn load(&self, _: &Host) -> Result<Option<Zeroizing<String>>, Error> {
      Ok(None)
    }

    fn load_key(&self) -> Result<Option<Zeroizing<String>>, Error> {
      self.check("load")?;
      Ok(std::fs::read_to_string(self.entry()).ok().map(Zeroizing::new))
    }

    fn lock_path(&self) -> Option<PathBuf> {
      Some(self.folder.join("state/key.lock"))
    }

    fn save(&self, _: &Host, _: &str) -> Result<(), Error> {
      Ok(())
    }

    fn save_key(&self, text: &str) -> Result<(), Error> {
      self.check("save")?;
      (self.while_saving)();
      if !self.is_leaky {
        std::fs::write(self.entry(), text)?;
      }
      Ok(())
    }
  }

  mod load_key {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_tells_four_answers_apart_and_saves_nothing() {
      let folder = tempfile::tempdir().unwrap();
      let shelf = Shelf::new(folder.path());
      assert!(load_key(&shelf).unwrap().is_none());
      let key = Key::random().unwrap();
      std::fs::write(shelf.entry(), key.to_text().as_bytes()).unwrap();
      assert_eq!(load_key(&shelf).unwrap().unwrap().public(), key.public());
      std::fs::write(shelf.entry(), "").unwrap();
      assert_eq!(load_key(&shelf).unwrap_err(), KeyError::Damaged);
      shelf.stopped.lock().unwrap().push("load");
      assert_eq!(load_key(&shelf).unwrap_err(), KeyError::NoAnswer("cannot load".into()));
      assert_eq!(std::fs::read(shelf.entry()).unwrap(), b"");
    }
  }

  mod make_key {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_goes_on_where_the_file_cannot_be_locked() {
      let folder = tempfile::tempdir().unwrap();
      std::fs::write(folder.path().join("state"), "in the way").unwrap();
      let shelf = Shelf::new(folder.path());
      let key = make_key(&shelf).unwrap();
      assert_eq!(load_key(&shelf).unwrap().unwrap().public(), key.public());
    }

    #[test]
    fn it_makes_one_only_when_there_is_none() {
      let folder = tempfile::tempdir().unwrap();
      let shelf = Shelf::new(folder.path());
      shelf.stopped.lock().unwrap().push("load");
      assert!(matches!(make_key(&shelf), Err(KeyError::NoAnswer(_))));
      assert!(!shelf.entry().exists());
      shelf.stopped.lock().unwrap().clear();
      let key = make_key(&shelf).unwrap();
      assert_eq!(make_key(&shelf).unwrap().public(), key.public());
      std::fs::write(shelf.entry(), "mako-damaged").unwrap();
      assert_eq!(make_key(&shelf).unwrap_err(), KeyError::Damaged);
      assert_eq!(std::fs::read(shelf.entry()).unwrap(), b"mako-damaged");
    }

    #[test]
    fn it_says_why_a_key_was_not_saved() {
      let folder = tempfile::tempdir().unwrap();
      let mut shelf = Shelf::new(folder.path());
      shelf.stopped.lock().unwrap().push("save");
      assert_eq!(make_key(&shelf).unwrap_err(), KeyError::NotSaved("cannot save".into()));
      shelf.stopped.lock().unwrap().clear();
      shelf.is_leaky = true;
      assert!(matches!(make_key(&shelf), Err(KeyError::NotSaved(_))));
      assert!(load_key(&shelf).unwrap().is_none());
    }

    /// The second process is this test program once more, with a variable that names the folder. It starts while the first
    /// one saves its key.
    #[test]
    fn it_takes_turns_with_another_process() {
      if let Ok(folder) = std::env::var(FOLDER) {
        let shelf = Shelf::new(folder.as_ref());
        let lock = File::open(shelf.lock_path().unwrap()).unwrap();
        println!("locked {}", matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));
        drop(lock);
        println!("key {}", make_key(&shelf).unwrap().public().id());
        return;
      }
      let folder = tempfile::tempdir().unwrap();
      let other = Arc::new(Mutex::new(None));
      let mut shelf = Shelf::new(folder.path());
      shelf.while_saving = Box::new({
        let (folder, other) = (folder.path().to_owned(), other.clone());
        move || {
          let mut process = Command::new(std::env::current_exe().unwrap())
            .args(["it_takes_turns_with_another_process", "--nocapture"])
            .env(FOLDER, &folder)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
          let mut lines = BufReader::new(process.stdout.take().unwrap())
            .lines()
            .map(Result::unwrap);
          let line = lines.find(|line| line.contains("locked ")).unwrap();
          assert!(line.ends_with("locked true"), "{line}");
          *other.lock().unwrap() = Some((process, lines));
        }
      });
      let key = make_key(&shelf).unwrap();
      let (mut process, mut lines) = other.lock().unwrap().take().unwrap();
      let line = lines.find(|line| line.starts_with("key ")).unwrap();
      assert_eq!(line, format!("key {}", key.public().id()));
      lines.for_each(drop);
      assert!(process.wait().unwrap().success());
    }
  }

  mod replace_key {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_the_key_that_another_mako_just_made() {
      let folder = tempfile::tempdir().unwrap();
      let (saves, stopped) = (Arc::new(AtomicUsize::new(0)), Arc::<Mutex<Vec<_>>>::default());
      let makos = [(); 2].map(|()| {
        let mut shelf = Shelf::new(folder.path());
        let saves = saves.clone();
        shelf.stopped = stopped.clone();
        shelf.while_saving = Box::new(move || {
          saves.fetch_add(1, Ordering::SeqCst);
        });
        Remembering::new(shelf, Duration::MAX)
      });
      let entry = folder.path().join("key");
      std::fs::write(&entry, "mako-damaged").unwrap();
      for mako in &makos {
        assert_eq!(load_key(mako).unwrap_err(), KeyError::Damaged);
      }
      stopped.lock().unwrap().push("load");
      assert!(matches!(replace_key(&makos[0]), Err(KeyError::NoAnswer(_))));
      assert_eq!(std::fs::read(&entry).unwrap(), b"mako-damaged");
      stopped.lock().unwrap().clear();
      let [first, second] = makos.map(|mako| *replace_key(&mako).unwrap().public());
      assert_eq!((first, saves.load(Ordering::SeqCst)), (second, 1));
    }

    #[test]
    fn it_takes_the_place_of_a_damaged_key_alone() {
      let folder = tempfile::tempdir().unwrap();
      let shelf = Shelf::new(folder.path());
      std::fs::write(shelf.entry(), "mako-damaged").unwrap();
      shelf.stopped.lock().unwrap().push("load");
      assert!(matches!(replace_key(&shelf), Err(KeyError::NoAnswer(_))));
      shelf.stopped.lock().unwrap().clear();
      let key = replace_key(&shelf).unwrap();
      assert_eq!(replace_key(&shelf).unwrap().public(), key.public());
      assert_eq!(load_key(&shelf).unwrap().unwrap().public(), key.public());
    }
  }
}
