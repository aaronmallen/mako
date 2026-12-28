//! Keeps what this test program logs, for tests that look for a secret in it.

use std::sync::{LazyLock, Mutex};

/// The one log of the test program. It keeps the lines of each crate from the first use on.
pub static LINES: LazyLock<&'static Lines> = LazyLock::new(|| {
  let lines: &'static Lines = Box::leak(Box::default());
  log::set_logger(lines).unwrap();
  log::set_max_level(log::LevelFilter::Trace);
  lines
});

#[derive(Default)]
pub struct Lines(Mutex<String>);

impl Lines {
  pub fn text(&self) -> String {
    self.0.lock().unwrap().clone()
  }
}

impl log::Log for Lines {
  fn enabled(&self, _: &log::Metadata<'_>) -> bool {
    true
  }

  fn flush(&self) {}

  fn log(&self, record: &log::Record<'_>) {
    *self.0.lock().unwrap() += &format!("{} {}\n", record.target(), record.args());
  }
}
