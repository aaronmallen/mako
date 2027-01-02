use std::{
  sync::{
    Arc, Mutex, PoisonError,
    mpsc::{RecvTimeoutError, Sender, channel},
  },
  time::Duration,
};

use mako_collector::{Collector, Slower, inventory, read_fast};
use mako_model::{Inventory, Latency, Snapshot};
use tokio::{
  pin,
  sync::{mpsc, oneshot},
};

use crate::{
  Error, Event,
  pace::Pace,
  source::{Looks, Reporter},
};

const INTERVAL: Duration = Duration::from_secs(1);

/// What the thread of `Full` does next.
enum Call {
  /// It starts with the newest reading of those that read meanwhile, if there is one.
  GoOn(Option<Box<Snapshot>>),
  Rest,
}

/// The thread that reads all of this computer each second. It rests while others read it faster.
struct Full {
  calls: Sender<Call>,
  readings: Readings,
}

impl Full {
  fn start(make: impl FnOnce() -> Result<Collector, String> + Send + 'static) -> Self {
    let (calls, called) = channel();
    let (sender, readings) = mpsc::channel(1);
    std::thread::spawn(move || {
      let mut collector = match make() {
        Ok(collector) => collector,
        Err(error) => {
          let _ = sender.blocking_send(Err(Error::Local(error)));
          return;
        }
      };
      loop {
        let mut call = called.recv_timeout(INTERVAL);
        while let Ok(Call::Rest) = call {
          call = called.recv().map_err(|_| RecvTimeoutError::Disconnected);
        }
        match call {
          Ok(Call::GoOn(Some(newest))) => collector.resume(&newest),
          Ok(Call::GoOn(None)) => {}
          Err(RecvTimeoutError::Timeout) if sender.blocking_send(Ok(collector.snapshot())).is_ok() => {}
          _ => return,
        }
      }
    });
    Self {
      calls,
      readings,
    }
  }
}

/// Reads this computer at any pace. Below a second the quick numbers come by themselves, so that nothing slow holds them
/// up. Each thread ends by itself once nobody listens, so none of this waits for one.
struct Readers {
  fast: Option<Readings>,
  full: Option<Full>,
  make: fn(bool) -> Result<Collector, String>,
  /// What the next reader starts with. A watcher keeps none, since nothing changes its pace.
  newest: Option<Snapshot>,
  slower: Arc<Mutex<Slower>>,
  /// A watcher gets no processes, since no alert reads them.
  with_processes: bool,
}

impl Readers {
  fn new(with_processes: bool, step: Option<Duration>) -> Self {
    let mut readers = Self {
      fast: None,
      full: None,
      make: |with_processes| Collector::new(with_processes).map_err(|error| error.to_string()),
      newest: None,
      slower: Arc::new(Mutex::new(Slower::new(with_processes))),
      with_processes,
    };
    readers.follow(step);
    readers
  }

  /// Reads once in each `step` from now on, or once a second without one.
  fn follow(&mut self, step: Option<Duration>) {
    // The thread behind it hears that nobody listens.
    let was_fast = self.fast.take().is_some();
    let mut slower = self.slower.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(step) = step {
      if !was_fast {
        if let Some(full) = &self.full {
          let _ = full.calls.send(Call::Rest);
        }
        slower.start(self.newest.as_ref());
      }
      self.fast = Some(start_fast(step, self.slower.clone()));
      return;
    }
    if was_fast {
      slower.rest();
    }
    let (make, with_processes) = (self.make, self.with_processes);
    let full = self
      .full
      .get_or_insert_with(|| Full::start(move || make(with_processes)));
    if was_fast {
      // One that came while the others read is old.
      while full.readings.try_recv().is_ok() {}
      let _ = full.calls.send(Call::GoOn(self.newest.clone().map(Box::new)));
    }
  }

  async fn next(&mut self) -> Result<Snapshot, Error> {
    let readings = match (&mut self.fast, &mut self.full) {
      (Some(fast), _) => fast,
      (None, Some(full)) => &mut full.readings,
      (None, None) => return Err(Error::Closed),
    };
    let snapshot = readings.recv().await.ok_or(Error::Closed)??;
    if self.with_processes {
      self.newest = Some(snapshot.clone());
    }
    Ok(snapshot)
  }
}

impl Drop for Readers {
  fn drop(&mut self) {
    self.fast = None;
    self.slower.lock().unwrap_or_else(PoisonError::into_inner).rest();
  }
}

type Readings = mpsc::Receiver<Result<Snapshot, Error>>;

/// Reads the computer Mako runs on.
pub async fn run(pace: &mut Pace, reporter: &mut Reporter) -> Result<(), Error> {
  let mut readers = Readers::new(!reporter.is_watcher(), pace.fast());
  read(&mut readers, pace, reporter).await
}

/// Looks at this computer when that is due, from a thread, so that Mako can quit in the middle.
async fn look(looks: Looks) -> Result<Inventory, String> {
  looks.due().await;
  let (sender, receiver) = oneshot::channel();
  std::thread::spawn(move || {
    let _ = sender.send(inventory::read());
  });
  let result = receiver.await.map_err(|_| "the look broke off")?;
  result.map_err(|error| error.to_string())
}

async fn read(readers: &mut Readers, pace: &mut Pace, reporter: &mut Reporter) -> Result<(), Error> {
  let mut connected = false;
  let next = look(reporter.looks());
  pin!(next);
  loop {
    tokio::select! {
      () = pace.changed() => readers.follow(pace.fast()),
      snapshot = readers.next() => {
        let snapshot = snapshot?;
        if !connected {
          reporter.send(Event::Connected("read directly · no agent".into())).await;
          connected = true;
        }
        reporter.send(Event::Snapshot(Box::new(snapshot.with_latency(Latency::Local).with_clean_names()))).await;
      }
      result = &mut next, if connected => {
        reporter.look(result.map(Inventory::with_clean_names)).await;
        next.set(look(reporter.looks()));
      }
    }
  }
}

/// Reads this computer once in each `step`, until nobody listens.
fn send_fast(step: Duration, slower: &Mutex<Slower>, sender: &mpsc::Sender<Result<Snapshot, Error>>) {
  let give = |snapshot| drop(sender.blocking_send(Ok(snapshot)));
  if let Err(error) = read_fast(step, slower, || sender.is_closed(), give) {
    let _ = sender.blocking_send(Err(Error::Local(error.to_string())));
  }
}

/// Starts the thread that reads this computer once in each `step`.
fn start_fast(step: Duration, slower: Arc<Mutex<Slower>>) -> Readings {
  let (sender, readings) = mpsc::channel(1);
  std::thread::spawn(move || send_fast(step, &slower, &sender));
  readings
}

#[cfg(test)]
mod tests {
  use mako_model::{SourceType, Target, Tasks};
  use tokio::time::timeout;

  use super::*;
  use crate::{MOST_EVENTS, Source, clock::LONG};

  const FAST: Option<Duration> = Some(Duration::from_millis(100));

  mod readers {
    use super::*;

    mod follow {
      use futures_util::FutureExt;

      use super::*;

      async fn next(readers: &mut Readers) -> Snapshot {
        timeout(LONG, readers.next()).await.unwrap().unwrap()
      }

      #[tokio::test]
      async fn it_goes_back_to_the_full_reading() {
        let mut readers = Readers::new(true, FAST);
        while next(&mut readers).await.tasks_pending() {}
        assert!(readers.full.is_none());
        readers.follow(None);
        let full = next(&mut readers).await;
        assert!(!full.gpus_pending() && !full.tasks_pending());
        assert!(readers.fast.is_none());
        // It reads once a second again. Two may be there already, so their own times count.
        let (first, second) = (next(&mut readers).await, next(&mut readers).await);
        assert!(second.at() - first.at() > 900, "{} {}", first.at(), second.at());
      }

      #[tokio::test]
      async fn it_starts_the_fast_ones_with_the_values_of_the_full_reading() {
        let mut readers = Readers::new(true, None);
        let full = next(&mut readers).await;
        assert!(matches!(full.tasks(), Tasks::Processes(processes) if !processes.is_empty()));
        readers.follow(FAST);
        let mut before = full;
        for _ in 0..20 {
          let fast = next(&mut readers).await;
          assert!(!fast.gpus_pending() && !fast.tasks_pending());
          assert!(fast.at() >= before.at());
          before = fast;
        }
      }

      #[tokio::test]
      async fn it_waits_for_no_full_reading_that_hangs() {
        /// Holds the full reading until the test is done with it, also when the test fails.
        static HOLD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _hold = HOLD.lock().await;
        let mut readers = Readers::new(true, FAST);
        readers.make = |_| {
          drop(HOLD.blocking_lock());
          Err("it hung".into())
        };
        next(&mut readers).await;
        readers.follow(None);
        assert!(readers.next().now_or_never().is_none());
        readers.follow(FAST);
        next(&mut readers).await;
      }
    }

    mod next {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_keeps_a_copy_only_where_the_pace_can_change() {
        for with_processes in [false, true] {
          let mut readers = Readers::new(with_processes, None);
          timeout(LONG, readers.next()).await.unwrap().unwrap();
          assert_eq!(readers.newest.is_some(), with_processes);
        }
      }
    }
  }

  mod run {
    use pretty_assertions::assert_eq;
    use tokio::sync::watch;

    use super::*;

    #[tokio::test]
    async fn it_changes_its_pace_without_a_new_connection() {
      static HOLD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
      static STARTED: tokio::sync::Notify = tokio::sync::Notify::const_new();
      let hold = HOLD.lock().await;
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let (wish, pace) = watch::channel(FAST);
      let mut readers = Readers::new(true, FAST);
      // Says that the full reading starts, which then hangs and fails.
      readers.make = |_| {
        STARTED.notify_one();
        drop(HOLD.blocking_lock());
        Err("it hung".into())
      };
      let task = tokio::spawn(async move {
        read(
          &mut readers,
          &mut Pace::new(Some(pace)),
          &mut Reporter::new(sender, None),
        )
        .await
      });
      let first = timeout(LONG, receiver.recv()).await.unwrap();
      assert!(matches!(first, Some(Event::Connected(_))), "{first:?}");
      let second = timeout(LONG, receiver.recv()).await.unwrap();
      assert!(matches!(second, Some(Event::Snapshot(_))), "{second:?}");
      wish.send_replace(None);
      timeout(LONG, STARTED.notified()).await.unwrap();
      // The fast reader is gone now, and the full one hangs. So only what came before is left.
      while let Ok(event) = receiver.try_recv() {
        assert!(matches!(event, Event::Snapshot(_)), "{event:?}");
      }
      wish.send_replace(FAST);
      assert!(matches!(
        timeout(LONG, receiver.recv()).await,
        Ok(Some(Event::Snapshot(_)))
      ));
      wish.send_replace(None);
      drop(hold);
      // Only the full reading ends this.
      timeout(LONG, task).await.unwrap().unwrap().unwrap_err();
    }

    #[tokio::test]
    async fn it_reads_the_computer_it_runs_on() {
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let source = Source::new(Target::new("desk", "", SourceType::Local));
      let task = tokio::spawn(source.run(sender));
      let mut next = async || timeout(LONG, receiver.recv()).await.unwrap().unwrap();
      assert!(matches!(next().await, Event::Connected(detail) if detail == "read directly · no agent"));
      let Event::Snapshot(snapshot) = next().await else {
        panic!("no snapshot");
      };
      assert_eq!(snapshot.latency(), Latency::Local);
      assert!(snapshot.core_count() > 0 && snapshot.memory().total() > 0);
      task.abort();
    }
  }

  mod send_fast {
    use super::*;

    #[tokio::test]
    async fn it_ends_once_nobody_listens() {
      let ((sender, mut readings), (end, ended)) = (mpsc::channel(1), oneshot::channel());
      std::thread::spawn(move || {
        super::super::send_fast(FAST.unwrap(), &Mutex::new(Slower::new(false)), &sender);
        end.send(())
      });
      timeout(LONG, readings.recv()).await.unwrap().unwrap().unwrap();
      drop(readings);
      timeout(LONG, ended).await.unwrap().unwrap();
    }
  }
}
