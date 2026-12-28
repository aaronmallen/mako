//! What an approved Mako hears of the watcher.

use std::{
  sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
  },
  time::Duration,
};

use mako_model::{Piece, PublicKey, WatcherReport};
use tokio::{
  sync::watch,
  time::{Instant, sleep_until},
};

use crate::approvals::Approvals;

/// The number of the last report of this agent, so that no two on a connection have the same.
static NUMBER: AtomicU64 = AtomicU64::new(0);
/// The shortest time between two reports.
const PAUSE: Duration = Duration::from_secs(1);

/// A Mako that looks at the watcher. It hears of the newest state, and not of each one that came and went while it was
/// still reading.
pub struct Viewer {
  approvals: Approvals,
  /// When the next report may go out, or nothing before the first one.
  due: Option<Instant>,
  follows: bool,
  key: PublicKey,
  /// What is left of the report that goes out now.
  pieces: Box<dyn Iterator<Item = Piece> + Send>,
  reports: watch::Receiver<Arc<WatcherReport>>,
}

impl Viewer {
  /// `reports` has the first one waiting. Without `follows`, that one is all that goes out.
  pub fn new(
    approvals: &Approvals,
    key: PublicKey,
    follows: bool,
    reports: watch::Receiver<Arc<WatcherReport>>,
  ) -> Self {
    Self {
      approvals: approvals.clone(),
      due: None,
      follows,
      key,
      pieces: Box::new(std::iter::empty()),
      reports,
    }
  }

  /// Waits for the next piece to send, or gives nothing once no more will come. Send it before you do anything else.
  /// It is safe to drop this and call it again.
  ///
  /// It looks at the list of approvals for each piece, so the rest of a report goes nowhere once somebody took the
  /// approval back.
  pub async fn next(&mut self) -> Option<Piece> {
    loop {
      if let Some(piece) = self.pieces.next() {
        return self.approvals.approved(&self.key).map(|_| piece);
      }
      if let Some(due) = self.due {
        if !self.follows {
          return None;
        }
        sleep_until(due).await;
      }
      self.reports.changed().await.ok()?;
      self.due = Some(Instant::now() + PAUSE);
      let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
      self.pieces = Box::new(Piece::cut(number, &self.reports.borrow_and_update()));
    }
  }
}
