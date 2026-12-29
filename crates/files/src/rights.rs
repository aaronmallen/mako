//! Who may use a file or a folder. Unix has a mode for that, and Windows an access list.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::{create_file, create_folder, owner, read, stop_others_writing};
#[cfg(windows)]
pub use windows::{create_file, create_folder, owner, read, stop_others_writing};

/// What others than the user of this program may do. The administrators of the computer do not count, since they can do
/// everything anyway.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rights {
  /// Whether the user of this program owns it.
  pub is_own: bool,
  pub is_read_by_others: bool,
  pub is_written_by_others: bool,
}

/// Lets every user of the computer read or write.
#[cfg(all(any(test, feature = "stand-in"), unix))]
pub fn share(path: &std::path::Path, access: &str) {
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
pub fn share(path: &std::path::Path, access: &str) {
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

  mod create_file {
    use std::io::{ErrorKind, Write};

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

  mod read {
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

    #[test]
    fn it_tells_that_another_user_owns_a_folder_of_the_system() {
      #[cfg(unix)]
      let (folder, is_own) = ("/", rustix::process::geteuid().is_root());
      #[cfg(windows)]
      let (folder, is_own) = (std::env::var("SystemRoot").unwrap(), false);
      assert_eq!(read(folder.as_ref()).unwrap().is_own, is_own);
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
