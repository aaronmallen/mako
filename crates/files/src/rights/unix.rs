#[cfg(target_os = "macos")]
mod acl;

use std::{
  fs::{DirBuilder, File, Metadata, OpenOptions, Permissions},
  io::Result,
  os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
  path::Path,
};

use rustix::fs::OFlags;

use super::Rights;

const OTHERS: u32 = 0o077;
const OTHERS_READ: u32 = 0o044;
const OTHERS_WRITE: u32 = 0o022;

/// Makes a new file that only this user can open.
pub fn create_file(path: &Path) -> Result<File> {
  let file = OpenOptions::new()
    .create_new(true)
    .mode(0o600)
    .read(true)
    .write(true)
    .open(path)?;
  // shortcut: others whom the folder lets in could open the file before this. `openx_np` would leave them no moment.
  #[cfg(target_os = "macos")]
  if let Err(error) = acl::limit(path, 0) {
    let _ = std::fs::remove_file(path);
    return Err(error);
  }
  Ok(file)
}

/// Makes a folder that only this user can open, unless it is there.
pub fn create_folder(path: &Path) -> Result<()> {
  #[cfg(target_os = "macos")]
  let new: Vec<&Path> = path.ancestors().take_while(|folder| !folder.exists()).collect();
  DirBuilder::new().mode(0o700).recursive(true).create(path)?;
  #[cfg(target_os = "macos")]
  for folder in new.into_iter().filter(|folder| !folder.as_os_str().is_empty()) {
    acl::limit(folder, 0)?;
  }
  Ok(())
}

/// Takes every right of others, and leaves those of this user as they are.
pub fn make_private(path: &Path) -> Result<()> {
  let mode = path.metadata()?.permissions().mode();
  #[cfg(target_os = "macos")]
  acl::limit(path, 0)?;
  std::fs::set_permissions(path, Permissions::from_mode(mode & !OTHERS))
}

/// Opens a file to read it, and never what a link leads to. It does not wait for a pipe.
pub fn open_itself(path: &Path) -> Result<File> {
  let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
  OpenOptions::new()
    .custom_flags(flags.bits() as i32)
    .read(true)
    .open(path)
}

/// The ID of the user who owns this, after a `#` as `sudo -u` takes it. A look for the name could hang.
pub fn owner(path: &Path) -> Option<String> {
  Some(format!("#{}", path.metadata().ok()?.uid()))
}

pub fn read(path: &Path) -> Result<Rights> {
  let rights = rights(&path.metadata()?);
  #[cfg(target_os = "macos")]
  let rights = with_list(rights, acl::others(path)?);
  Ok(rights)
}

/// Does as `read` for the file that is open, whatever is at its path now.
pub fn read_open(file: &File) -> Result<Rights> {
  let rights = rights(&file.metadata()?);
  #[cfg(target_os = "macos")]
  let rights = with_list(rights, acl::others_open(file)?);
  Ok(rights)
}

/// Takes the right of others to write, and leaves all else as it is.
pub fn stop_others_writing(path: &Path) -> Result<()> {
  let mode = path.metadata()?.permissions().mode();
  #[cfg(target_os = "macos")]
  acl::limit(path, !acl::WRITE)?;
  std::fs::set_permissions(path, Permissions::from_mode(mode & !OTHERS_WRITE))
}

fn is_this_user(id: u32) -> bool {
  id == rustix::process::geteuid().as_raw()
}

fn rights(metadata: &Metadata) -> Rights {
  Rights {
    is_own: is_this_user(metadata.uid()),
    is_read_by_others: metadata.mode() & OTHERS_READ != 0,
    is_written_by_others: metadata.mode() & OTHERS_WRITE != 0,
  }
}

/// Adds what the access list lets others do.
#[cfg(target_os = "macos")]
const fn with_list(rights: Rights, others: u64) -> Rights {
  Rights {
    is_read_by_others: rights.is_read_by_others || others & acl::READ != 0,
    is_written_by_others: rights.is_written_by_others || others & acl::WRITE != 0,
    ..rights
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[cfg(target_os = "macos")]
  mod access_list {
    use std::{io::ErrorKind, process::Command};

    use pretty_assertions::assert_eq;

    use super::*;
    use crate::rights::check_own;

    /// Adds an entry to the access list.
    fn allow(path: &Path, entry: &str) {
      let status = Command::new("chmod").args(["+a", entry]).arg(path).status().unwrap();
      assert!(status.success(), "{entry}");
    }

    /// The access list as the system shows it, without the number and the mode.
    fn list(path: &Path) -> Vec<String> {
      let output = Command::new("ls").arg("-lde").arg(path).output().unwrap();
      let text = String::from_utf8(output.stdout).unwrap();
      let entries = text.lines().skip(1);
      entries
        .map(|line| line.split_once(": ").unwrap().1.to_owned())
        .collect()
    }

    /// The name of this user.
    fn me() -> String {
      let output = Command::new("id").arg("-un").output().unwrap();
      String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// What others may do: read and write.
    fn others(path: &Path) -> (bool, bool) {
      let rights = read(path).unwrap();
      (rights.is_read_by_others, rights.is_written_by_others)
    }

    #[test]
    fn it_counts_what_the_list_lets_others_do_beside_the_mode() {
      let folder = tempfile::tempdir().unwrap();
      let own = format!("user:{} allow read,write", me());
      let cases = [
        ("user:nobody allow read", (true, false)),
        ("user:nobody allow write", (false, true)),
        ("everyone allow append", (false, true)),
        ("group:everyone allow writesecurity", (false, true)),
        ("everyone allow execute", (false, false)),
        ("everyone deny read,write", (false, false)),
        (&own, (false, false)),
      ];
      for (index, (entry, expected)) in cases.into_iter().enumerate() {
        let file = folder.path().join(index.to_string());
        create_file(&file).unwrap();
        allow(&file, entry);
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(others(&file), expected, "{entry}");
        // Nobody can open the one that says no to everyone.
        if !entry.contains("deny") {
          let open = open_itself(&file).unwrap();
          assert_eq!(read_open(&open).unwrap(), read(&file).unwrap(), "{entry}");
        }
        let result = check_own(&file).map_err(|error| error.kind());
        let refused = Err(ErrorKind::PermissionDenied);
        assert_eq!(result, if expected.1 { refused } else { Ok(()) }, "{entry}");
      }
    }

    #[test]
    fn it_leaves_a_new_file_and_folder_without_what_the_folder_above_hands_down() {
      let folder = tempfile::tempdir().unwrap();
      make_private(folder.path()).unwrap();
      allow(
        folder.path(),
        "everyone allow list,add_file,file_inherit,directory_inherit,only_inherit",
      );
      assert_eq!(others(folder.path()), (false, false));
      let plain = folder.path().join("plain");
      std::fs::write(&plain, "").unwrap();
      assert_eq!(others(&plain), (true, true));
      let (file, new) = (folder.path().join("file"), folder.path().join("a/b"));
      create_file(&file).unwrap();
      create_folder(&new).unwrap();
      for path in [&file, &new, new.parent().unwrap()] {
        assert!(list(path).is_empty(), "{}", path.display());
      }
      crate::save(&plain, b"text").unwrap();
      assert!(list(&plain).is_empty());
    }

    #[test]
    fn it_takes_every_right_of_others_and_none_of_this_user() {
      let folder = tempfile::tempdir().unwrap();
      let own = format!("user:{} allow list", me());
      allow(folder.path(), &own);
      allow(folder.path(), "everyone allow list,search,add_file");
      allow(folder.path(), "user:nobody allow readattr");
      make_private(folder.path()).unwrap();
      assert_eq!(others(folder.path()), (false, false));
      assert_eq!(list(folder.path()), [own]);
    }

    #[test]
    fn it_takes_only_the_right_to_write() {
      let folder = tempfile::tempdir().unwrap();
      allow(folder.path(), "everyone allow list,add_file,delete_child");
      allow(folder.path(), "user:nobody allow add_file,file_inherit,only_inherit");
      allow(folder.path(), "everyone deny delete");
      stop_others_writing(folder.path()).unwrap();
      assert_eq!(others(folder.path()), (true, false));
      assert_eq!(
        list(folder.path()),
        ["group:everyone deny delete", "group:everyone allow list"]
      );
    }
  }
  mod is_this_user {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_takes_the_id_of_this_user_alone() {
      let id = rustix::process::geteuid().as_raw();
      let ids = [id, id ^ 1, id ^ 1000];
      assert_eq!(ids.map(is_this_user), [true, false, false]);
    }
  }

  mod owner {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_the_id_as_sudo_takes_it() {
      let folder = tempfile::tempdir().unwrap();
      let id = rustix::process::geteuid().as_raw();
      assert_eq!(owner(folder.path()), Some(format!("#{id}")));
      assert_eq!(owner(&folder.path().join("gone")), None);
    }
  }
  mod stop_others_writing {
    use std::io::ErrorKind;

    use pretty_assertions::assert_eq;

    use super::*;
    use crate::rights::check_own;

    #[test]
    fn it_takes_the_right_of_the_group_or_of_all_others() {
      let folder = tempfile::tempdir().unwrap();
      let file = folder.path().join("file");
      create_file(&file).unwrap();
      for mode in [0o620, 0o602] {
        std::fs::set_permissions(&file, Permissions::from_mode(mode)).unwrap();
        assert_eq!(
          check_own(&file).unwrap_err().kind(),
          ErrorKind::PermissionDenied,
          "{mode:o}"
        );
        stop_others_writing(&file).unwrap();
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600, "{mode:o}");
      }
    }
  }
}
