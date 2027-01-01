//! The folder a program is in, where an update puts the new version.

use std::{
  fs::{File, OpenOptions},
  io::{ErrorKind, Read, Seek},
  path::{Path, PathBuf},
  process::{Command, Stdio},
  time::{Duration, Instant},
};

use tempfile::TempPath;

use crate::{Error, restart::ROLE};

/// How long another update may hold the folder. It holds it only to run and move a file.
const LOCK_PATIENCE: Duration = Duration::from_secs(60);
/// What a system says of a file system that has no locks.
const NO_LOCKS: &[i32] = if cfg!(windows) {
  // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED and ERROR_CALL_NOT_IMPLEMENTED.
  &[1, 50, 120]
} else if cfg!(target_os = "macos") {
  // ENOTSUP, ENOLCK, ENOSYS and EOPNOTSUPP.
  &[45, 77, 78, 102]
} else {
  // ENOLCK, ENOSYS and EOPNOTSUPP.
  &[37, 38, 95]
};
/// What a system says of a file that is no program for it.
const NO_PROGRAM: &[i32] = if cfg!(windows) {
  // ERROR_BAD_EXE_FORMAT and ERROR_EXE_MACHINE_TYPE_MISMATCH.
  &[193, 216]
} else {
  // ENOEXEC, and EBADARCH of macOS.
  &[8, 86]
};
/// How much of what a program printed goes into the reason why it does not start.
const REASON_LENGTH: usize = 200;
/// How long a program may take to say its version. In a test this only ends a hang.
const START_PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 300 } else { 10 });
const STEP: Duration = Duration::from_millis(20);

/// Why a program did not say its version.
#[derive(Debug, thiserror::Error)]
pub enum Silence {
  /// The program is no good on this computer.
  #[error("{0}")]
  Broken(String),
  /// It got no chance to answer, or not in time, so it can be a good one on a busy computer.
  #[error("{0}")]
  Unsure(String),
}

impl From<std::io::Error> for Silence {
  fn from(error: std::io::Error) -> Self {
    Self::Unsure(error.to_string())
  }
}

/// Keeps other updates of the programs in this folder waiting until the caller drops the file, also after a crash. On
/// a file system that has no locks it gives nothing, since an update without one is better than none.
pub fn lock(folder: &Path) -> Result<Option<File>, Error> {
  let deadline = Instant::now() + LOCK_PATIENCE;
  while Instant::now() < deadline {
    match try_lock(folder) {
      Ok(Some(file)) => return Ok(Some(file)),
      Ok(None) => std::thread::sleep(STEP),
      Err(error) if has_no_locks(&error) => return Ok(None),
      Err(error) => return Err(Error::Lock(error)),
    }
  }
  Err(Error::Busy)
}

/// The version that a program prints, or why it does not start.
pub fn printed_version(program: &Path) -> Result<String, Silence> {
  let run = || -> Result<_, Silence> {
    // Files and not pipes, since a pipe stays open for as long as anything the program started.
    let (mut out, mut err) = (tempfile::tempfile()?, tempfile::tempfile()?);
    let mut command = Command::new(program);
    command
      .arg("--version")
      // In a child of the first version, the program would take the empty input for the end of that version.
      .env_remove(ROLE)
      .stdin(Stdio::null())
      .stdout(out.try_clone()?)
      .stderr(err.try_clone()?);
    let deadline = Instant::now() + START_PATIENCE;
    let mut child = loop {
      match command.spawn() {
        // Another thread that starts a program holds the new file open for a moment.
        Err(error) if error.kind() == ErrorKind::ExecutableFileBusy && Instant::now() < deadline => {
          std::thread::sleep(STEP);
        }
        Err(error) if is_no_program(&error) => return Err(Silence::Broken(error.to_string())),
        child => break child?,
      }
    };
    let status = loop {
      if let Some(status) = child.try_wait()? {
        break Some(status);
      }
      if Instant::now() > deadline {
        child.kill()?;
        child.wait()?;
        break None;
      }
      std::thread::sleep(STEP);
    };
    Ok((status, text(&mut out)?, text(&mut err)?))
  };
  let (status, out, err) = run()?;
  let Some(status) = status else {
    let reason = format!("it did not answer in {} seconds", START_PATIENCE.as_secs());
    return Err(Silence::Unsure(reason));
  };
  if !status.success() {
    let said = if err.is_empty() { out } else { err };
    return Err(Silence::Broken(if said.is_empty() { status.to_string() } else { said }));
  }
  let version = out.split_whitespace().last();
  version
    .map(ToOwned::to_owned)
    .ok_or_else(|| Silence::Broken("it printed no version".to_owned()))
}

/// Removes the versions that updates moved aside, and says whether all are gone. One that still runs stays, and what
/// this could not list counts as still there. Only Windows has any.
pub fn remove_old(program: &Path) -> bool {
  let (Some(folder), Some(stem)) = (program.parent(), program.file_stem()) else {
    return true;
  };
  if !cfg!(windows) {
    return true;
  }
  std::fs::read_dir(folder).is_ok_and(|entries| {
    let files = entries.map(|entry| Ok(entry?.path()));
    remove_old_files(files, &stem.to_string_lossy())
  })
}

/// Moves a new program to `path`.
pub fn swap(new: TempPath, path: &Path) -> Result<(), Error> {
  if !cfg!(windows) {
    new.persist(path).map_err(|error| error.error)?;
    return Ok(());
  }
  // Windows lets a program that runs move, but not be written over. Each gets a name of its own, since the ones from
  // earlier updates can still run.
  let old = (0..)
    .map(|number| path.with_extension(format!("{number}.old")))
    .find(|old| !old.exists())
    .unwrap_or_default();
  std::fs::rename(path, &old)?;
  if let Err(error) = new.persist(path) {
    std::fs::rename(&old, path)?;
    return Err(error.error.into());
  }
  // This works when the old version does not run now.
  let _ = std::fs::remove_file(old);
  Ok(())
}

fn has_no_locks(error: &std::io::Error) -> bool {
  error.kind() == ErrorKind::Unsupported || error.raw_os_error().is_some_and(|code| NO_LOCKS.contains(&code))
}

/// Whether the program did not start since the file, or what it needs to run, is no good.
fn is_no_program(error: &std::io::Error) -> bool {
  error.kind() == ErrorKind::NotFound || error.raw_os_error().is_some_and(|code| NO_PROGRAM.contains(&code))
}

/// Removes the old files of the program with this name, and goes on after one that it could not list or remove.
fn remove_old_files(files: impl Iterator<Item = std::io::Result<PathBuf>>, stem: &str) -> bool {
  let mut are_gone = true;
  for file in files {
    let Ok(file) = file else {
      are_gone = false;
      continue;
    };
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let middle = name.strip_prefix(stem).and_then(|rest| rest.strip_suffix(".old"));
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    // An agent at 26.12.1 gave the file no number.
    if middle.is_some_and(|middle| middle.is_empty() || middle.strip_prefix('.').is_some_and(is_number)) {
      are_gone &= std::fs::remove_file(&file).is_ok();
    }
  }
  are_gone
}

fn text(file: &mut File) -> std::io::Result<String> {
  let mut bytes = Vec::new();
  file.rewind()?;
  file.take(64 * 1024).read_to_end(&mut bytes)?;
  let text = String::from_utf8_lossy(&bytes);
  Ok(text.trim().chars().take(REASON_LENGTH).collect())
}

/// Locks the folder itself, so that no file stays behind.
#[cfg(unix)]
fn try_lock(folder: &Path) -> std::io::Result<Option<File>> {
  let file = OpenOptions::new().read(true).open(folder)?;
  match file.try_lock() {
    Ok(()) => Ok(Some(file)),
    Err(std::fs::TryLockError::WouldBlock) => Ok(None),
    Err(std::fs::TryLockError::Error(error)) => Err(error),
  }
}

/// Windows locks no folder, so this opens a file that nobody else can open and that goes when it closes.
#[cfg(windows)]
fn try_lock(folder: &Path) -> std::io::Result<Option<File>> {
  use std::os::windows::fs::OpenOptionsExt;

  const ACCESS_DENIED: i32 = 5;
  const DELETE: u32 = 0x0001_0000;
  const DELETE_ON_CLOSE: u32 = 0x0400_0000;
  const GENERIC_WRITE: u32 = 0x4000_0000;
  const SHARING_VIOLATION: i32 = 32;

  let file = OpenOptions::new()
    .access_mode(GENERIC_WRITE | DELETE)
    .create(true)
    .custom_flags(DELETE_ON_CLOSE)
    .share_mode(0)
    .write(true)
    .open(folder.join(".mako-agent.lock"));
  match file {
    Ok(file) => Ok(Some(file)),
    // Windows denies access to a file that is about to go.
    Err(error) if matches!(error.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION)) => Ok(None),
    Err(error) => Err(error),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod has_no_locks {
    use super::*;

    #[test]
    fn it_tells_a_file_system_without_locks_from_any_other_trouble() {
      for code in NO_LOCKS {
        assert!(has_no_locks(&std::io::Error::from_raw_os_error(*code)), "{code}");
      }
      for kind in [ErrorKind::NotFound, ErrorKind::Other, ErrorKind::PermissionDenied] {
        assert!(!has_no_locks(&kind.into()), "{kind}");
      }
    }
  }

  mod lock {
    use super::*;

    #[test]
    fn it_gives_any_trouble_but_a_file_system_without_locks() {
      let folder = tempfile::tempdir().unwrap();
      let missing = folder.path().join("missing");
      assert!(matches!(lock(&missing), Err(Error::Lock(_))));
    }

    #[test]
    fn it_keeps_other_updates_out_until_the_file_goes() {
      let folder = tempfile::tempdir().unwrap();
      let held = lock(folder.path()).unwrap();
      assert!(held.is_some());
      assert!(try_lock(folder.path()).unwrap().is_none());
      drop(held);
      assert!(lock(folder.path()).unwrap().is_some());
    }
  }

  #[cfg(unix)]
  mod printed_version {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn it_tells_a_broken_program_from_one_that_got_no_chance() {
      let folder = tempfile::tempdir().unwrap();
      let program = folder.path().join("mako-agent");
      let ask = |contents: &str, mode| {
        std::fs::write(&program, contents).unwrap();
        std::fs::set_permissions(&program, PermissionsExt::from_mode(mode)).unwrap();
        printed_version(&program)
      };
      for broken in ["#!/bin/sh\nexit 1", "#!/bin/sh\n", "#!/not/there\n", "\0"] {
        let result = ask(broken, 0o755);
        assert!(matches!(result, Err(Silence::Broken(_))), "{broken:?}: {result:?}");
      }
      let result = ask("#!/bin/sh\n", 0o644);
      assert!(matches!(result, Err(Silence::Unsure(_))), "{result:?}");
    }
  }

  #[cfg(windows)]
  mod remove_old {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_does_not_say_that_all_are_gone_from_a_folder_it_cannot_read() {
      let folder = tempfile::tempdir().unwrap();
      assert!(!remove_old(&folder.path().join("missing/mako-agent.exe")));
    }

    #[test]
    fn it_removes_only_what_an_update_moved_aside() {
      let folder = tempfile::tempdir().unwrap();
      let names = [
        "mako-agent.0.old",
        "mako-agent.1.2.old",
        "mako-agent.old",
        "mako-agent2.old",
      ];
      for name in names {
        std::fs::write(folder.path().join(name), "").unwrap();
      }
      assert!(remove_old(&folder.path().join("mako-agent.exe")));
      let is_there = names.map(|name| folder.path().join(name).exists());
      assert_eq!(is_there, [false, true, false, true]);
    }
  }

  mod remove_old_files {
    use super::*;

    #[test]
    fn it_goes_on_after_an_entry_that_it_cannot_read() {
      let folder = tempfile::tempdir().unwrap();
      let old = folder.path().join("mako-agent.0.old");
      std::fs::write(&old, "").unwrap();
      let files = [Err(ErrorKind::Other.into()), Ok(old.clone())];
      assert!(!remove_old_files(files.into_iter(), "mako-agent"));
      assert!(!old.exists());
      assert!(remove_old_files(std::iter::empty(), "mako-agent"));
    }
  }

  mod swap {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_puts_the_old_program_back_when_the_new_one_cannot_take_its_place() {
      let folder = tempfile::tempdir().unwrap();
      let program = folder.path().join("mako-agent.exe");
      std::fs::write(&program, "old").unwrap();
      let new = tempfile::NamedTempFile::new_in(folder.path()).unwrap().into_temp_path();
      std::fs::remove_file(&new).unwrap();
      assert!(swap(new, &program).is_err());
      let files: Vec<_> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
      assert_eq!(files, [program.as_path()]);
      assert_eq!(std::fs::read(&program).unwrap(), b"old");
    }
  }
}
