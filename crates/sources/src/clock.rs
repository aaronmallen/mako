//! The clock of a test that talks to a real server or program.

use std::time::{Duration, Instant};

use tokio::task::{JoinHandle, spawn_blocking, yield_now};

/// Ends a test that hangs. No result may depend on it.
pub const LONG: Duration = Duration::from_secs(120);

/// A clock that as good as stands still until this is gone, so that none of Mako's own limits ends while a slow computer
/// works. A test can still move it.
pub struct Stopped(JoinHandle<()>);

impl Drop for Stopped {
  fn drop(&mut self) {
    self.0.abort();
    tokio::time::resume();
  }
}

pub fn stop() -> Stopped {
  tokio::time::pause();
  // With nothing to run, the clock would jump to the next limit.
  Stopped(tokio::spawn(async {
    let start = Instant::now();
    let mut moved = start;
    while start.elapsed() < LONG {
      // A wait that is over at once ends only with the next millisecond of the clock.
      if moved.elapsed() > Duration::from_millis(20) {
        tokio::time::advance(Duration::from_millis(1)).await;
        moved = Instant::now();
      }
      yield_now().await;
    }
  }))
}

/// Waits until this is true, whether the clock runs or not.
pub async fn until(what: &str, is_true: impl Fn() -> bool) {
  let start = Instant::now();
  while !is_true() {
    assert!(start.elapsed() < LONG, "waited in vain for {what}");
    spawn_blocking(|| std::thread::sleep(Duration::from_millis(5)))
      .await
      .unwrap();
  }
}
