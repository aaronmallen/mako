//! Reads files as they are, and writes them whole or not at all.

use std::{
  fs,
  io::{self, ErrorKind, Write},
  path::{Path, PathBuf},
  time::{Duration, Instant},
};

use crate::Problem;

/// A lock that stays the same for this long is from a Mako that stopped in the middle. This looks at no clock but the
/// one of this computer, since a share can have another.
const FORGOTTEN: Duration = Duration::from_secs(10);
const LOCK: &str = ".mako.lock";
const STEP: Duration = Duration::from_millis(50);
const TEMPORARY: (&str, &str) = (".mako-", ".tmp");
/// How often Mako starts again from a file that another program saves at the same time.
pub const TRIES: usize = 10;

/// Keeps other Makos from writing to the folder of one host.
#[derive(Debug)]
pub struct Lock {
  folder: PathBuf,
  token: String,
}

impl Lock {
  /// Waits for its turn. Then no other Mako writes here, so what one left behind goes.
  pub fn take(folder: &Path) -> Result<Self, Problem> {
    Self::take_after(folder, FORGOTTEN)
  }

  fn take_after(folder: &Path, forgotten: Duration) -> Result<Self, Problem> {
    let token = mako_model::random_digits()?;
    let path = folder.join(LOCK);
    let mut seen: Option<(Vec<u8>, Instant)> = None;
    let mut refusals = 0;
    loop {
      match fs::OpenOptions::new().create_new(true).write(true).open(&path) {
        Ok(mut file) => {
          let lock = Self {
            folder: folder.into(),
            token,
          };
          file.write_all(lock.token.as_bytes())?;
          drop(file);
          for path in leftovers(folder) {
            let _ = fs::remove_file(path);
          }
          return Ok(lock);
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        // Windows refuses the name for a moment after another Mako removed its lock, and for good in a folder that no
        // one may write.
        Err(error) if cfg!(windows) && error.kind() == ErrorKind::PermissionDenied && refusals < 20 => {
          refusals += 1;
          std::thread::sleep(STEP);
          continue;
        }
        Err(error) => return Err(error.into()),
      }
      let owner = fs::read(&path).unwrap_or_default();
      match &seen {
        Some((known, since)) if *known == owner => {
          if since.elapsed() >= forgotten {
            match fs::remove_file(&path) {
              Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
              _ => seen = None,
            }
            continue;
          }
        }
        _ => seen = Some((owner, Instant::now())),
      }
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

  /// Follows the folder to its new name.
  pub fn move_to(&mut self, folder: &Path) -> io::Result<()> {
    let mut refusals = 0;
    while let Err(error) = fs::rename(&self.folder, folder) {
      // Windows moves no folder while another Mako looks at the lock in it, which takes a moment.
      if !cfg!(windows) || error.kind() != ErrorKind::PermissionDenied || refusals == 20 {
        return Err(error);
      }
      refusals += 1;
      std::thread::sleep(STEP);
    }
    self.folder = folder.into();
    Ok(())
  }

  /// Puts this text in a file of the folder, or leaves the file as it was. A link stays a link. It writes nothing and
  /// says so when the file no longer holds `old`, and fails when another Mako took the lock from this one meanwhile.
  pub fn write(&self, name: &str, old: Option<&str>, text: &str) -> Result<bool, Problem> {
    self.write_like(name, name, old, text)
  }

  /// Does as `write`, and gives a new file the rights of the one named `source`, if that is there.
  pub fn write_like(&self, source: &str, name: &str, old: Option<&str>, text: &str) -> Result<bool, Problem> {
    let path = self.folder.join(name);
    let (target, rights) = match fs::canonicalize(&path) {
      Ok(target) => {
        let permissions = fs::metadata(&target)?.permissions();
        (target, Some(permissions))
      }
      Err(error) if error.kind() == ErrorKind::NotFound && fs::symlink_metadata(&path).is_err() => (path, None),
      Err(error) if error.kind() == ErrorKind::NotFound => {
        return Err(Problem::Other(format!("{name} is a link to nothing")));
      }
      Err(error) => return Err(error.into()),
    };
    if rights.as_ref().is_some_and(fs::Permissions::readonly) {
      return Err(Problem::ReadOnly);
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(TEMPORARY.0).suffix(TEMPORARY.1);
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;

      // As any program makes a file, and not for this user alone.
      builder.permissions(fs::Permissions::from_mode(0o666));
    }
    let mut file = builder.tempfile_in(target.parent().unwrap_or(&self.folder))?;
    let rights = rights.or_else(|| Some(fs::metadata(self.folder.join(source)).ok()?.permissions()));
    if let Some(rights) = rights {
      file.as_file().set_permissions(rights)?;
    }
    file.write_all(text.as_bytes())?;
    mako_files::sync(file.as_file())?;
    if !self.is_held() {
      return Err(Problem::Other("another Mako wrote to these docs meanwhile".into()));
    }
    #[cfg(test)]
    tests::act_meanwhile();
    let now = match fs::read(&target) {
      Err(error) if error.kind() == ErrorKind::NotFound => None,
      now => Some(now?),
    };
    if now.as_deref() != old.map(str::as_bytes) {
      return Ok(false);
    }
    // A program that saves the file in the moment before this still loses its text. No system can compare and replace a
    // file in one step.
    // The library replaces no file on Windows that another program has open to read. The standard one does.
    fs::rename(file.into_temp_path(), target)?;
    Ok(true)
  }

  /// Whether the lock is still its own. Another Mako can take it from one that slept for a while.
  fn is_held(&self) -> bool {
    fs::read(self.folder.join(LOCK)).is_ok_and(|owner| owner == self.token.as_bytes())
  }
}

impl Drop for Lock {
  fn drop(&mut self) {
    if self.is_held() {
      let _ = fs::remove_file(self.folder.join(LOCK));
    }
  }
}

/// Reads a file, or nothing when it is not there.
pub fn read(folder: &Path, name: &str) -> Result<Option<String>, Problem> {
  #[cfg(any(test, feature = "stand-in"))]
  crate::tally::add(|tally| tally.files.push(name.into()));
  match fs::read(folder.join(name)) {
    Ok(bytes) => String::from_utf8(bytes)
      .map(Some)
      .map_err(|_| Problem::Broken(name.into())),
    Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
    Err(error) => Err(error.into()),
  }
}

/// Removes what a Mako that stopped in the middle left in the folder of a host.
pub fn sweep(folder: &Path) -> Result<(), Problem> {
  if folder.join(LOCK).exists() || !leftovers(folder).is_empty() {
    Lock::take(folder)?;
  }
  Ok(())
}

/// The half-written files here. One that a link led to another folder stays there, since the lock is not for that.
fn leftovers(folder: &Path) -> Vec<PathBuf> {
  let entries = fs::read_dir(folder).into_iter().flatten().flatten();
  let is_ours = |name: &str| name.starts_with(TEMPORARY.0) && name.ends_with(TEMPORARY.1);
  entries
    .filter(|entry| entry.file_name().to_str().is_some_and(is_ours))
    .map(|entry| entry.path())
    .collect()
}

#[cfg(test)]
pub mod tests {
  use std::cell::RefCell;

  use super::*;

  thread_local! {
    static MEANWHILE: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
  }

  /// Does what the test asked for, right before Mako looks whether the file is as it was.
  pub fn act_meanwhile() {
    MEANWHILE.with_borrow_mut(|act| act.iter_mut().for_each(|act| act()));
  }

  /// Lets another program act each time that Mako is about to replace a file, in this test alone.
  pub fn meanwhile(act: impl FnMut() + 'static) {
    MEANWHILE.set(Some(Box::new(act)));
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
        let lock = Lock::take(folder.path()).unwrap();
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
        let lock = Lock::take(folder.path()).unwrap();
        let add = |old: Option<&str>| Ok((Some(old.unwrap_or_default().to_owned() + "mine"), ()));
        lock.edit("log.md", add).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "theirs, mine");
      }
    }

    mod take {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_leaves_the_newer_text_to_a_mako_that_took_over() {
        let folder = tempfile::tempdir().unwrap();
        let first = Lock::take(folder.path()).unwrap();
        let second = Lock::take_after(folder.path(), Duration::from_millis(100)).unwrap();
        assert!(second.write("notes.md", None, "second").unwrap());
        let write = || first.write("notes.md", Some("second"), "first");
        assert!(matches!(write(), Err(Problem::Other(_))));
        drop(second);
        assert!(matches!(write(), Err(Problem::Other(_))));
        assert_eq!(read(folder.path(), "notes.md").unwrap().as_deref(), Some("second"));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
      }

      #[test]
      fn it_takes_over_from_a_mako_that_stopped() {
        let folder = tempfile::tempdir().unwrap();
        let left = folder.path().join(".mako-abc.tmp");
        fs::write(&left, "half").unwrap();
        fs::write(folder.path().join(LOCK), "gone").unwrap();
        fs::write(folder.path().join(".mako-mine"), "").unwrap();
        let lock = Lock::take_after(folder.path(), Duration::from_millis(100)).unwrap();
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
        std::thread::scope(|scope| {
          for _ in 0..4 {
            scope.spawn(|| {
              for _ in 0..10 {
                let lock = Lock::take(folder.path()).unwrap();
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
        let lock = Lock::take(folder.path()).unwrap();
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
        let lock = Lock::take(folder.path()).unwrap();
        assert_eq!(lock.write("facts.md", Some("old"), "new"), Err(Problem::ReadOnly));
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        symlink("nowhere", folder.path().join("log.md")).unwrap();
        assert!(lock.write("log.md", None, "new").is_err());
      }
    }
  }
}
