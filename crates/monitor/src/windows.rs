//! One shared lock for all windows that use the same history, whatever their settings file.

use std::{
  fs::{File, TryLockError},
  io::{self, ErrorKind},
  path::{Path, PathBuf},
  time::{Duration, Instant},
};

use mako_files::rights;

use crate::{Error, Monitor};

const LOCK: &str = "windows.lock";
const STEP: Duration = Duration::from_millis(50);

impl Monitor {
  /// Whether another window must close before an import can start.
  pub fn another_window(&self) -> Result<bool, Error> {
    self.windows.another()
  }
}

pub struct Windows {
  file: io::Result<File>,
  history: PathBuf,
}

impl Windows {
  /// Holds the history alone until the returned file closes. Use before opening a window.
  pub fn alone(history: &Path, patience: Duration) -> Result<File, Error> {
    let start = Instant::now();
    let gate = open(history, "import.lock")?;
    let file = open(history, LOCK)?;
    if !take(&gate, false, start, patience)? || !take(&file, false, start, patience)? {
      return Err(Error::AnotherWindow);
    }
    Ok(file)
  }

  pub(crate) fn shared(history: &Path, patience: Duration) -> Result<Self, Error> {
    let file =
      open(history, LOCK).and_then(|file| take(&file, true, Instant::now(), patience).map(|held| held.then_some(file)));
    let file = match file {
      Ok(None) => return Err(Error::Importing),
      Ok(Some(file)) => Ok(file),
      Err(error) => Err(error),
    };
    Ok(Self {
      file,
      history: history.to_owned(),
    })
  }

  fn another(&self) -> Result<bool, Error> {
    let file = self
      .file
      .as_ref()
      .map_err(|error| io::Error::new(error.kind(), error.to_string()))?;
    // Keep an import or another check from starting while we give up our shared lock.
    let gate = open(&self.history, "import.lock")?;
    if !take(&gate, false, Instant::now(), Duration::ZERO)? {
      return Ok(true);
    }
    file.unlock()?;
    let alone = take(file, false, Instant::now(), Duration::ZERO);
    if matches!(alone, Ok(true)) {
      file.unlock()?;
    }
    file.lock_shared()?;
    Ok(!alone?)
  }
}

fn open(history: &Path, name: &str) -> io::Result<File> {
  let path = history.with_file_name(name);
  if let Some(folder) = path.parent() {
    rights::create_folder(folder)?;
  }
  match rights::create_file(&path) {
    Err(error) if error.kind() == ErrorKind::AlreadyExists => File::options().read(true).write(true).open(path),
    file => file,
  }
}

fn take(file: &File, shared: bool, start: Instant, patience: Duration) -> io::Result<bool> {
  loop {
    let result = if shared {
      file.try_lock_shared()
    } else {
      file.try_lock()
    };
    match result {
      Ok(()) => return Ok(true),
      Err(TryLockError::WouldBlock) if start.elapsed() < patience => {
        std::thread::sleep(STEP.min(patience.saturating_sub(start.elapsed())))
      }
      Err(TryLockError::WouldBlock) => return Ok(false),
      Err(TryLockError::Error(error)) => return Err(error),
    }
  }
}

#[cfg(test)]
mod tests {
  use std::process::Command;

  use super::*;
  use crate::monitor::tests::monitor::StandIn;

  mod monitor {
    use super::*;

    mod another_window {
      use super::*;

      #[test]
      fn it_counts_windows_with_the_same_or_different_settings() {
        let folder = tempfile::tempdir().unwrap();
        let history = folder.path().join("history.db");
        let open = |name| {
          Monitor::open_with(
            Some(folder.path().join(name)),
            Some(history.clone()),
            std::sync::Arc::new(StandIn::default()),
          )
          .unwrap()
        };
        let first = open("one.toml");
        assert!(!first.another_window().unwrap());
        for name in ["one.toml", "two.toml"] {
          let other = open(name);
          assert!(first.another_window().unwrap());
          assert!(other.another_window().unwrap());
          assert!(matches!(
            Windows::alone(&history, Duration::ZERO),
            Err(Error::AnotherWindow)
          ));
          drop(other);
          assert!(!first.another_window().unwrap());
        }
        drop(first);
        assert!(Windows::alone(&history, Duration::ZERO).is_ok());
      }

      #[test]
      fn it_opens_but_refuses_an_import_when_the_lock_file_cannot_open() {
        let folder = tempfile::tempdir().unwrap();
        let history = folder.path().join("history.db");
        std::fs::create_dir(folder.path().join(LOCK)).unwrap();
        let monitor = Monitor::open_with(
          Some(folder.path().join("settings.toml")),
          Some(history.clone()),
          std::sync::Arc::new(StandIn::default()),
        )
        .unwrap();
        assert!(matches!(monitor.another_window(), Err(Error::Io(_))));
        assert!(matches!(Windows::alone(&history, Duration::ZERO), Err(Error::Io(_))));
      }
    }
  }

  mod windows {
    use super::*;

    mod alone {
      use super::*;

      #[test]
      fn it_gets_the_lock_back_after_a_program_ends_without_dropping_it() {
        const CHILD: &str = "MAKO_TEST_WINDOW_LOCK";
        if let Some(path) = std::env::var_os(CHILD) {
          let history = Path::new(&path);
          let _lock = Windows::shared(history, Duration::ZERO).unwrap();
          assert!(matches!(
            Windows::alone(history, Duration::ZERO),
            Err(Error::AnotherWindow)
          ));
          std::process::exit(0);
        }
        let folder = tempfile::tempdir().unwrap();
        let history = folder.path().join("history.db");
        let child = Command::new(std::env::current_exe().unwrap())
          .args(["--exact", std::thread::current().name().unwrap()])
          .env(CHILD, &history)
          .output()
          .unwrap();
        assert!(child.status.success() && folder.path().join(LOCK).exists(), "{child:?}");
        assert!(Windows::alone(&history, Duration::from_secs(1)).is_ok());
      }
    }

    mod shared {
      use super::*;

      #[test]
      fn it_waits_for_an_import_only_until_the_deadline() {
        let folder = tempfile::tempdir().unwrap();
        let history = folder.path().join("history.db");
        let held = Windows::alone(&history, Duration::ZERO).unwrap();
        let start = Instant::now();
        assert!(matches!(Windows::shared(&history, STEP), Err(Error::Importing)));
        assert!(start.elapsed() >= STEP);
        drop(held);
        assert!(Windows::shared(&history, Duration::ZERO).is_ok());
      }
    }
  }
}
