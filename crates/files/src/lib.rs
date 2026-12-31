pub mod rights;

use std::{
  fs::File,
  io::{Error, Result, Write},
  path::Path,
};

/// How many random letters and digits end the name of a new file.
const RANDOM_LENGTH: usize = 6;

/// How sure it is that a file which `save` wrote stays.
#[derive(Debug)]
pub enum Saved {
  /// It stays, or the system has no way to tell.
  Kept,
  /// The file is in place, but the system could not flush its folder. A power cut could bring the old file back.
  Loose(Error),
}

/// How the name of each new file starts that is on its way to this place. Nobody else names a file like that, so `sweep`
/// takes no copy that a person made.
pub fn prefix(path: &Path) -> String {
  format!(".mako-save-{}.", path.file_name().unwrap_or_default().to_string_lossy())
}

/// Writes a file that only this user can open. It goes to a new file, which then takes the place of the old one. So a
/// stop leaves the one or the other, and never a part. After an error the old one is still there.
pub fn save(path: &Path, contents: &[u8]) -> Result<Saved> {
  save_in_steps(path, contents, || {})
}

/// Deletes what a stop in the middle of `save` left behind, since it can hold a secret that is gone from the file.
/// Nobody may save this file meanwhile. It goes through the whole folder, and then gives the first error.
pub fn sweep(path: &Path) -> Result<()> {
  sweep_with(path, |left| std::fs::remove_file(left))
}

/// Writes what the file holds to the disk. On macOS `sync_all` asks for a full flush, which a share over SMB refuses, so
/// there a plain one takes its place.
pub fn sync(file: &File) -> Result<()> {
  #[cfg(unix)]
  let result = sync_with(file, File::sync_all, |file| Ok(rustix::fs::fsync(file)?));
  #[cfg(windows)]
  let result = file.sync_all();
  result
}

fn folder(path: &Path) -> &Path {
  path
    .parent()
    .filter(|folder| !folder.as_os_str().is_empty())
    .unwrap_or(Path::new("."))
}

/// Whether a folder gave this error since its file system flushes none, as some shares do.
#[cfg(unix)]
fn has_no_flush(error: &Error) -> bool {
  use rustix::io::Errno;

  [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP]
    .iter()
    .any(|errno| error.raw_os_error() == Some(errno.raw_os_error()))
}

/// Whether this can be what the library puts after the prefix of a new file.
fn is_random(end: &str) -> bool {
  end.len() == RANDOM_LENGTH && end.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Calls `after_step` after each step, where a stop could come.
fn save_in_steps(path: &Path, contents: &[u8], mut after_step: impl FnMut()) -> Result<Saved> {
  let folder = folder(path);
  let mut file = tempfile::Builder::new()
    .prefix(&prefix(path))
    .rand_bytes(RANDOM_LENGTH)
    .make_in(folder, rights::create_file)?;
  after_step();
  file.write_all(contents)?;
  after_step();
  sync(file.as_file())?;
  after_step();
  // The library moves no file to a long path on Windows.
  std::fs::rename(file.into_temp_path(), path)?;
  after_step();
  #[cfg(unix)]
  if let Err(error) = File::open(folder).and_then(|folder| sync(&folder))
    && !has_no_flush(&error)
  {
    return Ok(Saved::Loose(error));
  }
  Ok(Saved::Kept)
}

/// Does what `sweep` says, and takes each file away with `remove`.
fn sweep_with(path: &Path, mut remove: impl FnMut(&Path) -> Result<()>) -> Result<()> {
  let prefix = prefix(path);
  let mut result = Ok(());
  for entry in folder(path).read_dir()? {
    let removed = entry.and_then(|entry| {
      let name = entry.file_name();
      let is_left = name.to_string_lossy().strip_prefix(&prefix).is_some_and(is_random);
      if is_left && entry.file_type()?.is_file() {
        remove(&entry.path())?;
      }
      Ok(())
    });
    result = result.and(removed);
  }
  result
}

/// Calls `full`, and `plain` when the file system does not support that one.
#[cfg(unix)]
fn sync_with(
  file: &File,
  full: impl FnOnce(&File) -> Result<()>,
  plain: impl FnOnce(&File) -> Result<()>,
) -> Result<()> {
  match full(file) {
    Err(error) if error.raw_os_error() == Some(rustix::io::Errno::NOTSUP.raw_os_error()) => plain(file),
    result => result,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The names of all that is in this folder, in order.
  fn names(folder: &Path) -> Vec<String> {
    let entries = folder.read_dir().unwrap();
    let mut names: Vec<_> = entries
      .map(|entry| entry.unwrap().file_name().into_string().unwrap())
      .collect();
    names.sort();
    names
  }

  #[cfg(unix)]
  mod has_no_flush {
    use pretty_assertions::assert_eq;
    use rustix::io::Errno;

    use super::*;

    #[test]
    fn it_tells_a_folder_that_has_no_flush_from_one_that_failed() {
      let errors = [Errno::INVAL, Errno::NOTSUP, Errno::IO];
      assert_eq!(errors.map(|errno| has_no_flush(&errno.into())), [true, true, false]);
    }
  }

  mod save {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_leaves_one_of_the_two_whole_files_at_each_step() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("file");
      save(&path, b"the old one").unwrap();
      let mut found = Vec::new();
      save_in_steps(&path, b"new", || found.push(std::fs::read(&path).unwrap())).unwrap();
      assert_eq!(found, [&b"the old one"[..], b"the old one", b"the old one", b"new"]);
    }

    #[test]
    fn it_makes_a_file_for_this_user_alone_in_the_place_of_an_open_one() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("file");
      rights::create_file(&path).unwrap();
      rights::share(&path, "rw");
      save_in_steps(&path, b"text", || {
        for entry in folder.path().read_dir().unwrap() {
          let entry = entry.unwrap().path();
          assert!(entry == path || !rights::read(&entry).unwrap().is_read_by_others);
        }
      })
      .unwrap();
      let rights = rights::read(&path).unwrap();
      assert!(rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others);
    }

    #[cfg(unix)]
    #[test]
    fn it_says_when_it_wrote_the_file_but_could_not_flush_the_folder() {
      use std::os::unix::fs::PermissionsExt;

      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("file");
      assert!(matches!(save(&path, b"the old one").unwrap(), Saved::Kept));
      if rustix::process::geteuid().is_root() {
        return;
      }
      let allow = |mode| std::fs::set_permissions(folder.path(), PermissionsExt::from_mode(mode)).unwrap();
      // This user can still write there, but not open the folder.
      allow(0o300);
      let saved = save(&path, b"new");
      allow(0o700);
      assert!(matches!(saved.unwrap(), Saved::Loose(_)));
      assert_eq!(std::fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn it_takes_its_new_file_away_when_that_cannot_take_the_place() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("file");
      std::fs::create_dir(&path).unwrap();
      std::fs::write(path.join("inside"), "text").unwrap();
      assert!(save(&path, b"new").is_err());
      assert_eq!(std::fs::read(path.join("inside")).unwrap(), b"text");
      assert_eq!(names(folder.path()), ["file"]);
    }
  }

  mod sweep {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_deletes_only_what_a_stop_left_of_this_file() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("file");
      let kept = [
        ".file",
        ".file.Ab3dEf",
        ".file.backup",
        ".file.bak",
        ".mako-save-file",
        ".mako-save-file.Ab-dEf",
        ".mako-save-file.backup.old",
        ".mako-save-other.Ab3dEf",
        "file",
      ];
      for name in kept
        .into_iter()
        .chain([".mako-save-file.Ab3dEf", ".mako-save-file.Zz9zZz"])
      {
        std::fs::write(folder.path().join(name), "text").unwrap();
      }
      std::fs::create_dir(folder.path().join(".mako-save-file.Folder")).unwrap();
      sweep(&path).unwrap();
      let mut expected = kept.to_vec();
      expected.push(".mako-save-file.Folder");
      expected.sort_unstable();
      assert_eq!(names(folder.path()), expected);
    }

    #[test]
    fn it_finds_what_a_stop_at_each_step_of_a_save_left() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("file");
      let mut left = Vec::new();
      save_in_steps(&path, b"text", || left.extend(names(folder.path()))).unwrap();
      left.retain(|name| name != "file");
      assert_eq!(left.len(), 3);
      for name in &left {
        std::fs::write(folder.path().join(name), "text").unwrap();
      }
      sweep(&path).unwrap();
      assert_eq!(names(folder.path()), ["file"]);
    }
  }

  mod sweep_with {
    use std::io::ErrorKind;

    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_goes_on_after_an_error_and_gives_the_first() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("file");
      for end in ["aaaaaa", "bbbbbb", "cccccc"] {
        std::fs::write(folder.path().join(format!("{}{end}", prefix(&path))), "text").unwrap();
      }
      let mut errors = [ErrorKind::PermissionDenied, ErrorKind::ResourceBusy].into_iter();
      let mut attempts = 0;
      let result = sweep_with(&path, |left| {
        attempts += 1;
        errors
          .next()
          .map_or_else(|| std::fs::remove_file(left), |kind| Err(kind.into()))
      });
      assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
      assert_eq!((attempts, names(folder.path()).len()), (3, 2));
    }
  }

  #[cfg(unix)]
  mod sync {
    use std::io::ErrorKind;

    use pretty_assertions::assert_eq;
    use rustix::io::Errno;

    use super::*;

    #[test]
    fn it_flushes_plainly_where_the_full_flush_is_not_supported() {
      let file = tempfile::tempfile().unwrap();
      let refused = |_: &File| Err(Errno::NOTSUP.into());
      assert!(sync_with(&file, refused, |_| Ok(())).is_ok());
      let error = sync_with(&file, refused, |_| Err(Errno::NOSPC.into())).unwrap_err();
      assert_eq!(error.raw_os_error(), Some(Errno::NOSPC.raw_os_error()));
    }

    #[test]
    fn it_gives_any_other_error() {
      let file = tempfile::tempfile().unwrap();
      let refused = |_: &File| Err(Error::from(ErrorKind::PermissionDenied));
      let error = sync_with(&file, refused, |_| Ok(())).unwrap_err();
      assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    }
  }
}
