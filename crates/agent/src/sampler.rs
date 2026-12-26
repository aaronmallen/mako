use std::{
  path::Path,
  sync::{Arc, Mutex},
  time::{Duration, Instant},
};

use mako_collector::Collector;
use mako_model::Response;
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Utf8Bytes;

use crate::{Error, ring_buffer::RingBuffer};

pub const INTERVAL: Duration = Duration::from_secs(1);

const WEEK_OF_STEPS: usize = 7 * 24 * 60 * 6;

#[derive(Clone)]
pub struct Samples {
  pub(crate) history: Arc<Mutex<RingBuffer>>,
  pub(crate) live: broadcast::Sender<Utf8Bytes>,
  /// Why the last update failed, for Mako to show.
  pub(crate) update_error: Arc<Mutex<Option<String>>>,
}

/// Reads this host from now on, and keeps its history in this folder.
pub fn start(folder: &Path) -> Result<Samples, Error> {
  let samples = Samples {
    history: Arc::new(Mutex::new(RingBuffer::open(
      folder.join("history.jsonl"),
      WEEK_OF_STEPS,
    ))),
    live: broadcast::channel(4).0,
    update_error: Arc::default(),
  };
  let mut collector = Collector::new().map_err(|error| Error::Sampler(error.to_string()))?;
  let (history, live) = (Arc::downgrade(&samples.history), samples.live.clone());
  let update_error = samples.update_error.clone();
  std::thread::spawn(move || {
    let mut tick = 0_u64;
    // The thread ends when nothing holds the samples any more.
    while let Some(history) = history.upgrade() {
      tick += 1;
      let started = Instant::now();
      let watched = live.receiver_count() > 0;
      if watched || tick.is_multiple_of(10) {
        let snapshot = collector.snapshot();
        history.lock().unwrap().push(snapshot.reading());
        let message = Response::Snapshot {
          snapshot: Box::new(snapshot.with_update_error(update_error.lock().unwrap().clone())),
        };
        if watched && let Ok(text) = serde_json::to_string(&message) {
          let _ = live.send(text.into());
        }
      }
      drop(history);
      std::thread::sleep(INTERVAL.saturating_sub(started.elapsed()));
    }
  });
  Ok(samples)
}
