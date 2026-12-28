//! The one file of the watcher. Two files could disagree after a crash, so each save writes all of it.

use std::{
  io::{ErrorKind, Result},
  path::PathBuf,
  time::Duration,
};

use mako_files::rights;
use mako_model::{Bytes, Edit, EditRefusal, ItemId, Setup};
use serde::{Deserialize, Serialize};

use crate::edit::edit;

/// The number of the format that this version writes. A file with a higher one is from a newer version.
const FORMAT: u32 = 1;
const NAME: &str = "watcher.json";
/// How long to wait after a save that failed.
const PAUSE: Duration = Duration::from_secs(60);

/// It stays the same for as long as the file lives, so a Mako can tell whether it still talks to the same setup.
pub type FileId = Bytes<16>;

/// `watcher.json` in a state folder that this process holds alone.
pub struct StateFile(PathBuf);

impl StateFile {
  pub fn new(folder: &std::path::Path) -> Self {
    Self(folder.join(NAME))
  }

  /// Puts a file that only this user can open in the place of one that others can.
  fn close(&self, contents: &[u8]) {
    let is_closed = |rights: rights::Rights| rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others;
    if rights::read(&self.0).is_ok_and(is_closed) {
      return;
    }
    match mako_files::save(&self.0, contents) {
      Ok(()) => log::warn!("others could open {NAME}, which holds keys, and now they cannot"),
      Err(_) => log::error!("others may be able to open {NAME}, which holds keys, and the watcher cannot change that"),
    }
  }
}

impl Storage for StateFile {
  fn read(&self) -> Result<Option<Vec<u8>>> {
    if mako_files::sweep(&self.0).is_err() {
      log::warn!("cannot look for what an earlier save of {NAME} left behind");
    }
    match std::fs::read(&self.0) {
      Ok(contents) => {
        self.close(&contents);
        Ok(Some(contents))
      }
      Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
      Err(error) => Err(error),
    }
  }

  fn write(&self, contents: &[u8]) -> Result<()> {
    mako_files::save(&self.0, contents)
  }
}

/// Where the contents of the file lie.
pub trait Storage: Send {
  /// Reads all of it, or nothing when there is no file.
  fn read(&self) -> Result<Option<Vec<u8>>>;

  /// Puts these contents in the place of the old ones. After a stop, the one or the other is there.
  fn write(&self, contents: &[u8]) -> Result<()>;
}

/// All that the watcher keeps. It has one owner, which makes one change at a time, so nothing gets between a check, a
/// save and the moment when the change counts.
pub struct Store {
  contents: Contents,
  /// When the last save failed, if it did.
  failed: Option<Duration>,
  storage: Box<dyn Storage>,
}

impl Store {
  /// Reads the file, or starts with an empty setup when there is none. It leaves a file that it cannot use as it is.
  /// `now` is the time by a clock that never goes back.
  pub fn open(storage: impl Storage + 'static, now: Duration) -> std::result::Result<Self, Unusable> {
    let read = storage
      .read()
      .map_err(|_| Unusable::Unreadable)
      .and_then(|file| file.as_deref().map(parse).transpose());
    let contents = read.inspect_err(|reason| log::error!("the watcher does not run, since {reason}"))?;
    let is_new = contents.is_none();
    let mut store = Self {
      contents: contents.unwrap_or_else(Contents::new),
      failed: None,
      storage: Box::new(storage),
    };
    if is_new {
      store.save(now);
    }
    Ok(store)
  }

  /// Whether the last save worked.
  pub const fn can_write(&self) -> bool {
    self.failed.is_none()
  }

  /// Makes one change and saves it. It counts only once it is saved.
  pub fn edit(&mut self, now: Duration, change: Edit) -> std::result::Result<ItemId, EditRefusal> {
    let edited = edit(&self.contents.setup, change)?;
    let old = std::mem::replace(&mut self.contents.setup, edited.setup);
    if self.save(now) {
      return Ok(edited.id);
    }
    self.contents.setup = old;
    Err(EditRefusal::CannotWrite)
  }

  pub const fn id(&self) -> FileId {
    self.contents.id
  }

  pub const fn setup(&self) -> &Setup {
    &self.contents.setup
  }

  /// Tries a save that failed again, once a minute. Call it at least every few seconds.
  pub fn step(&mut self, now: Duration) {
    if self.failed.is_some_and(|failed| now.saturating_sub(failed) >= PAUSE) {
      self.save(now);
    }
  }

  /// Writes the file, and says whether that worked.
  fn save(&mut self, now: Duration) -> bool {
    let bytes = serde_json::to_vec(&self.contents).expect("all of it can be JSON");
    let is_saved = self.storage.write(&bytes).is_ok();
    if is_saved != self.can_write() {
      if is_saved {
        log::info!("the watcher can write {NAME} again");
      } else {
        log::error!("the watcher cannot write {NAME}, and will try again each minute");
      }
    }
    self.failed = (!is_saved).then_some(now);
    is_saved
  }
}

/// Why the watcher cannot use its file. It holds no word of the error, since that can quote the file.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Unusable {
  #[error("{NAME} is damaged. To start with an empty setup, move the file away and start the agent again")]
  Damaged,
  #[error("a newer version wrote {NAME}. Update this agent, or move the file away and start the agent again")]
  Newer,
  #[error("the agent may not read {NAME}")]
  Unreadable,
}

/// The file as it is written.
#[derive(Deserialize, Serialize)]
struct Contents {
  format: u32,
  id: FileId,
  setup: Setup,
}

impl Contents {
  fn new() -> Self {
    Self {
      format: FORMAT,
      id: FileId::random().expect("the system gives random numbers"),
      setup: Setup::default(),
    }
  }
}

fn parse(bytes: &[u8]) -> std::result::Result<Contents, Unusable> {
  #[derive(Deserialize)]
  struct Head {
    format: u32,
  }

  // A newer version may have changed all the rest.
  let head: Head = serde_json::from_slice(bytes).map_err(|_| Unusable::Damaged)?;
  if head.format > FORMAT {
    return Err(Unusable::Newer);
  }
  let contents: Contents = serde_json::from_slice(bytes).map_err(|_| Unusable::Damaged)?;
  contents.setup.check().map_err(|_| Unusable::Damaged)?;
  Ok(contents)
}

#[cfg(test)]
mod tests {
  use std::{path::Path, sync::LazyLock};

  use mako_model::{HostSource, ItemEdit, WatchedHost};
  use mako_stand_in::leaks;

  use super::*;
  use crate::recorder::LINES;

  /// The file as this version writes it. It stays, so that each later version proves that it can read it.
  const WRITTEN: &str = include_str!("../tests-data/watcher-1.json");

  fn add(name: &str) -> Edit {
    Edit::Host(ItemEdit::Add(WatchedHost::new(name, "192.0.2.1", HostSource::Agent)))
  }

  fn names(store: &Store) -> Vec<&str> {
    store
      .setup()
      .hosts
      .iter()
      .map(|item| item.value().name().as_str())
      .collect()
  }

  fn open(folder: &Path) -> std::result::Result<Store, Unusable> {
    Store::open(StateFile::new(folder), Duration::ZERO)
  }

  mod store {
    use super::*;

    mod edit {
      use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
      };

      use pretty_assertions::assert_eq;

      use super::*;

      /// A disk that can be full.
      struct Disk {
        file: StateFile,
        is_full: Arc<AtomicBool>,
      }

      impl Storage for Disk {
        fn read(&self) -> Result<Option<Vec<u8>>> {
          self.file.read()
        }

        fn write(&self, contents: &[u8]) -> Result<()> {
          if self.is_full.load(Ordering::Relaxed) {
            return Err(ErrorKind::StorageFull.into());
          }
          self.file.write(contents)
        }
      }

      #[test]
      fn it_keeps_the_old_setup_when_the_save_fails_and_tries_again() {
        let folder = tempfile::tempdir().unwrap();
        let is_full = Arc::new(AtomicBool::new(false));
        let disk = Disk {
          file: StateFile::new(folder.path()),
          is_full: is_full.clone(),
        };
        let mut store = Store::open(disk, Duration::ZERO).unwrap();
        store.edit(Duration::ZERO, add("one")).unwrap();
        is_full.store(true, Ordering::Relaxed);
        let start = Duration::from_secs(100);
        assert_eq!(store.edit(start, add("two")), Err(EditRefusal::CannotWrite));
        assert_eq!((names(&store), store.can_write()), (vec!["one"], false));
        assert_eq!(names(&open(folder.path()).unwrap()), ["one"]);
        // A change that is wrong hears so first.
        assert!(matches!(store.edit(start, add("one")), Err(EditRefusal::Check(_))));
        is_full.store(false, Ordering::Relaxed);
        store.step(start + Duration::from_secs(59));
        assert!(!store.can_write());
        store.step(start + Duration::from_secs(60));
        assert!(store.can_write());
        // A change does not wait for the minute.
        is_full.store(true, Ordering::Relaxed);
        store.edit(start, add("two")).unwrap_err();
        is_full.store(false, Ordering::Relaxed);
        store.edit(start, add("two")).unwrap();
        assert_eq!((names(&store), store.can_write()), (vec!["one", "two"], true));
      }

      #[test]
      fn it_keeps_two_changes_of_the_same_moment() {
        let folder = tempfile::tempdir().unwrap();
        let store = Mutex::new(open(folder.path()).unwrap());
        std::thread::scope(|scope| {
          for name in ["one", "two"] {
            let store = &store;
            scope.spawn(move || store.lock().unwrap().edit(Duration::ZERO, add(name)).unwrap());
          }
        });
        let id = store.lock().unwrap().id();
        drop(store);
        let again = open(folder.path()).unwrap();
        let mut names = names(&again);
        names.sort_unstable();
        assert_eq!((names, again.id()), (vec!["one", "two"], id));
      }
    }

    mod open {
      use mako_files::rights::share;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_closes_a_file_that_others_can_open() {
        for access in ["r", "w"] {
          let folder = tempfile::tempdir().unwrap();
          let path = folder.path().join(NAME);
          std::fs::write(&path, WRITTEN).unwrap();
          share(&path, access);
          open(folder.path()).unwrap();
          let rights = rights::read(&path).unwrap();
          assert!(rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others);
          assert_eq!(std::fs::read_to_string(&path).unwrap(), WRITTEN);
        }
      }

      #[test]
      fn it_leaves_a_file_that_it_cannot_use_and_says_no_word_of_it() {
        LazyLock::force(&LINES);
        let marked = serde_json::to_string(&leaks::setup()).unwrap();
        let id = "0".repeat(32);
        let whole = format!(r#"{{"format":1,"id":"{id}","setup":{marked}}}"#);
        assert!(parse(whole.as_bytes()).is_ok());
        let newer = whole.replace(r#""format":1"#, r#""format":2"#);
        let odd = whole.replace(r#""minutes":1"#, r#""minutes":0"#);
        let half = whole[..whole.len() / 2].to_owned();
        let wrong = whole.replace(r#""rules":["#, &format!(r#""rules":["{}","#, leaks::error()));
        for (text, reason) in [
          (newer.as_str(), Unusable::Newer),
          (r#"{"format":7,"moon":"full"}"#, Unusable::Newer),
          (&odd, Unusable::Damaged),
          (&half, Unusable::Damaged),
          (&wrong, Unusable::Damaged),
          ("", Unusable::Damaged),
        ] {
          let folder = tempfile::tempdir().unwrap();
          let path = folder.path().join(NAME);
          mako_files::save(&path, text.as_bytes()).unwrap();
          let error = open(folder.path()).err().unwrap();
          assert_eq!(error, reason);
          assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
          assert_eq!(leaks::find(format!("{error} {error:?}").as_bytes()), Default::default());
          // Without the file, it starts again with nothing.
          std::fs::rename(&path, folder.path().join("aside")).unwrap();
          assert_eq!(*open(folder.path()).unwrap().setup(), Setup::default());
        }
        let log = LINES.text();
        assert!(log.contains("a newer version wrote watcher.json"));
        assert!(log.contains("watcher.json is damaged"));
        assert_eq!(leaks::find(log.as_bytes()), Default::default());
      }

      #[test]
      fn it_leaves_a_file_that_it_may_not_read() {
        let folder = tempfile::tempdir().unwrap();
        // Nobody can read a folder as a file, whatever the user may do.
        std::fs::create_dir(folder.path().join(NAME)).unwrap();
        assert_eq!(open(folder.path()).err(), Some(Unusable::Unreadable));
      }

      #[test]
      fn it_reads_the_file_that_this_version_wrote() {
        let contents = parse(WRITTEN.as_bytes()).unwrap();
        assert_eq!(contents.setup, leaks::setup());
        assert_eq!(serde_json::to_string(&contents).unwrap(), WRITTEN.trim_end());
      }

      #[test]
      fn it_starts_with_an_empty_setup_in_a_file_for_this_user_alone() {
        let folder = tempfile::tempdir().unwrap();
        share(folder.path(), "rw");
        let store = open(folder.path()).unwrap();
        assert_eq!((store.setup(), store.can_write()), (&Setup::default(), true));
        let rights = rights::read(&folder.path().join(NAME)).unwrap();
        assert!(rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others);
        assert_eq!(open(folder.path()).unwrap().id(), store.id());
      }
    }
  }
}
