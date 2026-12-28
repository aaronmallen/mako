pub mod rights;

use std::{fs::File, io::Write, path::Path};

/// Writes a file that only this user can open. It goes to a new file, which then takes the place of the old one. So a
/// stop leaves the one or the other, and never a part.
pub fn save(path: &Path, contents: &[u8]) -> std::io::Result<()> {
  let folder = path.parent().unwrap_or(Path::new("."));
  let mut file = tempfile::Builder::new().make_in(folder, rights::create_file)?;
  file.write_all(contents)?;
  file.as_file().sync_all()?;
  // The library moves no file to a long path on Windows.
  std::fs::rename(file.into_temp_path(), path)?;
  // Without this, a power cut could bring the old file back.
  #[cfg(unix)]
  let _ = File::open(folder).and_then(|folder| folder.sync_all());
  Ok(())
}
