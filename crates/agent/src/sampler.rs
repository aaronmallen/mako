use std::{
  cell::Cell,
  collections::BTreeMap,
  path::Path,
  sync::{Arc, Mutex},
  time::{Duration, Instant},
};

use mako_collector::{Collector, Slower, read_fast};
use mako_model::Snapshot;
use serde::Serialize;
use tokio::sync::{oneshot, watch};
use tokio_tungstenite::tungstenite::Utf8Bytes;

use crate::{Error, ring_buffer::RingBuffer};

pub const INTERVAL: Duration = Duration::from_secs(1);
/// The shortest time between two readings that a client can ask for. Each time below `INTERVAL` is a multiple of it.
pub const SHORTEST: Duration = Duration::from_millis(100);

/// How many seconds lie between two readings while nobody is connected. No client can ask for a slower pace.
const SLOWEST: usize = 10;
const WEEK_OF_STEPS: usize = 7 * 24 * 60 * 6;

/// Reads the quick numbers at each time under a second that a client asked for, from a thread for each such time. All of
/// them share the threads for the rest.
struct Fast {
  follow: Box<Follow>,
  /// The newest full reading, for the first of the threads to begin with.
  full: Mutex<Option<Snapshot>>,
  /// A thread takes its own out when it ends. Whoever changes this locks it, so no client can get a thread that is about
  /// to end.
  readers: watch::Sender<Readers>,
  slower: Mutex<Slower>,
}

impl Fast {
  fn new(slower: Slower, follow: Box<Follow>) -> Self {
    Self {
      follow,
      full: Mutex::default(),
      readers: watch::Sender::default(),
      slower: Mutex::new(slower),
    }
  }

  fn end(&self, step: Duration, readers: &mut Readers) {
    readers.remove(&step);
    if readers.is_empty() {
      self.slower.lock().unwrap().rest();
    }
  }

  /// Sends a snapshot to all who asked for this time, or returns false when nobody does any more.
  fn give(&self, step: Duration, snapshot: &Snapshot) -> bool {
    let text = message(snapshot);
    let has_ended = self.readers.send_if_modified(|readers| match readers.get(&step) {
      Some(reader) if reader.receiver_count() > 0 => {
        reader.send_replace(text);
        false
      }
      _ => {
        self.end(step, readers);
        true
      }
    });
    !has_ended
  }

  fn subscribe(self: &Arc<Self>, step: Duration) -> Newest {
    let (sender, mut snapshots) = watch::channel(None);
    let is_new = self.readers.send_if_modified(|readers| {
      if let Some(reader) = readers.get(&step) {
        snapshots = reader.subscribe();
        return false;
      }
      if readers.is_empty() {
        let full = self.full.lock().unwrap();
        self.slower.lock().unwrap().start(full.as_ref());
      }
      readers.insert(step, sender);
      true
    });
    if !is_new {
      return snapshots;
    }
    let fast = self.clone();
    std::thread::spawn(move || {
      let result = (fast.follow)(step, &fast.slower, &mut |snapshot| fast.give(step, &snapshot));
      if let Err(error) = result {
        eprintln!("mako-agent: {}", Error::Sampler(error));
        // Its clients lose their connection, and can try again.
        fast.readers.send_modify(|readers| fast.end(step, readers));
      }
    });
    snapshots
  }
}

/// Gives a reading in each step until that returns false.
type Follow = dyn Fn(Duration, &Mutex<Slower>, &mut dyn FnMut(Snapshot) -> bool) -> Result<(), String> + Send + Sync;

/// The newest message with a snapshot, for each pace: the first is for a reading each second, the last for one every
/// ten.
type Live = Arc<[watch::Sender<Option<Utf8Bytes>>; SLOWEST]>;

type Newest = watch::Receiver<Option<Utf8Bytes>>;

type Readers = BTreeMap<Duration, watch::Sender<Option<Utf8Bytes>>>;

#[derive(Clone)]
pub struct Samples {
  fast: Arc<Fast>,
  pub(crate) history: Arc<RingBuffer>,
  live: Live,
}

impl Samples {
  /// Keeps the history in this folder.
  fn new(folder: &Path, fast: Fast) -> Self {
    Self {
      fast: Arc::new(fast),
      history: Arc::new(RingBuffer::open(folder.join("history.jsonl"), WEEK_OF_STEPS)),
      live: Arc::default(),
    }
  }

  /// Gives the snapshots at the pace that a client asked for. From a second up they are full readings, in whole seconds.
  /// Below that they are quick ones, in steps of `SHORTEST`.
  pub fn at_pace(&self, interval_ms: Option<u64>) -> Snapshots {
    Snapshots {
      before: None,
      now: self.newest(interval_ms),
    }
  }

  /// Reads the host in this second if a client wants a full reading, or if it is time for the slowest pace.
  pub(crate) fn sample(&self, tick: usize, read: impl FnOnce() -> Snapshot) {
    let is_step = tick.is_multiple_of(SLOWEST);
    let due: Vec<_> = self
      .live
      .iter()
      .zip(1..)
      .map(|(pace, seconds)| (pace, tick.is_multiple_of(seconds)))
      .filter(|(pace, is_due)| is_step || *is_due && pace.receiver_count() > 0)
      .collect();
    if due.is_empty() {
      return;
    }
    let snapshot = read();
    let step = self.history.push(snapshot.reading());
    let text = message(&snapshot);
    *self.fast.full.lock().unwrap() = Some(snapshot);
    if text.is_some() {
      for (pace, is_due) in due {
        // Each pace keeps the newest one for a client that comes later, and wakes its clients only at its own times.
        pace.send_if_modified(|newest| {
          newest.clone_from(&text);
          is_due
        });
      }
    }
    // shortcut: a disk that takes longer than a second holds up the next reading, give this a thread if that matters
    if let Some(step) = step {
      self.history.save(&step);
    }
  }

  /// Does what `at_pace` does for a client that has no snapshot yet. If it waits longer than a second between two, it
  /// gets the last one at once.
  pub fn subscribe(&self, interval_ms: Option<u64>) -> Snapshots {
    let mut snapshots = self.at_pace(interval_ms);
    if interval_ms.is_some_and(|interval| interval >= 2000) && snapshots.now.borrow().is_some() {
      snapshots.now.mark_changed();
    }
    snapshots
  }

  fn newest(&self, interval_ms: Option<u64>) -> Newest {
    let interval = interval_ms.map_or(INTERVAL, Duration::from_millis);
    if interval < INTERVAL {
      let steps = (interval.as_millis() / SHORTEST.as_millis()).max(1);
      return self.fast.subscribe(SHORTEST * steps as u32);
    }
    self.live[interval.as_secs().min(SLOWEST as u64) as usize - 1].subscribe()
  }

  /// Samples of a host that nobody reads until a test does.
  #[cfg(test)]
  pub fn still(folder: &Path) -> Self {
    Self::new(folder, Fast::new(Slower::new(false), Box::new(|_, _, _| Ok(()))))
  }

  /// The times under a second that something reads the host at, in milliseconds.
  #[cfg(test)]
  pub(crate) fn paces(&self) -> Vec<u128> {
    let readers = self.fast.readers.borrow();
    readers.keys().map(Duration::as_millis).collect()
  }

  /// Waits until these are the paces.
  #[cfg(test)]
  pub(crate) async fn until_paces(&self, paces: &[u128]) {
    let mut readers = self.fast.readers.subscribe();
    let are_so = |readers: &Readers| readers.keys().map(Duration::as_millis).eq(paces.iter().copied());
    drop(readers.wait_for(are_so).await.unwrap());
  }
}

/// The snapshots for one client. One that reads too slowly gets the newest, and the older ones are gone.
pub struct Snapshots {
  /// The ones at the pace from before a change. It gives one more, unless `now` is first, so that the change leaves no
  /// gap.
  before: Option<Newest>,
  now: Newest,
}

impl Snapshots {
  /// Goes on with those of another pace.
  pub fn change(&mut self, next: Self) {
    let next = next.now;
    if self.now.same_channel(&next) {
      return;
    }
    let old = std::mem::replace(&mut self.now, next);
    self.before = match self.before.take() {
      // Two changes in a row, with no snapshot in between.
      Some(before) if before.same_channel(&self.now) => {
        self.now = before;
        None
      }
      before => before.or(Some(old)),
    };
  }

  /// The next message with a snapshot. It gives nothing once no more can come.
  pub async fn next(&mut self) -> Option<Utf8Bytes> {
    loop {
      let before = async {
        match &mut self.before {
          None => std::future::pending().await,
          Some(before) => before.changed().await.map(|()| before.borrow().clone()),
        }
      };
      let text = tokio::select! {
        biased;
        // The new one goes first, since an old one that waits with it could be the later of the two.
        changed = self.now.changed() => {
          changed.ok()?;
          self.now.borrow_and_update().clone()
        }
        text = before => text.unwrap_or_default(),
      };
      self.before = None;
      if text.is_some() {
        return text;
      }
    }
  }
}

/// Reads this host from now on, and keeps its history in this folder. It does not wait for the first reading. If the
/// host cannot be read, the reason comes later.
pub fn start(folder: &Path) -> (Samples, oneshot::Receiver<Error>) {
  start_with(folder, Slower::new(true), || {
    let mut collector = Collector::new(true).map_err(|error| error.to_string())?;
    Ok(move || collector.snapshot())
  })
}

/// Does the same with these readers. The thread that reads makes its own.
pub fn start_with<R: FnMut() -> Snapshot>(
  folder: &Path,
  slower: Slower,
  make: impl FnOnce() -> Result<R, String> + Send + 'static,
) -> (Samples, oneshot::Receiver<Error>) {
  let follow = |step, slower: &_, give: &mut dyn FnMut(Snapshot) -> bool| {
    // It takes no lock here. `give` holds that of the readers when it lets `slower` rest.
    let is_over = Cell::new(false);
    read_fast(step, slower, || is_over.get(), |snapshot| is_over.set(!give(snapshot)))
      .map_err(|error| error.to_string())
  };
  let samples = Samples::new(folder, Fast::new(slower, Box::new(follow)));
  let (fast, history, live) = (
    samples.fast.clone(),
    Arc::downgrade(&samples.history),
    samples.live.clone(),
  );
  let (fail, failure) = oneshot::channel();
  std::thread::spawn(move || {
    let mut read = match make() {
      Ok(read) => read,
      Err(error) => {
        let _ = fail.send(Error::Sampler(error));
        return;
      }
    };
    // The system needs a moment before it can tell how busy the CPU is.
    std::thread::sleep(INTERVAL);
    let mut tick = 0;
    // The thread ends when nothing holds the samples any more.
    while let Some(history) = history.upgrade() {
      let started = Instant::now();
      let samples = Samples {
        fast: fast.clone(),
        history,
        live: live.clone(),
      };
      samples.sample(tick, &mut read);
      tick += 1;
      drop(samples);
      std::thread::sleep(INTERVAL.saturating_sub(started.elapsed()));
    }
  });
  (samples, failure)
}

/// The words of `Response::Snapshot`.
fn message(snapshot: &Snapshot) -> Option<Utf8Bytes> {
  #[derive(Serialize)]
  #[serde(rename_all = "snake_case", tag = "type")]
  enum Message<'a> {
    Snapshot { snapshot: &'a Snapshot },
  }

  let text = serde_json::to_string(&Message::Snapshot {
    snapshot,
  });
  text.ok().map(Utf8Bytes::from)
}

#[cfg(test)]
mod tests {
  use std::sync::Condvar;

  use futures_util::FutureExt;
  use mako_model::Response;

  use super::*;

  /// How long a test waits for a thread. Only a test that fails waits this long.
  const LIMIT: Duration = Duration::from_secs(60);

  /// The time of a made-up host, which only a test moves.
  #[derive(Default)]
  struct Clock {
    changed: Condvar,
    hands: Mutex<Hands>,
  }

  impl Clock {
    /// Gives a reading in each step, as `read_fast` does.
    fn follow(&self, step: Duration, give: &mut dyn FnMut(Snapshot) -> bool) {
      let id = std::thread::current().id();
      let mut hands = self.hands.lock().unwrap();
      let mut next = hands.now + step;
      loop {
        hands.waiting.insert(id, next);
        self.changed.notify_all();
        hands = self.changed.wait_while(hands, |hands| hands.now < next).unwrap();
        drop(hands);
        let goes_on = give(Snapshot::default().with_at(next.as_millis() as i64));
        hands = self.hands.lock().unwrap();
        if !goes_on {
          hands.waiting.remove(&id);
          self.changed.notify_all();
          return;
        }
        next += step;
      }
    }

    /// Waits until every reader waits for a time that is still to come.
    fn settle(&self, fast: &Fast) {
      let is_busy = |hands: &mut Hands| {
        hands.waiting.len() != fast.readers.borrow().len() || hands.waiting.values().any(|next| *next <= hands.now)
      };
      let hands = self.hands.lock().unwrap();
      let (_hands, waited) = self.changed.wait_timeout_while(hands, LIMIT, is_busy).unwrap();
      assert!(!waited.timed_out());
    }
  }

  #[derive(Default)]
  struct Hands {
    now: Duration,
    waiting: std::collections::HashMap<std::thread::ThreadId, Duration>,
  }

  /// A made-up host, where a test lets the time pass.
  struct Lab {
    clock: Arc<Clock>,
    folder: tempfile::TempDir,
    samples: Samples,
    /// The seconds in which something read all of the host.
    seconds: Vec<usize>,
  }

  impl Lab {
    fn new() -> Self {
      let folder = tempfile::tempdir().unwrap();
      let clock = Arc::new(Clock::default());
      let time = clock.clone();
      let fast = Fast::new(
        Slower::new(false),
        Box::new(move |step, _, give| {
          time.follow(step, give);
          Ok(())
        }),
      );
      Self {
        clock,
        samples: Samples::new(folder.path(), fast),
        folder,
        seconds: Vec::new(),
      }
    }

    fn now(&self) -> i64 {
      self.clock.hands.lock().unwrap().now.as_millis() as i64
    }

    /// The times under a second that something reads the host at.
    fn paces(&self) -> Vec<u128> {
      let readers = self.samples.fast.readers.borrow();
      readers.keys().map(Duration::as_millis).collect()
    }

    fn pass(&mut self, seconds: usize) {
      for _ in 0..seconds * 10 {
        self.step();
      }
    }

    /// Reads all of the host if a second begins now.
    fn read_full(&mut self) {
      let now = self.now();
      if now % 1000 == 0 {
        let tick = now as usize / 1000;
        self.samples.sample(tick, || {
          self.seconds.push(tick);
          Snapshot::default().with_at(now).with_cpu(tick as f64)
        });
      }
    }

    fn step(&mut self) {
      self.read_full();
      self.wait();
    }

    /// Lets the shortest time pass.
    fn wait(&self) {
      self.clock.settle(&self.samples.fast);
      self.clock.hands.lock().unwrap().now += SHORTEST;
      self.clock.changed.notify_all();
      self.clock.settle(&self.samples.fast);
    }
  }

  /// The time of the newest snapshot, if one came since the last call.
  fn heard(snapshots: &mut Snapshots) -> Option<i64> {
    let text = snapshots.next().now_or_never()?.unwrap();
    match serde_json::from_str(&text).unwrap() {
      Response::Snapshot {
        snapshot,
      } => Some(snapshot.at()),
      other => panic!("{other:?}"),
    }
  }

  mod samples {
    use super::*;

    mod subscribe {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_ends_a_reader_within_a_step_after_its_last_client() {
        let mut lab = Lab::new();
        let (mut first, second) = (lab.samples.subscribe(Some(300)), lab.samples.subscribe(Some(300)));
        assert_eq!(lab.paces(), [300]);
        drop(second);
        lab.pass(1);
        assert_eq!(lab.paces(), [300]);
        assert_eq!(heard(&mut first), Some(900));
        drop(first);
        for _ in 0..3 {
          lab.step();
        }
        assert!(lab.paces().is_empty());
        let mut late = lab.samples.subscribe(Some(300));
        lab.pass(1);
        assert_eq!(heard(&mut late), Some(2200));
      }

      #[test]
      fn it_gives_a_client_that_comes_just_as_the_last_one_leaves_its_readings() {
        let mut lab = Lab::new();
        let mut snapshots = lab.samples.subscribe(Some(100));
        for _ in 0..50 {
          drop(snapshots);
          // The reader wakes now, and finds either nobody or the new client.
          lab.clock.settle(&lab.samples.fast);
          lab.clock.hands.lock().unwrap().now += SHORTEST;
          lab.clock.changed.notify_all();
          snapshots = lab.samples.subscribe(Some(100));
          lab.clock.settle(&lab.samples.fast);
          lab.step();
          assert_eq!(heard(&mut snapshots), Some(lab.now()));
        }
      }

      #[test]
      fn it_gives_a_slow_client_no_reading_between_its_own_times() {
        for seconds in 1..=SLOWEST {
          let mut lab = Lab::new();
          let mut snapshots = lab.samples.subscribe(Some(seconds as u64 * 1000));
          for second in 0..61 {
            lab.pass(1);
            let is_due = second % seconds == 0;
            assert_eq!(
              heard(&mut snapshots),
              is_due.then_some(second as i64 * 1000),
              "{seconds}"
            );
          }
        }
      }

      #[test]
      fn it_gives_a_slow_client_the_last_snapshot_at_once() {
        let mut lab = Lab::new();
        lab.pass(15);
        assert_eq!(heard(&mut lab.samples.subscribe(Some(10_000))), Some(10_000));
        assert_eq!(heard(&mut lab.samples.subscribe(None)), None);
      }

      #[test]
      fn it_gives_each_client_readings_at_its_own_time() {
        for (one, other) in [(200, 300), (700, 900)] {
          for leaves in [false, true] {
            let mut lab = Lab::new();
            let mut first = Some(lab.samples.subscribe(Some(one)));
            let mut second = lab.samples.subscribe(Some(other));
            let (mut of_first, mut of_second) = (Vec::new(), Vec::new());
            let times = |step: u64, until: i64| -> Vec<i64> {
              (1..).map(|n| n * step as i64).take_while(|at| *at <= until).collect()
            };
            for _ in 0..126 {
              lab.step();
              of_first.extend(first.as_mut().and_then(heard));
              of_second.extend(heard(&mut second));
            }
            assert_eq!(of_first, times(one, 12_600));
            if leaves {
              first = None;
            } else {
              let next = lab.samples.at_pace(Some(500));
              first.as_mut().unwrap().change(next);
            }
            for _ in 0..126 {
              lab.step();
              first.as_mut().and_then(heard);
              of_second.extend(heard(&mut second));
            }
            assert_eq!(of_second, times(other, 25_200));
            drop(first);
          }
        }
      }

      #[test]
      fn it_keeps_nothing_old_for_a_client_that_reads_too_slowly() {
        let mut lab = Lab::new();
        let mut snapshots = lab.samples.subscribe(Some(100));
        lab.pass(5);
        assert_eq!(heard(&mut snapshots), Some(5000));
        assert_eq!(heard(&mut snapshots), None);
      }

      #[test]
      fn it_keeps_the_full_readings_as_they_are_beside_a_fast_client() {
        let run = |has_fast: bool| {
          let mut lab = Lab::new();
          let _fast = has_fast.then(|| (lab.samples.subscribe(Some(100)), lab.samples.subscribe(Some(700))));
          let mut watcher = lab.samples.subscribe(Some(10_000));
          let mut texts = Vec::new();
          for second in 0..61 {
            let mut usual = (second < 30).then(|| lab.samples.subscribe(None));
            lab.pass(1);
            texts.extend(usual.as_mut().and_then(|usual| usual.next().now_or_never()));
            texts.extend(watcher.next().now_or_never());
          }
          let history = std::fs::read_to_string(lab.folder.path().join("history.jsonl")).unwrap();
          (lab.seconds.clone(), texts, history)
        };
        let (alone, beside) = (run(false), run(true));
        assert_eq!(alone, beside);
        assert_eq!(alone.2.lines().count(), 6);
      }

      #[test]
      fn it_keeps_the_steps_of_the_history_for_a_slow_client() {
        let mut lab = Lab::new();
        let _slow = lab.samples.subscribe(Some(10_000));
        lab.pass(41);
        let times: Vec<i64> = lab
          .samples
          .history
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
        assert_eq!(heard(&mut slow), Some(60_000));
      }

      #[test]
      fn it_serves_a_fast_and_a_slow_client_at_once() {
        let mut lab = Lab::new();
        let (mut fast, mut slow) = (lab.samples.subscribe(None), lab.samples.subscribe(Some(10_000)));
        for second in 0..30 {
          lab.pass(1);
          assert_eq!(heard(&mut fast), Some(second * 1000));
          assert_eq!(heard(&mut slow), (second % 10 == 0).then_some(second * 1000));
        }
        drop(fast);
        lab.seconds.clear();
        lab.pass(10);
        assert_eq!(lab.seconds, [30]);
      }

      #[test]
      fn it_takes_a_pace_out_of_range_as_the_nearest() {
        for (interval, step) in [
          (Some(0), 100),
          (Some(99), 100),
          (Some(250), 200),
          (Some(999), 900),
          (Some(1000), 1000),
          (Some(1999), 1000),
          (None, 1000),
          (Some(3000), 3000),
          (Some(11_000), 10_000),
          (Some(u64::MAX), 10_000),
        ] {
          let mut lab = Lab::new();
          let mut snapshots = lab.samples.subscribe(interval);
          let mut times = Vec::new();
          for _ in 0..210 {
            lab.step();
            times.extend(heard(&mut snapshots));
          }
          assert_eq!(times[1] - times[0], step, "{interval:?}");
        }
      }
    }
  }

  mod snapshots {
    use super::*;

    mod change {
      use pretty_assertions::assert_eq;

      use super::*;

      const PACES: [u64; 6] = [100, 300, 900, 1000, 2000, 10_000];

      #[test]
      fn it_goes_back_to_a_pace_with_nothing_twice() {
        let mut lab = Lab::new();
        let mut snapshots = lab.samples.subscribe(Some(100));
        lab.pass(1);
        heard(&mut snapshots);
        for pace in [500, 100, 100] {
          snapshots.change(lab.samples.at_pace(Some(pace)));
        }
        for _ in 0..20 {
          lab.step();
          assert_eq!(heard(&mut snapshots), Some(lab.now()));
          assert_eq!(heard(&mut snapshots), None);
        }
        assert_eq!(lab.paces(), [100]);
      }

      #[test]
      fn it_leaves_no_gap_over_the_longer_of_the_two() {
        for before in PACES {
          for after in PACES {
            // At another moment of the old and the new step each time.
            for steps in [207, 214, 220] {
              let mut lab = Lab::new();
              let mut snapshots = lab.samples.subscribe(Some(before));
              let mut times = Vec::new();
              for step in 0..steps + 250 {
                if step == steps {
                  snapshots.change(lab.samples.at_pace(Some(after)));
                }
                lab.read_full();
                times.extend(heard(&mut snapshots));
                lab.wait();
                times.extend(heard(&mut snapshots));
              }
              for pair in times.windows(2) {
                let gap = pair[1] - pair[0];
                assert!(
                  (0..=before.max(after) as i64).contains(&gap),
                  "{before} {after}: {pair:?}"
                );
              }
              let last = &times[times.len() - 2..];
              assert_eq!(last[1] - last[0], after as i64);
              let fast: Vec<u128> = (after < 1000).then_some(after.into()).into_iter().collect();
              assert_eq!(lab.paces(), fast);
            }
          }
        }
      }
    }
  }
}
