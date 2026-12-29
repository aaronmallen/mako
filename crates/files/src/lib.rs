pub mod rights;

use std::{
  fs::File,
  io::{Result, Write},
  path::Path,
};

/// Writes a file that only this user can open. It goes to a new file, which then takes the place of the old one. So a
/// stop leaves the one or the other, and never a part.
pub fn save(path: &Path, contents: &[u8]) -> Result<()> {
  save_in_steps(path, contents, || {})
}

/// Deletes what a stop in the middle of `save` left behind, since it can hold a secret that is gone from the file.
/// Nobody may save this file meanwhile.
pub fn sweep(path: &Path) -> Result<()> {
  let prefix = prefix(path);
  for entry in folder(path).read_dir()? {
    let entry = entry?;
    if entry.file_name().to_string_lossy().starts_with(&prefix) {
      std::fs::remove_file(entry.path())?;
    }
  }
  Ok(())
}

/// Writes what the file holds to the disk. On macOS `sync_all` asks for a full flush, which a share over SMB refuses, so
/// there a plain one takes its place.
pub fn sync(file: &File) -> Result<()> {
  sync_with(file, File::sync_all)
}

fn folder(path: &Path) -> &Path {
  path
    .parent()
    .filter(|folder| !folder.as_os_str().is_empty())
    .unwrap_or(Path::new("."))
}

/// How the name of each new file starts that is on its way to this place.
fn prefix(path: &Path) -> String {
  format!(".{}.", path.file_name().unwrap_or_default().to_string_lossy())
}

/// Calls `after_step` after each step, where a stop could come.
fn save_in_steps(path: &Path, contents: &[u8], mut after_step: impl FnMut()) -> Result<()> {
  let folder = folder(path);
  let mut file = tempfile::Builder::new()
    .prefix(&prefix(path))
    .make_in(folder, rights::create_file)?;
  after_step();
  file.write_all(contents)?;
  after_step();
  sync(file.as_file())?;
  after_step();
  // The library moves no file to a long path on Windows.
  std::fs::rename(file.into_temp_path(), path)?;
  after_step();
  // Without this, a power cut could bring the old file back.
  #[cfg(unix)]
  let _ = File::open(folder).and_then(|folder| sync(&folder));
  Ok(())
}

/// Calls `full`, and a plain flush when the file system does not support that one.
fn sync_with(file: &File, full: impl FnOnce(&File) -> Result<()>) -> Result<()> {
  match full(file) {
    #[cfg(unix)]
    Err(error) if error.raw_os_error() == Some(rustix::io::Errno::NOTSUP.raw_os_error()) => {
      Ok(rustix::fs::fsync(file)?)
    }
    result => result,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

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
  }

  mod sweep {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_deletes_only_what_a_stop_left_of_this_file() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("file");
      for name in ["file", ".file.Ab3dEf", ".file", ".other.Ab3dEf"] {
        std::fs::write(folder.path().join(name), "text").unwrap();
      }
      sweep(&path).unwrap();
      let names = folder
        .path()
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().file_name());
      let mut names: Vec<String> = names.map(|name| name.into_string().unwrap()).collect();
      names.sort();
      assert_eq!(names, [".file", ".other.Ab3dEf", "file"]);
    }
  }

  mod sync {
    use std::io::{Error, ErrorKind};

    use pretty_assertions::assert_eq;

    use super::*;

    #[cfg(unix)]
    #[test]
    fn it_flushes_plainly_where_the_full_flush_is_not_supported() {
      let file = tempfile::tempfile().unwrap();
      let refused = |_: &File| Err(Error::from_raw_os_error(rustix::io::Errno::NOTSUP.raw_os_error()));
      assert!(sync_with(&file, refused).is_ok());
    }

    #[test]
    fn it_gives_any_other_error() {
      let file = tempfile::tempfile().unwrap();
      let error = sync_with(&file, |_| Err(Error::from(ErrorKind::PermissionDenied))).unwrap_err();
      assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    }
  }
}
