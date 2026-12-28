//! Keeps what the log of this crate would show, for tests that look for a secret in it.

use std::sync::Mutex;

static LOG: Mutex<String> = Mutex::new(String::new());

struct Recorder;

impl log::Log for Recorder {
  fn enabled(&self, metadata: &log::Metadata) -> bool {
    metadata.target().starts_with("mako")
  }

  fn flush(&self) {}

  fn log(&self, record: &log::Record) {
    if self.enabled(record.metadata()) {
      let mut log = LOG.lock().unwrap();
      log.push_str(&record.args().to_string());
      log.push('\n');
    }
  }
}

/// Keeps every line from now on, the most detailed ones too.
pub fn start() {
  if log::set_logger(&Recorder).is_ok() {
    log::set_max_level(log::LevelFilter::Trace);
  }
}

pub fn text() -> String {
  LOG.lock().unwrap().clone()
}
