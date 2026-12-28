//! The job of a watcher, which looks after other hosts and sends alerts. It is off unless somebody turns it on at this
//! host.

use std::{
  future::{Future, ready},
  path::Path,
  pin::Pin,
  sync::Arc,
};

use log::{LevelFilter, Log, Metadata, Record};
use mako_model::{ChangeId, ChangeResult, Fate, Instruction, WatcherReport};
use mako_updater::Updater;
use mako_watcher::{Handle, MayAsk, Running, StateFile};
use tokio::sync::watch;

/// What an approved Mako can reach of the watcher at this host.
#[derive(Clone)]
pub enum Job {
  /// Somebody turned it on, and another agent holds the state folder.
  NoFolder,
  Off(StateFile),
  On(Handle),
  /// Says what a test tells it.
  #[cfg(test)]
  Told(watch::Sender<Arc<WatcherReport>>),
}

impl Job {
  /// Asks for a change. The result is nothing when `may_ask` said no right before the change was saved.
  pub fn change(
    &self,
    change: ChangeId,
    instruction: Instruction,
    may_ask: MayAsk,
  ) -> Pin<Box<dyn Future<Output = Option<ChangeResult>> + Send>> {
    match self {
      Self::On(handle) => Box::pin(handle.change(change, instruction, may_ask)),
      _ => Box::pin(ready(Some(ChangeResult::NotRunning))),
    }
  }

  /// Asks what became of a change.
  pub fn fate(&self, change: ChangeId) -> Pin<Box<dyn Future<Output = Fate> + Send>> {
    match self {
      Self::On(handle) => Box::pin(handle.fate(change)),
      _ => Box::pin(ready(Fate::NotRunning)),
    }
  }

  /// Hears how the watcher does. The first report waits already or comes at once.
  pub fn follow(&self) -> watch::Receiver<Arc<WatcherReport>> {
    let report = match self {
      Self::NoFolder => WatcherReport::NoFolder,
      Self::Off(file) => WatcherReport::Off {
        has_setup: file.is_there(),
      },
      Self::On(handle) => return handle.follow(),
      #[cfg(test)]
      Self::Told(reports) => {
        let mut reports = reports.subscribe();
        reports.mark_changed();
        return reports;
      }
    };
    let mut reports = watch::Sender::new(Arc::new(report)).subscribe();
    reports.mark_changed();
    reports
  }
}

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
