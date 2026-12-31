//! How a program gives way to its new version.

/// Windows cannot turn one program into another, so the first version stays and starts each later one. A later version
/// that has an update ends with `AGAIN`, and the first one starts what is there now. So there are never more than two.
#[cfg(windows)]
mod windows {
  use std::{
    io::Read,
    os::windows::process::CommandExt,
    process::{Child, Stdio},
    time::Duration,
  };

  use super::*;
  use crate::place;

  /// Every later version has to keep this code and the words of `ROLE`, since the first one stays until the computer or
  /// the user stops it.
  const AGAIN: u8 = 75;

  /// Keeps Ctrl+C from a child. It ends when the first version does, after it removed the old files.
  const NEW_PROCESS_GROUP: u32 = 0x200;

  const ROLE_CHILD: &str = "child";
  const ROLE_TIDY: &str = "tidy";

  /// A program calls this first, with its own path. In a child it ends the program once the first version is gone.
  pub fn follow(program: &Path) {
    let program = program.to_owned();
    let wait = move || {
      // The first version writes nothing here, and Windows closes it when that ends in any way.
      let _ = std::io::stdin().read_to_end(&mut Vec::new());
      for _ in 0..50 {
        if place::remove_old(&program) {
          break;
        }
        std::thread::sleep(Duration::from_millis(100));
      }
      std::process::exit(0);
    };
    match std::env::var(ROLE).as_deref() {
      Ok(ROLE_CHILD) => {
        std::thread::spawn(wait);
      }
      Ok(ROLE_TIDY) => wait(),
      _ => {}
    }
  }

  /// Starts the new version with the arguments this one got, and stays until it ends.
  pub fn start(program: &Path) -> Result<ExitCode, Error> {
    // Only a child has a first version that starts it again. A user can have the variable for another reason.
    if std::env::var(ROLE).as_deref() == Ok(ROLE_CHILD) {
      return Ok(AGAIN.into());
    }
    loop {
      let mut child = spawn(program, ROLE_CHILD)?;
      // `wait` would close it, and then the child would end.
      let _stdin = child.stdin.take();
      let status = child.wait()?;
      if status.code() == Some(AGAIN.into()) {
        continue;
      }
      // This program runs from an old file, which only another one can remove.
      if let Ok(child) = spawn(program, ROLE_TIDY) {
        std::mem::forget(child);
      }
      return Ok(if status.success() {
        ExitCode::SUCCESS
      } else {
        ExitCode::FAILURE
      });
    }
  }

  fn spawn(program: &Path, role: &str) -> Result<Child, Error> {
    Command::new(program)
      .args(std::env::args_os().skip(1))
      .creation_flags(NEW_PROCESS_GROUP)
      .env(ROLE, role)
      .stdin(Stdio::piped())
      .spawn()
  }

  #[cfg(test)]
  mod tests {
    use super::*;

    mod start {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_uses_the_words_and_the_code_of_earlier_agents() {
        let words = [ROLE, ROLE_CHILD, ROLE_TIDY];
        assert_eq!((words, AGAIN), (["MAKO_AGENT_ROLE", "child", "tidy"], 75));
      }
    }
  }
}

use std::{
  io::Error,
  path::Path,
  process::{Command, ExitCode},
};

#[cfg(windows)]
pub use windows::{follow, start};

/// Tells a program what it is to the first version, on Windows. One that only has to say its version gets none.
pub const ROLE: &str = "MAKO_AGENT_ROLE";

/// A program calls this first, with its own path. It does nothing here, since only Windows runs a new version as the
/// child of the old one.
#[cfg(unix)]
pub fn follow(_program: &Path) {}

/// Starts the new version with the arguments this one got. It becomes the new program, so that whatever started this
/// one sees no change.
#[cfg(unix)]
pub fn start(program: &Path) -> Result<ExitCode, Error> {
  use std::os::unix::process::CommandExt;

  Err(Command::new(program).args(std::env::args_os().skip(1)).exec())
}
