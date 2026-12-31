//! Who may use a file or a folder. Unix has a mode for that, Windows an access list, and macOS both.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::{
  io::{Error, ErrorKind, Read, Result},
  path::Path,
};

#[cfg(unix)]
pub use unix::{create_file, create_folder, make_private, owner, read, stop_others_writing};
#[cfg(unix)]
use unix::{open_itself, read_open};
#[cfg(windows)]
pub use windows::{create_file, create_folder, make_private, owner, read, stop_others_writing};
#[cfg(windows)]
use windows::{open_itself, read_open};

/// What others than the user of this program may do. The administrators of the computer do not count, since they can do
/// everything anyway.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rights {
  /// Whether the user of this program owns it, by the effective user ID on Unix. On Windows, the system, its
  /// administrators and the identities `CREATOR OWNER` and `OWNER RIGHTS` count as this user too.
  pub is_own: bool,
  pub is_read_by_others: bool,
  pub is_written_by_others: bool,
}

/// Makes sure that this user owns a file or folder and that no other user can change it. On Windows it takes the other
/// owners that `Rights::is_own` names too.
pub fn check_own(path: &Path) -> Result<()> {
  check(path, read(path)?)
}

/// Reads a file of at most `limit` bytes that this user owns and that no other user can open. It follows no link, and
/// checks the file that it opened, so nobody can put another in its place after the check.
pub fn read_private(path: &Path, limit: u64) -> Result<Vec<u8>> {
  let file = open_itself(path)?;
  if !file.metadata()?.is_file() {
    return Err(refusal(path, "is not a plain file"));
  }
  let rights = read_open(&file)?;
  if !rights.is_own {
    return Err(refusal(path, "belongs to another user"));
  }
  if rights.is_read_by_others || rights.is_written_by_others {
    return Err(refusal(path, "is open to other users"));
  }
  let mut contents = Vec::new();
  file.take(limit.saturating_add(1)).read_to_end(&mut contents)?;
  if contents.len() as u64 > limit {
    return Err(refusal(path, "is too long"));
  }
  Ok(contents)
}

fn check(path: &Path, rights: Rights) -> Result<()> {
  if !rights.is_own {
    Err(refusal(path, "belongs to another user"))
  } else if rights.is_written_by_others {
    Err(refusal(path, "is open to changes by other users"))
  } else {
    Ok(())
  }
}

fn refusal(path: &Path, problem: &str) -> Error {
  let text = format!("{} {problem}", path.display());
  Error::new(ErrorKind::PermissionDenied, text)
}

/// Lets every user of the computer read or write.
#[cfg(all(any(test, feature = "stand-in"), unix))]
pub fn share(path: &Path, access: &str) {
  use std::os::unix::fs::PermissionsExt;

  let mut mode = path.metadata().unwrap().permissions().mode();
  for (letter, bits) in [('r', 0o044), ('w', 0o022)] {
    mode |= if access.contains(letter) { bits } else { 0 };
  }
  if path.is_dir() {
    mode |= 0o011;
  }
  std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
}

/// Lets every user of the computer read or write.
#[cfg(all(any(test, feature = "stand-in"), windows))]
pub fn share(path: &Path, access: &str) {
  let rights: Vec<&str> = [('r', "RX"), ('w', "W")]
    .into_iter()
    .filter(|(letter, _)| access.contains(*letter))
    .map(|(_, right)| right)
    .collect();
  let inherits = if path.is_dir() { "(OI)(CI)" } else { "" };
  // The group of everyone, whatever its name is in the language of this system.
  let grant = format!("*S-1-1-0:{inherits}({})", rights.join(","));
  // The long form reaches past 260 characters, as a folder of a test does.
  let output = std::process::Command::new("icacls")
    .arg(std::fs::canonicalize(path).unwrap())
    .args(["/grant", &grant])
    .output()
    .unwrap();
  let said = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
  assert!(output.status.success(), "icacls {}: {said}", path.display());
}

#[cfg(test)]
mod tests {
  use super::*;

  const PRIVATE: Rights = Rights {
    is_own: true,
    is_read_by_others: false,
    is_written_by_others: false,
  };

  mod check {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_refuses_what_another_user_owns() {
      let rights = Rights {
        is_own: false,
        ..PRIVATE
      };
      let error = check("state".as_ref(), rights).unwrap_err();
      assert_eq!(error.kind(), ErrorKind::PermissionDenied);
      assert_eq!(error.to_string(), "state belongs to another user");
    }
  }

  mod check_own {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_refuses_what_others_can_change_and_takes_what_they_can_read() {
      let folder = tempfile::tempdir().unwrap();
      for (access, is_fine) in [("r", true), ("w", false), ("rw", false)] {
        let file = folder.path().join(access);
        create_file(&file).unwrap();
        share(&file, access);
        let result = check_own(&file).map_err(|error| error.kind());
        assert_eq!(result.is_ok(), is_fine, "{access}: {result:?}");
      }
      let gone = check_own(&folder.path().join("gone")).unwrap_err();
      assert_eq!(gone.kind(), ErrorKind::NotFound);
    }
  }

  mod create_file {
    use std::io::Write;

    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_makes_a_file_for_this_user_alone_also_in_an_open_folder() {
      let folder = tempfile::tempdir().unwrap();
      share(folder.path(), "rw");
      let file = folder.path().join("file");
      create_file(&file).unwrap().write_all(b"text").unwrap();
      assert_eq!(read(&file).unwrap(), PRIVATE);
      assert_eq!(create_file(&file).unwrap_err().kind(), ErrorKind::AlreadyExists);
      assert_eq!(std::fs::read(&file).unwrap(), b"text");
    }
  }

  mod create_folder {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_makes_a_folder_for_this_user_alone_and_leaves_one_that_is_there() {
      let folder = tempfile::tempdir().unwrap();
      share(folder.path(), "rw");
      let new = folder.path().join("a/new one");
      create_folder(&new).unwrap();
      assert_eq!(read(&new).unwrap(), PRIVATE);
      share(&new, "r");
      create_folder(&new).unwrap();
      assert!(read(&new).unwrap().is_read_by_others);
    }
  }

  mod make_private {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_leaves_a_file_and_a_folder_to_this_user_alone() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("folder");
      create_folder(&path).unwrap();
      let file = path.join("file");
      std::fs::write(&file, "text").unwrap();
      for path in [&file, &path] {
        share(path, "rw");
        make_private(path).unwrap();
        assert_eq!(read(path).unwrap(), PRIVATE);
      }
      // This user can still use both.
      std::fs::write(path.join("other"), "text").unwrap();
      assert_eq!(std::fs::read(&file).unwrap(), b"text");
    }
  }

  mod read {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_tells_what_others_may_do() {
      let folder = tempfile::tempdir().unwrap();
      for (access, is_read, is_written) in [("r", true, false), ("w", false, true), ("rw", true, true)] {
        let file = folder.path().join(access);
        create_file(&file).unwrap();
        share(&file, access);
        let rights = read(&file).unwrap();
        assert!(rights.is_own);
        assert_eq!(
          (rights.is_read_by_others, rights.is_written_by_others),
          (is_read, is_written),
          "{access}"
        );
      }
    }
  }

  mod read_private {
    use pretty_assertions::assert_eq;

    use super::*;

    fn refusal(path: &Path) -> String {
      let error = read_private(path, 4).unwrap_err();
      assert_eq!(error.kind(), ErrorKind::PermissionDenied);
      error.to_string()
    }

    #[test]
    fn it_reads_a_file_for_this_user_alone_up_to_the_limit() {
      let folder = tempfile::tempdir().unwrap();
      let file = folder.path().join("file");
      create_file(&file).unwrap();
      std::fs::write(&file, "text").unwrap();
      assert_eq!(read_private(&file, 4).unwrap(), b"text");
      std::fs::write(&file, "texts").unwrap();
      assert!(refusal(&file).contains("is too long"));
    }

    #[cfg(unix)]
    #[test]
    fn it_refuses_a_file_that_another_user_owns() {
      if !rustix::process::geteuid().is_root() {
        assert!(refusal("/etc/passwd".as_ref()).contains("belongs to another user"));
      }
    }

    #[test]
    fn it_refuses_a_file_that_others_can_open() {
      let folder = tempfile::tempdir().unwrap();
      for access in ["r", "w"] {
        let file = folder.path().join(access);
        create_file(&file).unwrap();
        share(&file, access);
        assert!(refusal(&file).contains("is open to other users"), "{access}");
      }
    }

    #[cfg(unix)]
    #[test]
    fn it_refuses_a_link_and_a_folder() {
      let folder = tempfile::tempdir().unwrap();
      let (file, link) = (folder.path().join("file"), folder.path().join("link"));
      create_file(&file).unwrap();
      std::os::unix::fs::symlink(&file, &link).unwrap();
      assert!(read_private(&file, 4).is_ok());
      assert!(read_private(&link, 4).is_err());
      assert!(refusal(folder.path()).contains("is not a plain file"));
    }

    #[cfg(windows)]
    #[test]
    fn it_refuses_a_link_to_a_file() {
      /// `ERROR_PRIVILEGE_NOT_HELD`.
      const MAY_NOT_LINK: i32 = 1314;

      let folder = tempfile::tempdir().unwrap();
      let (file, link) = (folder.path().join("file"), folder.path().join("link"));
      create_file(&file).unwrap();
      match std::os::windows::fs::symlink_file(&file, &link) {
        // Only an administrator or a computer in developer mode may make a link. The machines of CI may.
        Err(error) if error.raw_os_error() == Some(MAY_NOT_LINK) && std::env::var_os("CI").is_none() => {
          eprintln!("SKIPPED: this user may not make a link");
          return;
        }
        result => result.unwrap(),
      }
      assert!(read_private(&file, 4).is_ok());
      assert!(refusal(&link).contains("is not a plain file"));
    }
  }

  mod stop_others_writing {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_leaves_the_right_to_read() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("folder");
      create_folder(&path).unwrap();
      share(&path, "rw");
      stop_others_writing(&path).unwrap();
      let expected = Rights {
        is_read_by_others: true,
        ..PRIVATE
      };
      assert_eq!(read(&path).unwrap(), expected);
      // This user can still use it.
      std::fs::write(path.join("file"), "text").unwrap();
      assert_eq!(std::fs::read(path.join("file")).unwrap(), b"text");
    }
  }
}
