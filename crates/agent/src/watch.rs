//! The job of a watcher, which looks after other hosts and sends alerts. It is off unless somebody turns it on at this
//! host.

use std::path::Path;

use log::{LevelFilter, Log, Metadata, Record};
use mako_updater::Updater;
use mako_watcher::{Running, StateFile};

/// Passes on what the crates of Mako log. The lines of other crates can name the host of a call.
struct Logger;

impl Log for Logger {
  fn enabled(&self, metadata: &Metadata<'_>) -> bool {
    metadata.target().starts_with("mako")
  }

  fn flush(&self) {}

  fn log(&self, record: &Record<'_>) {
    if self.enabled(record.metadata()) {
      eprintln!("mako-agent: {}", record.args());
    }
  }
}

/// Starts the watcher in the folder that this agent holds.
pub fn start(folder: &Path) -> std::io::Result<Running> {
  let _ = log::set_logger(&Logger);
  log::set_max_level(LevelFilter::Info);
  // The text of a panic can hold what the code worked on, such as an address.
  std::panic::set_hook(Box::new(|panic| {
    let place = panic.location().map(ToString::to_string).unwrap_or_default();
    eprintln!("mako-agent: the code failed at {place}");
  }));
  Running::start(StateFile::new(folder), Updater::agent())
}
