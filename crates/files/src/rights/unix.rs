use std::{
  fs::{DirBuilder, File, OpenOptions, Permissions},
  io::Result,
  os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
  path::Path,
  process::Command,
};

use super::Rights;

const OTHERS: u32 = 0o077;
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

/// Takes every right of others, and leaves those of this user as they are.
pub fn make_private(path: &Path) -> Result<()> {
  let mode = path.metadata()?.permissions().mode();
  std::fs::set_permissions(path, Permissions::from_mode(mode & !OTHERS))
}

/// The name of the user who owns this, or the number after a `#` when the system has no name for it.
pub fn owner(path: &Path) -> Option<String> {
  let id = path.metadata().ok()?.uid().to_string();
  let output = Command::new("id").args(["-nu", &id]).output().ok();
  let name = output
    .filter(|output| output.status.success())
    .map(|output| mako_model::clean(&String::from_utf8_lossy(&output.stdout), 64));
  Some(name.filter(|name| !name.is_empty()).unwrap_or_else(|| format!("#{id}")))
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
