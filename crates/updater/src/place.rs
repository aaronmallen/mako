//! The folder a program is in, where an update puts the new version.

use std::{
  fs::{File, OpenOptions},
  io::{ErrorKind, Read, Seek},
  path::Path,
  process::{Command, Stdio},
  time::{Duration, Instant},
};

use tempfile::TempPath;

use crate::{Error, restart::ROLE};

/// How long another update may hold the folder. It holds it only to run and move a file.
const LOCK_PATIENCE: Duration = Duration::from_secs(60);
/// How much of what a program printed goes into the reason why it does not start.
const REASON_LENGTH: usize = 200;
const START_PATIENCE: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(20);

/// Keeps other updates of the programs in this folder waiting until the caller drops the file, also after a crash.
pub fn lock(folder: &Path) -> Result<Option<File>, Error> {
  let deadline = Instant::now() + LOCK_PATIENCE;
  while Instant::now() < deadline {
    match try_lock(folder) {
      Ok(Some(file)) => return Ok(Some(file)),
      Ok(None) => std::thread::sleep(STEP),
      // Some network folders have no locks, and an update without one is better than none.
      Err(_) => return Ok(None),
    }
  }
  Err(Error::Busy)
}

/// The version that a program prints, or why it does not start.
pub fn printed_version(program: &Path) -> Result<String, String> {
  let run = || -> std::io::Result<_> {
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
  let (status, out, err) = run().map_err(|error| error.to_string())?;
  let status = status.ok_or_else(|| format!("it did not answer in {} seconds", START_PATIENCE.as_secs()))?;
  if !status.success() {
    let said = if err.is_empty() { out } else { err };
    return Err(if said.is_empty() { status.to_string() } else { said });
  }
  let version = out.split_whitespace().last();
  version
    .map(ToOwned::to_owned)
    .ok_or_else(|| "it printed no version".to_owned())
}

/// Removes the versions that updates moved aside, and says whether all are gone. One that still runs stays. Only Windows
/// has any.
pub fn remove_old(program: &Path) -> bool {
  let (Some(folder), Some(stem)) = (program.parent(), program.file_stem()) else {
    return true;
  };
  if !cfg!(windows) {
    return true;
  }
  let stem = stem.to_string_lossy();
  let mut are_gone = true;
  for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
    let name = entry.file_name();
    let name = name.to_string_lossy();
    let middle = name.strip_prefix(&*stem).and_then(|rest| rest.strip_suffix(".old"));
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    // An agent at 26.12.1 gave the file no number.
    if middle.is_some_and(|middle| middle.is_empty() || middle.strip_prefix('.').is_some_and(is_number)) {
      are_gone &= std::fs::remove_file(entry.path()).is_ok();
    }
  }
  are_gone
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

  #[cfg(windows)]
  mod remove_old {
    use pretty_assertions::assert_eq;

    use super::*;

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
