use std::{
  fs::File,
  io::{Error, ErrorKind, Result, Write},
  path::Path,
  sync::{Mutex, PoisonError},
};

use log::{LevelFilter, Log, Metadata, Record};
use mako_files::rights;

const LARGEST: u64 = 5 * 1024 * 1024;

/// Writes Mako's own messages to one file, and keeps the file before it once it grows large.
pub struct Logger(Mutex<File>);

impl Logger {
  pub fn start(path: &Path, level: LevelFilter) -> Result<()> {
    let file = open(path)?;
    log::set_boxed_logger(Box::new(Self(Mutex::new(file)))).map_err(Error::other)?;
    log::set_max_level(level);
    Ok(())
  }
}

impl Log for Logger {
  fn enabled(&self, metadata: &Metadata) -> bool {
    metadata.target().starts_with("mako") && metadata.level() <= log::max_level()
  }

  fn flush(&self) {}

  fn log(&self, record: &Record) {
    if self.enabled(record.metadata()) {
      let at = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S");
      let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      let _ = writeln!(file, "{at} {} {}: {}", record.level(), record.target(), record.args());
    }
  }
}

/// Closes a file or a folder of this user to all others.
fn close(path: &Path) -> Result<()> {
  if !rights::read(path)?.is_own {
    let text = format!("{} belongs to another user", path.display());
    return Err(Error::new(ErrorKind::PermissionDenied, text));
  }
  rights::make_private(path)
}

/// Opens the log at its end. A new one starts when it is large. Only this user can read it and the one before.
fn open(path: &Path) -> Result<File> {
  if let Some(folder) = path.parent() {
    rights::create_folder(folder)?;
    // What matters is that the files in it are closed, which the rest makes sure of.
    let _ = close(folder);
  }
  let old = path.with_extension("log.old");
  if path.metadata().is_ok_and(|file| file.len() > LARGEST) {
    std::fs::rename(path, &old)?;
  }
  // Mako can still write a new log when it cannot close the old one.
  let _ = close(&old);
  match rights::create_file(path) {
    Err(error) if error.kind() == ErrorKind::AlreadyExists => close(path)?,
    created => drop(created?),
  }
  File::options().append(true).open(path)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod open {
    use std::path::PathBuf;

    use pretty_assertions::assert_eq;

    use super::*;

    fn is_open_to_others(path: &Path) -> bool {
      let rights = rights::read(path).unwrap();
      rights.is_read_by_others || rights.is_written_by_others
    }

    /// The place of a log in a folder that is not there yet.
    fn place() -> (tempfile::TempDir, PathBuf) {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("state/mako/mako.log");
      (folder, path)
    }

    #[test]
    fn it_closes_logs_from_before_and_keeps_their_lines() {
      let (_folder, path) = place();
      let old = path.with_extension("log.old");
      std::fs::create_dir_all(path.parent().unwrap()).unwrap();
      for (path, text) in [(&path, "first\n"), (&old, "oldest\n")] {
        std::fs::write(path, text).unwrap();
        rights::share(path, "rw");
        assert!(is_open_to_others(path));
      }
      rights::share(path.parent().unwrap(), "r");
      writeln!(open(&path).unwrap(), "second").unwrap();
      for path in [path.parent().unwrap(), &path, &old] {
        assert!(!is_open_to_others(path), "{}", path.display());
      }
      assert_eq!(std::fs::read_to_string(&path).unwrap(), "first\nsecond\n");
      assert_eq!(std::fs::read_to_string(&old).unwrap(), "oldest\n");
    }

    #[test]
    fn it_closes_a_large_log_that_it_puts_aside() {
      let (_folder, path) = place();
      std::fs::create_dir_all(path.parent().unwrap()).unwrap();
      std::fs::write(&path, "x".repeat(LARGEST as usize + 1)).unwrap();
      rights::share(&path, "r");
      writeln!(open(&path).unwrap(), "new").unwrap();
      let old = path.with_extension("log.old");
      assert!(!is_open_to_others(&path) && !is_open_to_others(&old));
      assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");
      assert_eq!(old.metadata().unwrap().len(), LARGEST + 1);
    }

    #[test]
    fn it_makes_a_folder_and_a_file_for_this_user_alone() {
      let (_folder, path) = place();
      open(&path).unwrap();
      assert!(!is_open_to_others(&path) && !is_open_to_others(path.parent().unwrap()));
      #[cfg(unix)]
      {
        use std::os::unix::fs::PermissionsExt;

        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&path), mode(path.parent().unwrap())), (0o600, 0o700));
      }
    }
  }
}
