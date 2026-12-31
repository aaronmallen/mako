//! Who may use a file or a folder. Unix has a mode for that, Windows an access list, and macOS both.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::{
  io::{Error, ErrorKind, Result},
  path::Path,
};

#[cfg(unix)]
pub use unix::{create_file, create_folder, make_private, owner, read, stop_others_writing};
#[cfg(windows)]
pub use windows::{create_file, create_folder, make_private, owner, read, stop_others_writing};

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
  let rights = read(path)?;
  let problem = if !rights.is_own {
    "belongs to another user"
  } else if rights.is_written_by_others {
    "is open to changes by other users"
  } else {
    return Ok(());
  };
  let text = format!("{} {problem}", path.display());
  Err(Error::new(ErrorKind::PermissionDenied, text))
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

  mod check_own {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_refuses_what_another_user_owns() {
      #[cfg(unix)]
      let folder = "/".to_owned();
      #[cfg(windows)]
      let folder = std::env::var("SystemRoot").unwrap();
      #[cfg(unix)]
      if rustix::process::geteuid().is_root() {
        return;
      }
      let error = check_own(folder.as_ref()).unwrap_err();
      assert_eq!(error.kind(), ErrorKind::PermissionDenied);
      assert!(error.to_string().contains("belongs to another user"), "{error}");
    }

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
    fn it_tells_that_another_user_owns_a_folder_of_the_system() {
      #[cfg(unix)]
      let (folder, is_own) = ("/", rustix::process::geteuid().is_root());
      #[cfg(windows)]
      let (folder, is_own) = (std::env::var("SystemRoot").unwrap(), false);
      assert_eq!(read(folder.as_ref()).unwrap().is_own, is_own);
    }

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
