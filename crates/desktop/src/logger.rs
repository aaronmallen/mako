use std::{
  fs::File,
  io::{Error, ErrorKind, Result, Write},
  path::{Path, PathBuf},
  sync::{Mutex, PoisonError},
};

use log::{LevelFilter, Log, Metadata, Record};
use mako_files::rights;

const LARGEST: u64 = 5 * 1024 * 1024;

/// Writes Mako's own messages to one file, and keeps the file before it once it grows large.
pub struct Logger(Mutex<Output>);

impl Logger {
  pub fn start(path: &Path, level: LevelFilter) -> Result<()> {
    let output = Output::open(path, LARGEST)?;
    log::set_boxed_logger(Box::new(Self(Mutex::new(output)))).map_err(Error::other)?;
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
      let line = format!("{at} {} {}: {}\n", record.level(), record.target(), record.args());
      self.0.lock().unwrap_or_else(PoisonError::into_inner).write(&line);
    }
  }
}

struct Output {
  file: File,
  largest: u64,
  path: PathBuf,
  /// How much the file holds, as far as this Mako knows.
  size: u64,
}

impl Output {
  fn open(path: &Path, largest: u64) -> Result<Self> {
    let file = open(path)?;
    Ok(Self {
      size: file.metadata()?.len(),
      file,
      largest,
      path: path.to_owned(),
    })
  }

  /// Puts the file aside and starts a new one. This may log nothing, since the lock of the log is held.
  fn turn(&mut self) -> Result<()> {
    match std::fs::rename(&self.path, self.path.with_extension("log.old")) {
      Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
      _ => {}
    }
    self.file = open(&self.path)?;
    Ok(())
  }

  /// Writes a line, in a new file when this one has no room for it.
  fn write(&mut self, line: &str) {
    let length = line.len() as u64;
    if self.size > 0 && self.size + length > self.largest {
      // When it cannot start a new file, the old one goes on, and Mako tries again after as much text.
      let _ = self.turn();
      self.size = 0;
    }
    if self.file.write_all(line.as_bytes()).is_ok() {
      self.size += length;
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

/// Opens the log at its end. Only this user can read it and the one before.
fn open(path: &Path) -> Result<File> {
  if let Some(folder) = path.parent() {
    rights::create_folder(folder)?;
    // What matters is that the files in it are closed, which the rest makes sure of.
    let _ = close(folder);
  }
  // Mako can still write a new log when it cannot close the old one.
  let _ = close(&path.with_extension("log.old"));
  match rights::create_file(path) {
    Err(error) if error.kind() == ErrorKind::AlreadyExists => close(path)?,
    created => drop(created?),
  }
  File::options().append(true).open(path)
}

#[cfg(test)]
mod tests {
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

  mod open {
    use pretty_assertions::assert_eq;

    use super::*;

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

  mod output {
    use super::*;

    mod write {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_counts_what_the_file_holds_from_before() {
        let (_folder, path) = place();
        Output::open(&path, 10).unwrap().write("12345678\n");
        rights::share(&path, "r");
        Output::open(&path, 10).unwrap().write("new\n");
        let old = path.with_extension("log.old");
        assert!(!is_open_to_others(&path) && !is_open_to_others(&old));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "12345678\n");
      }

      #[test]
      fn it_goes_on_in_the_same_file_when_it_cannot_start_another() {
        let (_folder, path) = place();
        let mut output = Output::open(&path, 10).unwrap();
        // A folder with something in it cannot be replaced by a file.
        let old = path.with_extension("log.old");
        std::fs::create_dir_all(old.join("in the way")).unwrap();
        for line in ["line 1\n", "line 2\n", "line 3\n"] {
          output.write(line);
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "line 1\nline 2\nline 3\n");
        std::fs::remove_dir_all(&old).unwrap();
        output.write("line 4\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "line 4\n");
      }

      #[test]
      fn it_keeps_one_file_before_the_newest() {
        let (_folder, path) = place();
        let mut output = Output::open(&path, 20).unwrap();
        for number in 1..=7 {
          output.write(&format!("line {number}\n"));
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "line 7\n");
        let old = path.with_extension("log.old");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "line 5\nline 6\n");
        assert_eq!(path.parent().unwrap().read_dir().unwrap().count(), 2);
        assert!(!is_open_to_others(&path) && !is_open_to_others(&old));
      }
    }
  }
}
