use std::{
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, TryRecvError},
  },
  time::{Duration, Instant},
};

use mako_model::{Gpu, Snapshot};
use sysinfo::MINIMUM_CPU_UPDATE_INTERVAL;

use crate::{Collector, local};

/// How much too early a caller may come and still get a new reading, so that a small slip does not cost a whole step.
const EARLY: Duration = Duration::from_millis(20);
/// How long a thread may read before another takes its place. A program is ended before that, after `GPU_PATIENCE`.
const HANG: Duration = Duration::from_secs(32);

type Read<T> = Box<dyn FnMut(&AtomicBool) -> Option<T>>;

/// Reads what is too slow for `Quick`, on a thread for each of two groups, so that neither waits for the other: the GPUs,
/// and all that a full reading has beside them. No call waits for a reading.
pub struct Slower {
  gpus: Group<Vec<Gpu>>,
  slow: Group<Snapshot>,
}

impl Slower {
  /// The process list costs the most, so a caller that reads none can leave it out.
  pub fn new(has_processes: bool) -> Self {
    Self {
      gpus: Group::new(
        |gpus| {
          if gpus.is_empty() {
            local::NO_GPU_REST
          } else {
            Duration::ZERO
          }
        },
        || Box::new(local::read_gpus),
      ),
      slow: Group::new(|_| MINIMUM_CPU_UPDATE_INTERVAL, move || read_slow(has_processes)),
    }
  }

  /// The newest values, for `Quick::snapshot`. It starts the next reading of each group when the last one is done and
  /// began at least a `step` ago. Callers with different steps can share this: the shortest one sets the pace.
  pub fn newest(&mut self, step: Duration) -> (Option<Arc<Vec<Gpu>>>, Option<Arc<Snapshot>>) {
    let now = Instant::now();
    (self.gpus.newest(now, step), self.slow.newest(now, step))
  }

  /// Ends the threads and the program of a reading, and waits for neither. Call it when nobody needs a fast reading.
  pub fn rest(&mut self) {
    self.gpus.rest();
    self.slow.rest();
  }

  /// Begins with the values of the newest full reading, if there is one.
  pub fn start(&mut self, full: Option<&Snapshot>) {
    let now = Instant::now();
    let gpus = full.filter(|full| !full.gpus_pending());
    self.gpus.start(now, gpus.map(|full| full.gpus().clone()));
    self.slow.start(now, full.filter(|full| !full.tasks_pending()).cloned());
  }
}

/// Values that come from one thread at a time. A late one stays as it is until the next one comes.
struct Group<T> {
  /// When the last reading began.
  asked: Option<Instant>,
  /// Makes the reader of a thread, on that thread.
  make: Arc<dyn Fn() -> Read<T> + Send + Sync>,
  newest: Option<Arc<T>>,
  /// The least time between two readings after one with this value.
  pause: fn(&T) -> Duration,
  paused: Duration,
  resting: Arc<AtomicBool>,
  /// When the reading of `newest` began. An older one that comes later does not count.
  since: Option<Instant>,
  /// Never more than two, of which one hangs.
  workers: Vec<Worker<T>>,
}

impl<T: Send + 'static> Group<T> {
  fn new(pause: fn(&T) -> Duration, make: impl Fn() -> Read<T> + Send + Sync + 'static) -> Self {
    Self {
      asked: None,
      make: Arc::new(make),
      newest: None,
      pause,
      paused: Duration::ZERO,
      resting: Arc::default(),
      since: None,
      workers: Vec::new(),
    }
  }

  fn ask(&mut self, now: Instant) {
    self.resting.store(false, Ordering::Relaxed);
    self.asked = Some(now);
    let idle = self.workers.iter_mut().find(|worker| worker.began.is_none());
    if idle.is_some_and(|worker| worker.ask(now)) {
      return;
    }
    self.workers.retain(|worker| worker.began.is_some());
    let mut worker = Worker::start(self.make.clone(), self.resting.clone());
    worker.ask(now);
    self.workers.push(worker);
  }

  /// Takes what this thread has read, or nothing for a reading that failed.
  fn keep(&mut self, index: usize, read: Option<T>) {
    let Some(began) = self.workers[index].began.take() else {
      return;
    };
    if let Some(read) = read.filter(|_| self.since.is_none_or(|since| began >= since)) {
      self.paused = (self.pause)(&read);
      self.newest = Some(Arc::new(read));
      self.since = Some(began);
    }
  }

  fn newest(&mut self, now: Instant, step: Duration) -> Option<Arc<T>> {
    self.take();
    let step = step.max(self.paused);
    let is_due = self.asked.is_none_or(|asked| now + EARLY >= asked + step);
    let has_idle = self.workers.iter().any(|worker| worker.began.is_none());
    let all_hang = self
      .workers
      .iter()
      .all(|worker| worker.began.is_some_and(|began| now >= began + HANG));
    if is_due && (has_idle || all_hang && self.workers.len() < 2) {
      self.ask(now);
    }
    self.newest.clone()
  }

  fn rest(&mut self) {
    self.resting.store(true, Ordering::Relaxed);
    // One that still reads ends after that. It counts until then, so that no other start adds one more that hangs.
    self.workers.retain(|worker| worker.began.is_some());
    self.asked = None;
    self.newest = None;
    self.paused = Duration::ZERO;
  }

  fn start(&mut self, now: Instant, first: Option<T>) {
    self.newest = first.map(Arc::new);
    self.since = Some(now);
  }

  /// Takes what the threads have read since the last call.
  fn take(&mut self) {
    for index in 0..self.workers.len() {
      match self.workers[index].values.try_recv() {
        Err(TryRecvError::Empty) => {}
        Err(TryRecvError::Disconnected) => self.keep(index, None),
        Ok(read) => self.keep(index, read),
      }
    }
    // The one that took the place of another is no longer needed once both are free.
    if self.workers.iter().all(|worker| worker.began.is_none()) {
      self.workers.truncate(1);
    }
  }
}

impl<T> Drop for Group<T> {
  fn drop(&mut self) {
    self.resting.store(true, Ordering::Relaxed);
  }
}

struct Worker<T> {
  /// When its reading began, or nothing while it waits for the next call.
  began: Option<Instant>,
  /// The thread ends once this is gone.
  calls: mpsc::Sender<()>,
  /// Holds nothing for a reading that failed or was ended.
  values: mpsc::Receiver<Option<T>>,
}

impl<T: Send + 'static> Worker<T> {
  fn start(make: Arc<dyn Fn() -> Read<T> + Send + Sync>, resting: Arc<AtomicBool>) -> Self {
    let (calls, called) = mpsc::channel();
    let (sender, values) = mpsc::channel();
    std::thread::spawn(move || {
      let mut read = make();
      while called.recv().is_ok() {
        if sender.send(read(&resting)).is_err() || resting.load(Ordering::Relaxed) {
          return;
        }
      }
    });
    Self {
      began: None,
      calls,
      values,
    }
  }

  /// Returns whether its thread is still there.
  fn ask(&mut self, now: Instant) -> bool {
    let is_there = self.calls.send(()).is_ok();
    self.began = is_there.then_some(now);
    is_there
  }
}

/// Reads all but the GPUs. Two readings lie so far apart that `sysinfo` works out the CPU of each process anew.
fn read_slow(has_processes: bool) -> Read<Snapshot> {
  let mut last: Option<(Collector, Instant)> = None;
  Box::new(move |_| {
    let (mut collector, read) = match last.take() {
      Some(last) => last,
      None => (Collector::without_gpus(has_processes).ok()?, Instant::now()),
    };
    std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL.saturating_sub(read.elapsed()));
    let snapshot = collector.slow_snapshot();
    last = Some((collector, Instant::now()));
    Some(snapshot)
  })
}

#[cfg(any(test, feature = "stand-in"))]
impl Slower {
  /// One where the first reading of the GPUs, or that of the rest, never ends.
  pub fn that_hangs(gpus: bool, slow: bool) -> Self {
    let mut slower = Self::new(true);
    if gpus {
      slower.gpus.make = Arc::new(|| Box::new(hang));
    }
    if slow {
      slower.slow.make = Arc::new(|| Box::new(hang));
    }
    slower
  }
}

#[cfg(any(test, feature = "stand-in"))]
fn hang<T>(_: &AtomicBool) -> Option<T> {
  let (_sender, nothing) = mpsc::channel();
  nothing.recv().ok()
}

#[cfg(test)]
impl<T: Send + 'static> Group<T> {
  /// Waits for the reading that began at this time, and takes it.
  fn wait(&mut self, began: Instant) {
    let mut workers = self.workers.iter();
    let index = workers.position(|worker| worker.began == Some(began)).unwrap();
    // The limit only ends a test that hangs.
    let read = self.workers[index].values.recv_timeout(Duration::from_secs(120));
    self.keep(index, read.unwrap());
    self.take();
  }
}

#[cfg(test)]
impl Slower {
  /// Whether no reading was asked for since the last rest.
  pub(crate) fn is_resting(&self) -> bool {
    self.gpus.asked.is_none() && self.slow.asked.is_none()
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Mutex;

  use super::*;

  const STEP: Duration = Duration::from_millis(100);

  struct Reading {
    began: Instant,
    end: mpsc::Sender<Option<u32>>,
  }

  /// A group whose readings a test ends by hand.
  struct Lab {
    group: Group<u32>,
    now: Instant,
    /// One for each reading that began, in order.
    readings: mpsc::Receiver<mpsc::Sender<Option<u32>>>,
  }

  impl Lab {
    fn new() -> Self {
      let (sender, readings) = mpsc::channel();
      let sender = Mutex::new(sender);
      let make = move || -> Read<u32> {
        let sender = sender.lock().unwrap().clone();
        Box::new(move |_| {
          let (end, ended) = mpsc::channel();
          sender.send(end).ok()?;
          ended.recv().ok()?
        })
      };
      Self {
        group: Group::new(|value| Duration::from_secs(if *value == 0 { 60 } else { 0 }), make),
        now: Instant::now(),
        readings,
      }
    }

    /// The reading that began last.
    fn began(&self) -> Reading {
      Reading {
        began: self.group.asked.unwrap(),
        end: self.readings.recv_timeout(Duration::from_secs(120)).unwrap(),
      }
    }

    /// Ends a reading and waits until the group has heard of it, without a new call to its threads.
    fn end(&mut self, reading: &Reading, value: Option<u32>) {
      reading.end.send(value).unwrap();
      self.group.wait(reading.began);
    }

    /// Whether the last `pass` asked for a reading.
    fn has_asked(&self) -> bool {
      self.group.asked == Some(self.now)
    }

    fn pass(&mut self, time: Duration) -> Option<u32> {
      self.now += time;
      self.group.newest(self.now, STEP).map(|value| *value)
    }
  }

  mod group {
    use super::*;

    mod newest {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_asks_again_after_a_minute_when_it_found_none() {
        let mut lab = Lab::new();
        lab.pass(STEP);
        lab.end(&lab.began(), Some(0));
        assert_eq!(lab.pass(Duration::from_secs(59)), Some(0));
        assert!(!lab.has_asked());
        lab.pass(Duration::from_secs(1));
        lab.began();
      }

      #[test]
      fn it_gives_up_one_thread_that_hangs_and_never_a_second() {
        let mut lab = Lab::new();
        lab.pass(STEP);
        let first = lab.began();
        lab.pass(HANG - STEP);
        assert!(!lab.has_asked());
        lab.pass(STEP);
        let second = lab.began();
        lab.pass(HANG * 3);
        assert!(!lab.has_asked());
        // Either will do, and a value that is older than the newest one does not count.
        lab.end(&second, Some(2));
        assert_eq!(lab.pass(STEP), Some(2));
        let third = lab.began();
        lab.end(&first, Some(1));
        assert_eq!(lab.pass(Duration::ZERO), Some(2));
        lab.end(&third, Some(3));
        assert_eq!(lab.pass(Duration::ZERO), Some(3));
        assert_eq!(lab.group.workers.len(), 1);
      }

      #[test]
      fn it_keeps_a_late_value_and_reads_one_at_a_time() {
        let mut lab = Lab::new();
        assert_eq!(lab.pass(STEP), None);
        lab.end(&lab.began(), Some(7));
        assert_eq!(lab.pass(STEP), Some(7));
        let late = lab.began();
        for _ in 0..200 {
          assert_eq!(lab.pass(STEP), Some(7));
          assert!(!lab.has_asked());
        }
        // An ended reading is late too.
        lab.end(&late, None);
        assert_eq!(lab.pass(STEP), Some(7));
        lab.end(&lab.began(), Some(8));
        assert_eq!(lab.pass(STEP), Some(8));
      }
    }

    mod rest {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_counts_a_thread_that_hangs_also_after_the_next_start() {
        let mut lab = Lab::new();
        lab.pass(STEP);
        let _first = lab.began();
        lab.pass(HANG);
        let _second = lab.began();
        lab.group.rest();
        lab.group.start(lab.now, Some(5));
        assert_eq!(lab.pass(HANG), Some(5));
        assert!(!lab.has_asked());
      }

      #[test]
      fn it_ends_the_threads() {
        let mut lab = Lab::new();
        lab.pass(STEP);
        let reading = lab.began();
        lab.group.rest();
        reading.end.send(Some(1)).unwrap();
        let worker = &lab.group.workers[0];
        assert_eq!(worker.values.recv(), Ok(Some(1)));
        assert!(worker.values.recv().is_err());
        lab.group.start(lab.now, None);
        lab.pass(STEP);
        assert_eq!(lab.pass(STEP), None);
        lab.end(&lab.began(), Some(2));
        assert_eq!(lab.pass(STEP), Some(2));
      }
    }
  }

  mod slower {
    use super::*;

    mod newest {
      use mako_model::{Process, Tasks};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::Quick;

      /// Has the group read this value each time.
      fn answer<T: Clone + Send + Sync + 'static>(group: &mut Group<T>, value: T) {
        group.make = Arc::new(move || {
          let value = value.clone();
          Box::new(move |_| Some(value.clone()))
        });
      }

      fn block<T: Send + 'static>(group: &mut Group<T>) -> mpsc::Sender<()> {
        let (hold, held) = mpsc::channel::<()>();
        let held = Arc::new(Mutex::new(held));
        group.make = Arc::new(move || {
          let held = held.clone();
          Box::new(move |_| {
            let _ = held.lock().unwrap().recv();
            None
          })
        });
        hold
      }

      fn read(slower: &mut Slower) -> Snapshot {
        let (gpus, slow) = slower.newest(STEP);
        let quick = Quick::new(STEP)
          .unwrap()
          .snapshot(gpus.as_deref().cloned(), slow.as_deref());
        assert!(quick.memory().total() > 0);
        quick
      }

      #[test]
      fn it_gives_the_gpus_while_the_slow_group_hangs_from_the_start() {
        let mut slower = Slower::new(true);
        let _hold = block(&mut slower.slow);
        let gpus = vec![Gpu::new("card", 12.0)];
        answer(&mut slower.gpus, gpus.clone());
        assert!(read(&mut slower).tasks_pending());
        slower.gpus.wait(slower.gpus.asked.unwrap());
        let snapshot = read(&mut slower);
        assert!(snapshot.tasks_pending() && !snapshot.gpus_pending());
        assert_eq!(*snapshot.gpus(), gpus);
      }

      #[test]
      fn it_gives_the_slow_group_while_the_gpus_hang_from_the_start() {
        let mut slower = Slower::new(true);
        let _hold = block(&mut slower.gpus);
        let tasks = Tasks::Processes(vec![Process::new(1, "init", "root", 0.0, 9)]);
        answer(&mut slower.slow, Snapshot::default().with_tasks(tasks.clone()));
        assert!(read(&mut slower).gpus_pending());
        slower.slow.wait(slower.slow.asked.unwrap());
        let snapshot = read(&mut slower);
        assert!(snapshot.gpus_pending() && !snapshot.tasks_pending());
        assert_eq!(*snapshot.tasks(), tasks);
      }

      #[test]
      fn it_starts_with_a_full_reading() {
        let mut slower = Slower::new(true);
        let _holds = (block(&mut slower.gpus), block(&mut slower.slow));
        let full = Snapshot::default()
          .with_cpu_temperature(Some(45.0))
          .with_gpus(vec![Gpu::new("card", 12.0)]);
        slower.start(Some(&full));
        let (gpus, slow) = slower.newest(STEP);
        assert_eq!(gpus.as_deref(), Some(full.gpus()));
        assert_eq!(slow.as_deref(), Some(&full));
        slower.start(Some(&full.with_gpus_pending(true).with_tasks_pending(true)));
        assert_eq!(slower.newest(STEP), (None, None));
      }
    }
  }
}
