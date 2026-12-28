//! What an approved Mako hears of the watcher.

use std::sync::{
  Arc,
  atomic::{AtomicU64, Ordering},
};

use mako_model::{Piece, PublicKey, WatcherReport};
use tokio::sync::watch;

use crate::approvals::Approvals;

/// The number of the last report of this agent, so that no two on a connection have the same.
static NUMBER: AtomicU64 = AtomicU64::new(0);

/// A Mako that looks at the watcher.
pub struct Viewer {
  approvals: Approvals,
  /// Whether the report is on its way.
  has_begun: bool,
  key: PublicKey,
  /// What is left of the report that goes out now.
  pieces: Box<dyn Iterator<Item = Piece> + Send>,
  reports: watch::Receiver<Arc<WatcherReport>>,
}

impl Viewer {
  /// `reports` has one waiting, and that one is all that goes out.
  pub fn new(approvals: &Approvals, key: PublicKey, reports: watch::Receiver<Arc<WatcherReport>>) -> Self {
    Self {
      approvals: approvals.clone(),
      has_begun: false,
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
      if self.has_begun {
        return None;
      }
      self.reports.changed().await.ok()?;
      self.has_begun = true;
      let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
      self.pieces = Box::new(Piece::cut(number, &self.reports.borrow_and_update()));
    }
  }
}
