use std::{
  fs::{DirBuilder, File, OpenOptions, Permissions},
  io::Result,
  os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
  path::Path,
};

use super::Rights;

const OTHERS_READ: u32 = 0o044;
const OTHERS_WRITE: u32 = 0o022;

/// Makes a new file that only this user can open.
pub fn create_file(path: &Path) -> Result<File> {
  OpenOptions::new()
    .create_new(true)
    .mode(0o600)
    .read(true)
    .write(true)
    .open(path)
}

/// Makes a folder that only this user can open, unless it is there.
pub fn create_folder(path: &Path) -> Result<()> {
  DirBuilder::new().mode(0o700).recursive(true).create(path)
}

pub fn read(path: &Path) -> Result<Rights> {
  let metadata = path.metadata()?;
  Ok(Rights {
    is_own: metadata.uid() == rustix::process::geteuid().as_raw(),
    is_read_by_others: metadata.mode() & OTHERS_READ != 0,
    is_written_by_others: metadata.mode() & OTHERS_WRITE != 0,
  })
}

/// Takes the right of others to write, and leaves all else as it is.
pub fn stop_others_writing(path: &Path) -> Result<()> {
  let mode = path.metadata()?.permissions().mode();
  std::fs::set_permissions(path, Permissions::from_mode(mode & !OTHERS_WRITE))
}
