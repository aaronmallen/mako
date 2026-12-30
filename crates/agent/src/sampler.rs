use std::{
  path::Path,
  sync::{Arc, Mutex},
  time::{Duration, Instant},
};

use mako_collector::Collector;
use mako_model::{Response, Snapshot};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Utf8Bytes;

use crate::{Error, ring_buffer::RingBuffer};

pub const INTERVAL: Duration = Duration::from_secs(1);

/// How many seconds lie between two readings while nobody is connected. No client can ask for a slower pace.
const SLOWEST: usize = 10;
const WEEK_OF_STEPS: usize = 7 * 24 * 60 * 6;

/// The newest message with a snapshot, for each pace: the first is for a reading each second, the last for one every
/// ten.
type Live = Arc<[watch::Sender<Option<Utf8Bytes>>; SLOWEST]>;

#[derive(Clone)]
pub struct Samples {
  pub(crate) history: Arc<Mutex<RingBuffer>>,
  live: Live,
}

impl Samples {
  /// Gives the snapshots at the pace that a client asked for. One that waits longer than a second between two gets the
  /// last one at once.
  pub fn subscribe(&self, interval_ms: Option<u64>) -> watch::Receiver<Option<Utf8Bytes>> {
    let seconds = interval_ms.map_or(1, |interval| (interval / 1000).clamp(1, SLOWEST as u64) as usize);
    let mut snapshots = self.live[seconds - 1].subscribe();
    if seconds > 1 && snapshots.borrow().is_some() {
      snapshots.mark_changed();
    }
    snapshots
  }
}

/// Reads this host from now on, and keeps its history in this folder.
pub fn start(folder: &Path) -> Result<Samples, Error> {
  let samples = Samples {
    history: Arc::new(Mutex::new(RingBuffer::open(
      folder.join("history.jsonl"),
      WEEK_OF_STEPS,
    ))),
    live: Arc::default(),
  };
  let mut collector = Collector::new(true).map_err(|error| Error::Sampler(error.to_string()))?;
  let (history, live) = (Arc::downgrade(&samples.history), samples.live.clone());
  std::thread::spawn(move || {
    // The system needs a moment before it can tell how busy the CPU is.
    std::thread::sleep(INTERVAL);
    let mut tick = 0;
    // The thread ends when nothing holds the samples any more.
    while let Some(history) = history.upgrade() {
      let started = Instant::now();
      sample(tick, &history, &live, || collector.snapshot());
      tick += 1;
      drop(history);
      std::thread::sleep(INTERVAL.saturating_sub(started.elapsed()));
    }
  });
  Ok(samples)
}

/// Reads the host in this second if a client wants it, or if it is time for the slowest pace.
fn sample(tick: usize, history: &Mutex<RingBuffer>, live: &Live, read: impl FnOnce() -> Snapshot) {
  let is_step = tick.is_multiple_of(SLOWEST);
  let due: Vec<_> = live
    .iter()
    .zip(1..)
    .filter(|(pace, seconds)| is_step || tick.is_multiple_of(*seconds) && pace.receiver_count() > 0)
    .map(|(pace, _)| pace)
    .collect();
  if due.is_empty() {
    return;
  }
  let snapshot = read();
  history.lock().unwrap().push(snapshot.reading());
  let message = Response::Snapshot {
    snapshot: Box::new(snapshot),
  };
  if let Ok(text) = serde_json::to_string(&message) {
    let text = Utf8Bytes::from(text);
    for pace in due {
      pace.send_replace(Some(text.clone()));
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod samples {
    use super::*;

    mod subscribe {
      use pretty_assertions::assert_eq;

      use super::*;

      /// A made-up host, where a test lets each second pass.
      struct Lab {
        _folder: tempfile::TempDir,
        samples: Samples,
        /// The seconds in which something read the host.
        seconds: Vec<usize>,
        tick: usize,
      }

      impl Lab {
        fn new() -> Self {
          let folder = tempfile::tempdir().unwrap();
          let history = RingBuffer::open(folder.path().join("history.jsonl"), 100);
          Self {
            _folder: folder,
            samples: Samples {
              history: Arc::new(Mutex::new(history)),
              live: Arc::default(),
            },
            seconds: Vec::new(),
            tick: 0,
          }
        }

        fn pass(&mut self, seconds: usize) {
          for _ in 0..seconds {
            let tick = self.tick;
            sample(tick, &self.samples.history, &self.samples.live, || {
              self.seconds.push(tick);
              Snapshot::default().with_at(tick as i64 * 1000)
            });
            self.tick += 1;
          }
        }
      }

      /// The second of the newest snapshot, if one came since the last time.
      fn heard(snapshots: &mut watch::Receiver<Option<Utf8Bytes>>) -> Option<i64> {
        if !snapshots.has_changed().unwrap() {
          return None;
        }
        let text = snapshots.borrow_and_update().clone().unwrap();
        match serde_json::from_str(&text).unwrap() {
          Response::Snapshot {
            snapshot,
          } => Some(snapshot.at() / 1000),
          other => panic!("{other:?}"),
        }
      }

      #[test]
      fn it_gives_a_slow_client_the_last_snapshot_at_once() {
        let mut lab = Lab::new();
        lab.pass(15);
        assert_eq!(heard(&mut lab.samples.subscribe(Some(10_000))), Some(10));
        assert_eq!(heard(&mut lab.samples.subscribe(None)), None);
      }

      #[test]
      fn it_keeps_the_steps_of_the_history_for_a_slow_client() {
        let mut lab = Lab::new();
        let _slow = lab.samples.subscribe(Some(10_000));
        lab.pass(41);
        let times: Vec<i64> = lab
          .samples
          .history
          .lock()
          .unwrap()
          .since(None)
          .iter()
          .map(mako_model::Reading::at)
          .collect();
        assert_eq!(times, [0, 10_000, 20_000, 30_000]);
      }

      #[test]
      fn it_reads_no_more_for_a_slow_client_than_for_nobody() {
        let mut lab = Lab::new();
        lab.pass(31);
        assert_eq!(lab.seconds, [0, 10, 20, 30]);
        let mut slow = lab.samples.subscribe(Some(10_000));
        heard(&mut slow);
        lab.pass(30);
        assert_eq!(lab.seconds, [0, 10, 20, 30, 40, 50, 60]);
        assert_eq!(heard(&mut slow), Some(60));
      }

      #[test]
      fn it_serves_a_fast_and_a_slow_client_at_once() {
        let mut lab = Lab::new();
        let (mut fast, mut slow) = (lab.samples.subscribe(None), lab.samples.subscribe(Some(10_000)));
        for second in 0..30 {
          lab.pass(1);
          assert_eq!(heard(&mut fast), Some(second));
          assert_eq!(heard(&mut slow), (second % 10 == 0).then_some(second));
        }
        drop(fast);
        lab.seconds.clear();
        lab.pass(10);
        assert_eq!(lab.seconds, [30]);
      }

      #[test]
      fn it_takes_a_pace_out_of_range_as_the_nearest() {
        for (interval, seconds) in [
          (Some(0), 1),
          (Some(999), 1),
          (None, 1),
          (Some(3000), 3),
          (Some(11_000), 10),
          (Some(u64::MAX), 10),
        ] {
          let mut lab = Lab::new();
          lab.pass(1);
          let _snapshots = lab.samples.subscribe(interval);
          lab.pass(10);
          assert_eq!(lab.seconds[1], seconds, "{interval:?}");
        }
      }
    }
  }
}
