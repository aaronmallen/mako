//! The clock of a test that talks to a real server or program.

use std::{sync::mpsc, time::Duration};

use tokio::{task::spawn_blocking, time::timeout};

use crate::changes;

/// Ends a test that hangs. No result may depend on it.
pub const LONG: Duration = Duration::from_secs(120);

/// Holds the clock until it is gone.
pub type Stopped = mpsc::Sender<()>;

/// Keeps a paused clock where it is while nothing runs, so that none of Mako's own limits ends while a slow computer
/// works. Only the test moves it then. A test should start with a paused clock and move it by whole milliseconds, since
/// a wait that is over at once never ends between two of them.
#[must_use]
pub fn stop() -> Stopped {
  let (stopped, gone) = mpsc::channel();
  // The clock jumps to no limit while this runs. A test that hangs gets its limits back in the end.
  spawn_blocking(move || gone.recv_timeout(LONG));
  stopped
}

/// Waits until this is so for a stand-in, and looks again after each change.
pub async fn until(what: &str, is_so: impl FnMut() -> bool) {
  let result = timeout(LONG, changes::until(is_so)).await;
  assert!(result.is_ok(), "waited in vain for {what}");
}
