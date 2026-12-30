use std::{
  fs::File,
  io::Write,
  path::Path,
  sync::{Mutex, PoisonError},
};

use log::{LevelFilter, Log, Metadata, Record};

const LARGEST: u64 = 5 * 1024 * 1024;

/// Writes Mako's own messages to one file, and keeps the file before it once it grows large.
pub struct Logger(Mutex<File>);

impl Logger {
  pub fn start(path: &Path, level: LevelFilter) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
      std::fs::create_dir_all(folder)?;
    }
    if path.metadata().is_ok_and(|file| file.len() > LARGEST) {
      std::fs::rename(path, path.with_extension("log.old"))?;
    }
    let file = File::options().append(true).create(true).open(path)?;
    log::set_boxed_logger(Box::new(Self(Mutex::new(file)))).map_err(std::io::Error::other)?;
    log::set_max_level(level);
    Ok(())
  }
}

impl Log for Logger {
  fn enabled(&self, metadata: &Metadata) -> bool {
    metadata.target().starts_with("mako") && metadata.level() <= log::max_level()
  }

  fn flush(&self) {}

  fn log(&self, record: &Record) {
    if self.enabled(record.metadata()) {
      let at = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S");
      let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      let _ = writeln!(file, "{at} {} {}: {}", record.level(), record.target(), record.args());
    }
  }
}
