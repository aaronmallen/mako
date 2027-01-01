//! Reads files as they are, and writes them whole or not at all.

use std::{
  fs,
  io::{self, ErrorKind, Read, Write},
  path::{Path, PathBuf},
  time::{Duration, Instant},
};

use crate::{
  Problem,
  bounds::{Bounds, Dir},
  notes,
};

/// A lock that stays the same for this long is from a Mako that stopped in the middle. This looks at no clock but the
/// one of this computer, since a share can have another.
const FORGOTTEN: Duration = Duration::from_secs(10);
/// The largest file that Mako reads, apart from the notes. The log of a hundred thousand changes has a third of this.
pub const LARGEST: u64 = 64 * 1024 * 1024;
const LOCK: &str = ".mako.lock";
/// How long Mako waits for its turn in all. It is long enough to find out that a lock is forgotten.
const PATIENCE: Duration = Duration::from_secs(30);
const STEP: Duration = Duration::from_millis(50);
const TEMPORARY: (&str, &str) = (".mako-", ".tmp");
/// More than any token has, so that a lock with more in it is of nobody here.
const TOKEN: u64 = 64;
/// How often Mako starts again from a file that another program saves at the same time.
pub const TRIES: usize = 10;

/// Keeps other Makos from writing to the folder of one host.
#[derive(Debug)]
pub struct Lock {
  bounds: Bounds,
  /// The folder itself, which stays the same one when somebody puts a link in its place. It is empty for a moment while
  /// the folder moves.
  dir: Option<Dir>,
  /// Where the folder was.
  folder: PathBuf,
  token: String,
}

impl Lock {
  /// Waits for its turn. Then no other Mako writes here, so what one left behind goes. It refuses a folder outside the
  /// bounds.
  pub fn take(bounds: Bounds, folder: &Path) -> Result<Self, Problem> {
    Self::take_within(bounds, folder, FORGOTTEN, PATIENCE)
  }

  fn take_within(bounds: Bounds, folder: &Path, forgotten: Duration, patience: Duration) -> Result<Self, Problem> {
    let token = mako_model::random_digits()?;
    let start = Instant::now();
    let mut seen: Option<(Vec<u8>, Instant)> = None;
    let mut refusals = 0;
    loop {
      if start.elapsed() >= patience {
        return Err(Problem::Busy(LOCK.into()));
      }
      // Not held during a wait, since Windows would not let another Mako move the folder.
      let dir = bounds.open(folder)?;
      match dir.create(LOCK, false) {
        Ok(mut file) => {
          let left = leftovers(&dir);
          let lock = Self {
            bounds,
            dir: Some(dir),
            folder: folder.into(),
            token,
          };
          file.write_all(lock.token.as_bytes())?;
          drop(file);
          for name in left {
            let _ = lock.dir()?.remove(&name);
          }
          return Ok(lock);
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        // Windows refuses the name for a moment after another Mako removed its lock, and for good in a folder that no
        // one may write.
        Err(error) if is_passing(&error) && refusals < 20 => {
          refusals += 1;
          drop(dir);
          std::thread::sleep(STEP);
          continue;
        }
        Err(error) => return Err(error.into()),
      }
      #[cfg(test)]
      tests::act_meanwhile();
      let owner = match read_in(&dir, LOCK, TOKEN) {
        Ok(owner) => owner,
        // What was seen before says nothing about the next lock.
        Err(error) if error.kind() == ErrorKind::NotFound => {
          seen = None;
          continue;
        }
        Err(error) if is_passing(&error) && refusals < 20 => {
          seen = None;
          refusals += 1;
          drop(dir);
          std::thread::sleep(STEP);
          continue;
        }
        Err(error) => return Err(error.into()),
      };
      match &seen {
        Some((known, since)) if *known == owner => {
          if since.elapsed() >= forgotten {
            match dir.remove(LOCK) {
              Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
              _ => seen = None,
            }
            continue;
          }
        }
        _ => seen = Some((owner, Instant::now())),
      }
      drop(dir);
      std::thread::sleep(STEP);
    }
  }

  /// Puts the text that `change` makes of a file in its place, unless it makes none. When another program saves the file
  /// meanwhile, it starts again from what that one wrote.
  pub fn edit<T>(
    &self,
    name: &str,
    mut change: impl FnMut(Option<&str>) -> Result<(Option<String>, T), Problem>,
  ) -> Result<T, Problem> {
    for _ in 0..TRIES {
      let old = read(&self.folder, name)?;
      let (new, result) = change(old.as_deref())?;
      let Some(new) = new else {
        return Ok(result);
      };
      if self.write(name, old.as_deref(), &new)? {
        return Ok(result);
      }
    }
    Err(Problem::Busy(name.into()))
  }

  /// Where the folder was when this took the lock.
  pub fn folder(&self) -> &Path {
    &self.folder
  }

  /// Follows the folder to its new name.
  pub fn move_to(&mut self, folder: &Path) -> Result<(), Problem> {
    let mut refusals = 0;
    // Windows moves no folder that is open. The folder can have another name since right before this took the lock, and
    // then only `dir` knows that.
    #[cfg(windows)]
    let real = self.dir.take().map(|dir| dir.path);
    while let Err(error) = fs::rename(&self.folder, folder) {
      // Windows moves no folder while another Mako looks at the lock in it, which takes a moment.
      if !is_passing(&error) || refusals == 20 {
        #[cfg(windows)]
        {
          self.dir = real.and_then(|real| self.bounds.open(&real).ok());
        }
        return Err(error.into());
      }
      refusals += 1;
      std::thread::sleep(STEP);
    }
    self.folder = folder.into();
    if self.dir.is_none() {
      self.dir = Some(self.bounds.open(folder)?);
    }
    Ok(())
  }

  /// Puts this text in a file of the folder, or leaves the file as it was. A link stays a link. It writes nothing and
  /// says so when the file no longer holds `old`, and fails when another Mako took the lock from this one meanwhile.
  pub fn write(&self, name: &str, old: Option<&str>, text: &str) -> Result<bool, Problem> {
    self.write_like(name, name, old, text)
  }

  /// Does as `write`, and gives a new file the rights of the one named `source`, if that is there.
  pub fn write_like(&self, source: &str, name: &str, old: Option<&str>, text: &str) -> Result<bool, Problem> {
    if text.len() as u64 > largest(name) {
      return Err(Problem::TooLarge(name.into()));
    }
    let own = self.dir()?;
    let (elsewhere, name) = self.bounds.target(own, &self.folder, name)?;
    let dir = elsewhere.as_ref().unwrap_or(own);
    let rights = match dir.read(&name) {
      Err(error) if error.kind() == ErrorKind::NotFound => None,
      file => Some(file?.metadata()?.permissions()),
    };
    if rights.as_ref().is_some_and(fs::Permissions::readonly) {
      return Err(Problem::ReadOnly);
    }
    let rights = rights.or_else(|| Some(fs::metadata(self.folder.join(source)).ok()?.permissions()));
    let new = format!("{}{}{}", TEMPORARY.0, mako_model::random_digits()?, TEMPORARY.1);
    let result = self.replace(dir, &new, &name, rights, old, text);
    if result != Ok(true) {
      let _ = dir.remove(&new);
    }
    result
  }

  fn dir(&self) -> Result<&Dir, Problem> {
    self.dir.as_ref().ok_or(Problem::Gone)
  }

  /// Whether the lock is still its own. Another Mako can take it from one that slept for a while.
  fn is_held(&self) -> bool {
    let owner = self.dir().and_then(|dir| Ok(read_in(dir, LOCK, TOKEN)?));
    owner.is_ok_and(|owner| owner == self.token.as_bytes())
  }

  /// Writes the new file `from`, and puts it in the place of `to` when that still holds `old`.
  fn replace(
    &self,
    dir: &Dir,
    from: &str,
    to: &str,
    rights: Option<fs::Permissions>,
    old: Option<&str>,
    text: &str,
  ) -> Result<bool, Problem> {
    // Nobody else may open it before it has its rights, since who opened it then can read on.
    let mut file = dir.create(from, rights.is_some())?;
    #[cfg(test)]
    tests::note_new(&file);
    if let Some(rights) = rights {
      file.set_permissions(rights)?;
    }
    file.write_all(text.as_bytes())?;
    mako_files::sync(&file)?;
    drop(file);
    if !self.is_held() {
      return Err(Problem::Other("another Mako wrote to these docs meanwhile".into()));
    }
    #[cfg(test)]
    tests::act_meanwhile();
    // One byte more than there was tells that the file grew.
    let now = match read_in(dir, to, old.map_or(0, str::len) as u64 + 1) {
      Err(error) if error.kind() == ErrorKind::NotFound => None,
      now => Some(now?),
    };
    if now.as_deref() != old.map(str::as_bytes) {
      return Ok(false);
    }
    // A program that saves the file in the moment before this still loses its text. No system can compare and replace a
    // file in one step.
    dir.rename(from, to)?;
    Ok(true)
  }
}

impl Drop for Lock {
  fn drop(&mut self) {
    if self.is_held()
      && let Ok(dir) = self.dir()
    {
      let _ = dir.remove(LOCK);
    }
  }
}

/// Reads a file, or nothing when it is not there. It refuses one that is too large, also when that grows meanwhile.
pub fn read(folder: &Path, name: &str) -> Result<Option<String>, Problem> {
  #[cfg(any(test, feature = "stand-in"))]
  crate::tally::add(|tally| tally.files.push(name.into()));
  let file = match fs::File::open(folder.join(name)) {
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
    file => file?,
  };
  let mut bytes = Vec::new();
  file.take(largest(name) + 1).read_to_end(&mut bytes)?;
  if bytes.len() as u64 > largest(name) {
    return Err(Problem::TooLarge(name.into()));
  }
  String::from_utf8(bytes)
    .map(Some)
    .map_err(|_| Problem::Broken(name.into()))
}

/// Removes what a Mako that stopped in the middle left in the folder of a host.
pub fn sweep(bounds: Bounds, folder: &Path) -> Result<(), Problem> {
  if folder.join(LOCK).exists() || !leftovers(&bounds.open(folder)?).is_empty() {
    Lock::take(bounds, folder)?;
  }
  Ok(())
}

/// Whether Windows gives this error while another program has a file or a folder open for a moment. The number is that of
/// a sharing violation, which has no kind of its own.
fn is_passing(error: &io::Error) -> bool {
  cfg!(windows) && (error.kind() == ErrorKind::PermissionDenied || error.raw_os_error() == Some(32))
}

fn largest(name: &str) -> u64 {
  if name == notes::NAME { notes::LARGEST } else { LARGEST }
}

/// The half-written files here. One that a link led to another folder stays there, since the lock is not for that.
fn leftovers(dir: &Dir) -> Vec<String> {
  let is_ours = |name: &String| name.starts_with(TEMPORARY.0) && name.ends_with(TEMPORARY.1);
  let names = dir.names().unwrap_or_default();
  names.into_iter().filter(is_ours).collect()
}

/// Reads this many bytes of a file at most.
fn read_in(dir: &Dir, name: &str, most: u64) -> io::Result<Vec<u8>> {
  let mut bytes = Vec::new();
  dir.read(name)?.take(most).read_to_end(&mut bytes)?;
  Ok(bytes)
}

#[cfg(test)]
pub mod tests {
  use std::cell::RefCell;

  use super::*;

  thread_local! {
    static CREATED: RefCell<Vec<fs::Metadata>> = const { RefCell::new(Vec::new()) };
    static MEANWHILE: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
  }

  /// Does what the test asked for, right before Mako looks whether the file is as it was or who has the lock.
  pub fn act_meanwhile() {
    MEANWHILE.with_borrow_mut(|act| act.iter_mut().for_each(|act| act()));
  }

  /// How each new file started in this test since the last call.
  #[cfg(unix)]
  pub fn created() -> Vec<fs::Metadata> {
    CREATED.take()
  }

  /// Lets another program act each time that Mako is about to replace a file, in this test alone.
  pub fn meanwhile(act: impl FnMut() + 'static) {
    MEANWHILE.set(Some(Box::new(act)));
  }

  /// Keeps how a new file starts, for `created`.
  pub fn note_new(file: &fs::File) {
    CREATED.with_borrow_mut(|created| created.push(file.metadata().unwrap()));
  }

  /// Lets another program save this text once, right before Mako replaces the file.
  pub fn save_meanwhile(path: &Path, text: &str) {
    let (path, mut text) = (path.to_owned(), Some(text.to_owned()));
    meanwhile(move || {
      if let Some(text) = text.take() {
        fs::write(&path, text).unwrap();
      }
    });
  }

  /// Takes the lock of a folder with nothing around it.
  pub fn take(folder: &Path) -> Result<Lock, Problem> {
    Lock::take(within(folder), folder)
  }

  /// Lets Mako write in this folder alone.
  pub fn within(folder: &Path) -> Bounds {
    Bounds {
      approved: Vec::new(),
      root: folder.into(),
    }
  }

  /// Takes the lock of a folder soon from a Mako that holds it.
  fn take_over(folder: &Path) -> Result<Lock, Problem> {
    Lock::take_within(within(folder), folder, Duration::from_millis(100), PATIENCE)
  }

  mod lock {
    use super::*;

    mod edit {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_up_on_a_file_that_changes_each_time() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("log.md");
        let (file, mut count) = (path.clone(), 0);
        meanwhile(move || {
          count += 1;
          fs::write(&file, count.to_string()).unwrap();
        });
        let lock = take(folder.path()).unwrap();
        let result = lock.edit("log.md", |_| Ok((Some("mine".into()), ())));
        assert_eq!(result, Err(Problem::Busy("log.md".into())));
        assert_eq!(fs::read_to_string(&path).unwrap(), TRIES.to_string());
        drop(lock);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
      }

      #[test]
      fn it_starts_again_from_what_another_program_saved() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("log.md");
        save_meanwhile(&path, "theirs, ");
        let lock = take(folder.path()).unwrap();
        let add = |old: Option<&str>| Ok((Some(old.unwrap_or_default().to_owned() + "mine"), ()));
        lock.edit("log.md", add).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "theirs, mine");
      }
    }

    mod move_to {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_leaves_no_lock_in_a_folder_that_moved_before() {
        let shared = tempfile::tempdir().unwrap();
        let moved = shared.path().join("moved");
        fs::create_dir(&moved).unwrap();
        let mut lock = Lock::take(within(shared.path()), &moved).unwrap();
        // Another Mako moved it between the moment this one looked for it and the moment it took the lock.
        lock.folder = shared.path().join("old");
        assert!(lock.move_to(&shared.path().join("new")).is_err());
        assert!(moved.join(LOCK).exists());
        drop(lock);
        assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
      }
    }

    mod take {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_up_on_a_lock_that_changes_hands_each_time() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(LOCK);
        let (file, mut count) = (path.clone(), 0);
        let mut change = move || {
          count += 1;
          fs::write(&file, count.to_string()).unwrap();
        };
        change();
        meanwhile(change);
        // One that it saw twice would count as forgotten at once.
        let wait = Duration::from_millis(300);
        let taken = Lock::take_within(within(folder.path()), folder.path(), Duration::ZERO, wait);
        assert_eq!(taken.err(), Some(Problem::Busy(LOCK.into())));
        assert!(path.exists());
      }

      #[cfg(unix)]
      #[test]
      fn it_leaves_a_lock_that_it_cannot_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(LOCK);
        // No program can read this, whatever its rights.
        std::os::unix::fs::symlink("nowhere", &path).unwrap();
        let taken = Lock::take_within(within(folder.path()), folder.path(), Duration::ZERO, PATIENCE);
        assert!(matches!(taken, Err(Problem::Other(_))), "{taken:?}");
        assert!(path.is_symlink());
      }

      #[test]
      fn it_leaves_the_newer_text_to_a_mako_that_took_over() {
        let folder = tempfile::tempdir().unwrap();
        let first = take(folder.path()).unwrap();
        let second = take_over(folder.path()).unwrap();
        assert!(second.write("notes.md", None, "second").unwrap());
        let write = || first.write("notes.md", Some("second"), "first");
        assert!(matches!(write(), Err(Problem::Other(_))));
        drop(second);
        assert!(matches!(write(), Err(Problem::Other(_))));
        assert_eq!(read(folder.path(), "notes.md").unwrap().as_deref(), Some("second"));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
      }

      #[test]
      fn it_takes_a_large_lock_for_one_of_another_mako() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(LOCK);
        fs::File::create(&path).unwrap().set_len(1 << 20).unwrap();
        let wait = Duration::from_millis(100);
        let taken = Lock::take_within(within(folder.path()), folder.path(), PATIENCE, wait);
        assert_eq!(taken.err(), Some(Problem::Busy(LOCK.into())));
        assert!(path.exists());
        drop(take_over(folder.path()).unwrap());
        assert!(!path.exists());
      }

      #[test]
      fn it_takes_over_from_a_mako_that_stopped() {
        let folder = tempfile::tempdir().unwrap();
        let left = folder.path().join(".mako-abc.tmp");
        fs::write(&left, "half").unwrap();
        fs::write(folder.path().join(LOCK), "gone").unwrap();
        fs::write(folder.path().join(".mako-mine"), "").unwrap();
        let lock = take_over(folder.path()).unwrap();
        assert!(!left.exists());
        drop(lock);
        let kept: Vec<_> = fs::read_dir(folder.path()).unwrap().flatten().collect();
        assert_eq!(kept[0].file_name(), ".mako-mine");
        assert_eq!(kept.len(), 1);
      }

      #[test]
      fn it_takes_turns_and_leaves_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("count"), "0").unwrap();
        // On a busy computer one of them can stall for longer than a lock lives.
        let long = Duration::from_secs(600);
        std::thread::scope(|scope| {
          for _ in 0..4 {
            scope.spawn(|| {
              for _ in 0..10 {
                let lock = Lock::take_within(within(folder.path()), folder.path(), long, long).unwrap();
                let old = read(folder.path(), "count").unwrap().unwrap();
                let count: u32 = old.parse().unwrap();
                assert!(lock.write("count", Some(&old), &(count + 1).to_string()).unwrap());
              }
            });
          }
        });
        assert_eq!(read(folder.path(), "count").unwrap().as_deref(), Some("40"));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
      }
    }

    #[cfg(unix)]
    mod write {
      use std::os::unix::fs::{PermissionsExt, symlink};

      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_mode_and_follows_a_link() {
        let folder = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let target = elsewhere.path().join("mine.md");
        fs::write(&target, "old").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&target, folder.path().join("facts.md")).unwrap();
        // Another host can have a link to this folder too, and write there now.
        let other = elsewhere.path().join(".mako-x.tmp");
        fs::write(&other, "half").unwrap();
        let bounds = Bounds {
          approved: vec![target.clone()],
          ..within(folder.path())
        };
        let lock = Lock::take(bounds, folder.path()).unwrap();
        assert!(lock.write("facts.md", Some("old"), "new").unwrap());
        assert!(lock.write("log.md", None, "new").unwrap());
        drop(lock);
        assert!(
          fs::symlink_metadata(folder.path().join("facts.md"))
            .unwrap()
            .is_symlink()
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&target), 0o640);
        assert!(other.exists());
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 2);
        fs::write(folder.path().join("plain"), "").unwrap();
        assert_eq!(mode(&folder.path().join("log.md")), mode(&folder.path().join("plain")));
      }

      #[test]
      fn it_leaves_a_file_that_may_not_be_written() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("facts.md");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        let lock = take(folder.path()).unwrap();
        assert_eq!(lock.write("facts.md", Some("old"), "new"), Err(Problem::ReadOnly));
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        symlink("nowhere", folder.path().join("log.md")).unwrap();
        assert!(lock.write("log.md", None, "new").is_err());
      }

      #[test]
      fn it_starts_a_file_with_no_more_rights_than_the_one_it_is_like() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("notes.md");
        let lock = take(folder.path()).unwrap();
        assert!(lock.write("notes.md", None, "old").unwrap());
        let mode = |data: &fs::Metadata| data.permissions().mode() & 0o777;
        let modes = || created().iter().map(mode).collect::<Vec<_>>();
        fs::write(folder.path().join("plain"), "").unwrap();
        let plain = mode(&fs::metadata(folder.path().join("plain")).unwrap());
        assert_eq!(modes(), [plain]);
        for rights in [0o600, 0o640, 0o664] {
          fs::set_permissions(&path, fs::Permissions::from_mode(rights)).unwrap();
          assert!(lock.write("notes.md", Some("old"), "old").unwrap());
          let copy = format!("copy {rights}.md");
          assert!(lock.write_like("notes.md", &copy, None, "mine").unwrap());
          assert_eq!(modes(), [0o600, 0o600]);
          for name in ["notes.md", &copy] {
            assert_eq!(mode(&fs::metadata(folder.path().join(name)).unwrap()), rights);
          }
        }
      }

      #[test]
      fn it_writes_through_a_link_only_where_the_user_allows_it() {
        let shared = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let outside = elsewhere.path().join("mine.md");
        let inside = shared.path().join("own.md");
        for path in [&outside, &inside] {
          fs::write(path, "old").unwrap();
        }
        let host = shared.path().join("pi");
        fs::create_dir(&host).unwrap();
        symlink(&outside, host.join("facts.md")).unwrap();
        symlink("../own.md", host.join("log.md")).unwrap();
        symlink(elsewhere.path(), shared.path().join("nas")).unwrap();
        let allow = |approved: &[&Path]| Bounds {
          approved: approved.iter().map(|path| path.to_path_buf()).collect(),
          ..within(shared.path())
        };
        // A path through the docs folder is no word of the user, since others can turn the link.
        for bounds in [allow(&[]), allow(&[&shared.path().join("nas")])] {
          assert!(Lock::take(bounds.clone(), &shared.path().join("nas")).is_err());
          let lock = Lock::take(bounds, &host).unwrap();
          let refused = lock.write("facts.md", Some("old"), "new").unwrap_err();
          assert!(refused.to_string().contains("docs_links"), "{refused}");
          drop(lock);
        }
        assert_eq!(fs::read_to_string(&outside).unwrap(), "old");
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 1);
        for approved in [outside.as_path(), elsewhere.path()] {
          fs::write(&outside, "old").unwrap();
          let lock = Lock::take(allow(&[approved]), &host).unwrap();
          assert!(lock.write("facts.md", Some("old"), "new").unwrap());
          assert_eq!(fs::read_to_string(&outside).unwrap(), "new");
        }
        let nas = Lock::take(allow(&[elsewhere.path()]), &shared.path().join("nas")).unwrap();
        assert!(nas.write("log.md", None, "new").unwrap());
        assert!(elsewhere.path().join("log.md").exists());
        let lock = Lock::take(allow(&[]), &host).unwrap();
        assert!(lock.write("log.md", Some("old"), "new").unwrap());
        assert_eq!(fs::read_to_string(&inside).unwrap(), "new");
        assert!(host.join("log.md").is_symlink() && host.join("facts.md").is_symlink());
      }

      #[test]
      fn it_writes_to_the_folder_that_it_locked_after_a_link_took_its_place() {
        let shared = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let (own, moved) = (shared.path().join("pi"), shared.path().join("moved"));
        fs::create_dir(&own).unwrap();
        fs::write(own.join("notes.md"), "old").unwrap();
        fs::write(elsewhere.path().join("notes.md"), "old").unwrap();
        let (from, to, target) = (own.clone(), moved.clone(), elsewhere.path().to_owned());
        meanwhile(move || {
          if fs::rename(&from, &to).is_ok() {
            symlink(&target, &from).unwrap();
          }
        });
        let lock = Lock::take(within(shared.path()), &own).unwrap();
        assert!(lock.write("notes.md", Some("old"), "new").unwrap());
        drop(lock);
        assert_eq!(fs::read_to_string(moved.join("notes.md")).unwrap(), "new");
        assert_eq!(fs::read_dir(&moved).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(elsewhere.path().join("notes.md")).unwrap(), "old");
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 1);
      }
    }
  }

  mod read {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_opens_a_file_at_the_limit_and_none_above_it() {
      let folder = tempfile::tempdir().unwrap();
      for (name, limit) in [("log.md", LARGEST), ("notes.md", 1 << 20)] {
        let path = folder.path().join(name);
        let file = fs::File::create(&path).unwrap();
        file.set_len(limit).unwrap();
        let text = super::super::read(folder.path(), name).unwrap().unwrap();
        assert_eq!(text.len() as u64, limit);
        file.set_len(limit + 1).unwrap();
        let too_large = Problem::TooLarge(name.into());
        assert_eq!(super::super::read(folder.path(), name).err(), Some(too_large.clone()));
        let lock = take(folder.path()).unwrap();
        assert_eq!(lock.write(name, None, &(text + "x")), Err(too_large));
        // It grew after Mako read it.
        file.set_len(2 * limit).unwrap();
        assert_eq!(lock.write(name, Some("\0"), "mine"), Ok(false));
        assert_eq!(fs::metadata(&path).unwrap().len(), 2 * limit);
      }
    }
  }
}
