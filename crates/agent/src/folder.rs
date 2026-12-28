//! The state folder. Whoever can write there can approve themselves, and whoever can read the key there can stand in
//! for this agent. So the agent offers approval only while it holds the folder alone and keeps others out.

use std::{
  fs::{File, OpenOptions, TryLockError},
  io::{ErrorKind, Write},
  path::{Path, PathBuf},
  time::{Duration, Instant},
};

use crate::{identity, rights};

const LOCK: &str = "agent.lock";
/// How long an agent that ends may still hold the folder, such as the old version after an update.
const PATIENCE: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(50);

/// The right of one agent to this folder. The system takes it back when the process ends in any way.
#[derive(Debug)]
pub struct Hold {
  pub folder: PathBuf,
  _lock: File,
}

/// Why this agent offers no approval.
#[derive(Debug, thiserror::Error)]
pub enum Refusal {
  #[error("another agent holds {}", .0.display())]
  Busy(PathBuf),
  /// The list itself says who may give orders, so a part of it could be worse than nothing.
  #[error("the list of approvals is damaged, so nobody counts as approved")]
  Damaged,
  #[error("{} belongs to another user", .0.display())]
  Foreign(PathBuf),
  #[error(
    "others can read or write {}, so the key in it is no secret. To start with a new key, stop the agent, delete that \
     file and start the agent again", .0.display()
  )]
  Key(PathBuf),
  #[error("this file system cannot give the agent {} for itself", .0.display())]
  NoLock(PathBuf),
  #[error("others can write to {}", .0.display())]
  Open(PathBuf),
  #[error("cannot tell who may use {}: {}", .0.display(), .1)]
  Unknown(PathBuf, std::io::Error),
  #[error("the commands on this host cannot reach this agent: {0}")]
  Way(std::io::Error),
}

/// Makes sure that nobody else can use this folder, as a command sees it. It repairs nothing.
pub fn check_private(folder: &Path) -> Result<(), Refusal> {
  if check(folder)?.is_written_by_others {
    return Err(Refusal::Open(folder.into()));
  }
  check_key(folder)
}

/// Takes the folder for this agent alone. The identity has to be there already.
pub fn hold(folder: &Path) -> Result<Hold, Refusal> {
  hold_within(folder, PATIENCE)
}

/// Does the same, and waits only so long for another program that holds it.
pub fn hold_within(folder: &Path, patience: Duration) -> Result<Hold, Refusal> {
  let key = check_key(folder);
  if check(folder)?.is_written_by_others {
    rights::stop_others_writing(folder).map_err(|error| Refusal::Unknown(folder.into(), error))?;
    if check(folder)?.is_written_by_others {
      return Err(Refusal::Open(folder.into()));
    }
    eprintln!(
      "mako-agent: others could write to {}, and now they cannot",
      folder.display()
    );
  }
  key?;
  let path = folder.join(LOCK);
  let file = match rights::create_file(&path) {
    Err(error) if error.kind() == ErrorKind::AlreadyExists => OpenOptions::new().read(true).write(true).open(&path),
    file => file,
  };
  let file = file.map_err(|error| Refusal::Unknown(path.clone(), error))?;
  if check(&path)?.is_written_by_others {
    return Err(Refusal::Open(path));
  }
  match wait(patience, || file.try_lock()) {
    Ok(()) => Ok(Hold {
      folder: folder.into(),
      _lock: file,
    }),
    Err(TryLockError::WouldBlock) => Err(Refusal::Busy(folder.into())),
    Err(TryLockError::Error(_)) => Err(Refusal::NoLock(folder.into())),
  }
}

/// Whether an agent holds this folder now.
pub fn is_held(folder: &Path) -> Result<bool, Refusal> {
  let path = folder.join(LOCK);
  let file = match OpenOptions::new().read(true).write(true).open(&path) {
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
    file => file.map_err(|error| Refusal::Unknown(path, error))?,
  };
  // Closing the file gives the lock back at once, and an agent that starts waits longer than that.
  match file.try_lock() {
    Ok(()) => Ok(false),
    Err(TryLockError::WouldBlock) => Ok(true),
    Err(TryLockError::Error(_)) => Err(Refusal::NoLock(folder.into())),
  }
}

/// Writes a file that only this user can open. It goes to a new file, which then takes the place of the old one. So a
/// stop leaves the one or the other, and never a part.
pub fn save(path: &Path, contents: &[u8]) -> std::io::Result<()> {
  let folder = path.parent().unwrap_or(Path::new("."));
  let mut file = tempfile::Builder::new().make_in(folder, rights::create_file)?;
  file.write_all(contents)?;
  file.as_file().sync_all()?;
  // The library moves no file to a long path on Windows.
  std::fs::rename(file.into_temp_path(), path)?;
  // Without this, a power cut could bring the old file back.
  #[cfg(unix)]
  let _ = File::open(folder).and_then(|folder| folder.sync_all());
  Ok(())
}

/// What others may do with a file or a folder of this user.
fn check(path: &Path) -> Result<rights::Rights, Refusal> {
  match rights::read(path) {
    Ok(rights) if rights.is_own => Ok(rights),
    Ok(_) => Err(Refusal::Foreign(path.into())),
    Err(error) => Err(Refusal::Unknown(path.into(), error)),
  }
}

fn check_key(folder: &Path) -> Result<(), Refusal> {
  let path = folder.join(identity::FILE);
  let rights = check(&path)?;
  if rights.is_read_by_others || rights.is_written_by_others {
    return Err(Refusal::Key(path));
  }
  Ok(())
}

/// Tries for so long while somebody else has the lock.
fn wait(patience: Duration, try_lock: impl Fn() -> Result<(), TryLockError>) -> Result<(), TryLockError> {
  let deadline = Instant::now() + patience;
  loop {
    match try_lock() {
      Err(TryLockError::WouldBlock) if Instant::now() < deadline => std::thread::sleep(STEP),
      result => return result,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{identity::Identity, rights::share};

  mod hold {
    use super::*;

    fn state() -> (tempfile::TempDir, PathBuf) {
      let folder = tempfile::tempdir().unwrap();
      let state = folder.path().join("state");
      Identity::load(&state).unwrap();
      (folder, state)
    }

    #[test]
    fn it_frees_the_folder_for_the_next_agent() {
      let (_folder, state) = state();
      let first = hold(&state).unwrap();
      let next = std::thread::spawn({
        let state = state.clone();
        move || hold(&state)
      });
      drop(first);
      next.join().unwrap().unwrap();
    }

    #[test]
    fn it_leaves_a_key_that_others_can_use() {
      for access in ["r", "w"] {
        let (_folder, state) = state();
        let key = state.join(identity::FILE);
        share(&key, access);
        let before = rights::read(&key).unwrap();
        assert!(matches!(hold(&state), Err(Refusal::Key(_))), "{access}");
        assert_eq!(rights::read(&key).unwrap(), before);
      }
    }

    #[test]
    fn it_leaves_the_folder_of_another_user() {
      #[cfg(unix)]
      let folder = PathBuf::from("/");
      #[cfg(windows)]
      let folder = PathBuf::from(std::env::var("SystemRoot").unwrap());
      #[cfg(unix)]
      if rustix::process::geteuid().is_root() {
        return;
      }
      assert!(matches!(hold(&folder), Err(Refusal::Foreign(_))));
    }

    #[test]
    fn it_takes_the_right_of_others_to_write_from_an_older_folder() {
      let (_folder, state) = state();
      share(&state, "rw");
      // Windows would hand the rights of the folder to the key.
      let key = rights::read(&state.join(identity::FILE)).unwrap();
      assert!(!key.is_read_by_others);
      hold(&state).unwrap();
      let rights = rights::read(&state).unwrap();
      assert!(rights.is_read_by_others && !rights.is_written_by_others);
    }
  }

  mod wait {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn it_gives_up_at_once_when_there_are_no_locks() {
      let tries = Cell::new(0);
      let result = wait(PATIENCE, || {
        tries.set(tries.get() + 1);
        Err(TryLockError::Error(ErrorKind::Unsupported.into()))
      });
      assert!(matches!(result, Err(TryLockError::Error(_))));
      assert_eq!(tries.get(), 1);
    }

    #[test]
    fn it_waits_only_so_long_for_another_agent() {
      let result = wait(Duration::ZERO, || Err(TryLockError::WouldBlock));
      assert!(matches!(result, Err(TryLockError::WouldBlock)));
    }
  }
}
