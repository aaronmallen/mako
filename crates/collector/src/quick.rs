use std::{
  collections::HashSet,
  ffi::OsStr,
  path::Path,
  sync::{
    Arc, Mutex, PoisonError,
    mpsc::{self, RecvTimeoutError},
  },
  time::{Duration, Instant},
};

use mako_model::{Gpu, Snapshot};
use sysinfo::{
  CpuRefreshKind, Disk, DiskRefreshKind, Disks, MINIMUM_CPU_UPDATE_INTERVAL, MemoryRefreshKind, Networks, System,
};

use crate::{local, with_slow};

/// The time between two looks for disks that came or went.
const DISK_REST: Duration = Duration::from_secs(10);
/// The same when another reader was looking.
const DISK_RETRY: Duration = Duration::from_secs(1);

/// Held while a thread lists the disks. When a disk hangs, no more than one thread hangs with it.
static LISTING: Mutex<()> = Mutex::new(());

/// A thread that lists the disks now and then. To list them touches each, and one can hang.
struct Lists<T> {
  /// Holds nothing once a reading has taken it.
  newest: Arc<Mutex<Option<T>>>,
  /// The thread ends once this is gone.
  _use: mpsc::Sender<()>,
}

impl<T: Send + 'static> Lists<T> {
  fn start(rest: Duration, list: impl Fn() -> Option<T> + Send + 'static) -> Self {
    let newest = Arc::new(Mutex::new(None));
    let (in_use, uses) = mpsc::channel::<()>();
    let shared = newest.clone();
    std::thread::spawn(move || {
      loop {
        // No lock is held here.
        let found = list();
        let rest = if found.is_some() { rest } else { DISK_RETRY };
        if found.is_some() {
          *shared.lock().unwrap_or_else(PoisonError::into_inner) = found;
        }
        if uses.recv_timeout(rest) != Err(RecvTimeoutError::Timeout) {
          return;
        }
      }
    });
    Self {
      newest,
      _use: in_use,
    }
  }

  /// The last list that came since the last call.
  fn take(&self) -> Option<T> {
    self.newest.lock().unwrap_or_else(PoisonError::into_inner).take()
  }
}

/// What `Drive` asks of a disk.
trait Counted {
  /// The bytes read and written up to now, which it asks the system for.
  fn count(&mut self) -> (u64, u64);
  /// The same without asking again.
  fn counted(&self) -> (u64, u64);
  /// Its name and where it is mounted.
  fn place(&self) -> (&OsStr, &Path);
}

impl Counted for Disk {
  fn count(&mut self) -> (u64, u64) {
    self.refresh_specifics(DiskRefreshKind::nothing().with_io_usage());
    self.counted()
  }

  fn counted(&self) -> (u64, u64) {
    let usage = self.usage();
    (usage.total_read_bytes, usage.total_written_bytes)
  }

  fn place(&self) -> (&OsStr, &Path) {
    (self.name(), self.mount_point())
  }
}

/// A disk and the bytes that it had read and written at the last reading.
struct Drive<D> {
  disk: D,
  read: u64,
  written: u64,
}

impl<D: Counted> Drive<D> {
  /// The disks of a new list. One that was there before goes on from its last reading.
  fn follow(old: Vec<Self>, list: Vec<D>) -> Vec<Self> {
    let mut seen = HashSet::new();
    list
      .into_iter()
      .filter(|disk| seen.insert(disk.place().0.to_owned()))
      // The system counts nothing for a disk such as a ZFS dataset, and each one costs a read.
      .filter(|disk| disk.counted() != (0, 0))
      .map(|disk| {
        let before = old.iter().find(|old| old.disk.place() == disk.place());
        let mut drive = Self {
          disk,
          read: 0,
          written: 0,
        };
        match before {
          None => {
            drive.moved();
          }
          Some(before) => (drive.read, drive.written) = (before.read, before.written),
        }
        drive
      })
      .collect()
  }

  /// The bytes read and written since the last call.
  fn moved(&mut self) -> (u64, u64) {
    let (read, written) = self.disk.count();
    let moved = (read.saturating_sub(self.read), written.saturating_sub(self.written));
    (self.read, self.written) = (read, written);
    moved
  }
}

/// The time of the last reading.
struct Lap(Instant);

impl Lap {
  /// The seconds since the last reading.
  fn take(&mut self, now: Instant) -> f64 {
    let elapsed = now.saturating_duration_since(self.0).as_secs_f64().max(0.001);
    self.0 = now;
    elapsed
  }
}

/// Reads the numbers that the system has at hand. It starts no program, and leaves all that touches a mounted disk to a
/// thread that it does not wait for.
pub struct Quick {
  /// Absent until the first list of the disks has come.
  drives: Option<Vec<Drive<Disk>>>,
  lap: Lap,
  lists: Lists<Vec<Disk>>,
  networks: Networks,
  systems: Vec<System>,
  turns: Turns,
}

impl Quick {
  /// Makes a reader for one reading in each `step`.
  pub fn new(step: Duration) -> Result<Self, sysinfo::Error> {
    Self::with_list(step, list_disks)
  }

  fn with_list(step: Duration, list: impl Fn() -> Option<Vec<Disk>> + Send + 'static) -> Result<Self, sysinfo::Error> {
    let turns = Turns::new(step, Instant::now());
    let mut systems = Vec::with_capacity(turns.used.len());
    for _ in &turns.used {
      let mut system = System::new()?;
      system.refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage());
      systems.push(system);
    }
    // `sysinfo` counts from the refresh of each.
    let turns = Turns::new(step, Instant::now());
    let networks = Networks::new_with_refreshed_list()?;
    Ok(Self {
      drives: None,
      lap: Lap(Instant::now()),
      lists: Lists::start(DISK_REST, list),
      networks,
      systems,
      turns,
    })
  }

  /// Reads the quick numbers and puts in the newest of the others: `gpus`, and from `slow` the tasks, the volumes and
  /// the temperature. One that has not come yet is `None`. A call less than a step after the last one waits for the
  /// rest of it.
  pub fn snapshot(&mut self, gpus: Option<Vec<Gpu>>, slow: Option<&Snapshot>) -> Snapshot {
    let (turn, wait) = self.turns.next(Instant::now());
    std::thread::sleep(wait);
    let system = &mut self.systems[turn];
    system.refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage());
    // Not before the refresh: `sysinfo` counts from its own start of it, and must not find the next one too early.
    self.turns.used(turn, Instant::now());
    system.refresh_memory_specifics(MemoryRefreshKind::everything());
    let cores: Vec<f64> = system.cpus().iter().map(|cpu| cpu.usage().into()).collect();
    let snapshot = Snapshot::default()
      .with_core_count(cores.len())
      .with_cpu(f64::from(system.global_cpu_usage()).clamp(0.0, 100.0))
      .with_cores(cores)
      .with_load(local::load())
      .with_memory(local::memory(system))
      .with_uptime(System::uptime().unwrap_or_default());

    let elapsed = self.lap.take(Instant::now());
    self.networks.refresh(true);
    let (read, write) = self.disk_rates(elapsed).unzip();
    let snapshot = snapshot
      .with_at(mako_model::now())
      .with_disk_read(read)
      .with_disk_write(write)
      .with_gpus_pending(gpus.is_none())
      .with_gpus(gpus.unwrap_or_default())
      .with_interfaces(local::interfaces(&self.networks, elapsed));
    with_slow(snapshot, slow)
  }

  /// Waits until the next reading may start.
  pub fn wait(&self) {
    std::thread::sleep(self.turns.next(Instant::now()).1);
  }

  fn disk_rates(&mut self, elapsed: f64) -> Option<(f64, f64)> {
    let rates = self.drives.as_mut().map(|drives| {
      drives.iter_mut().map(Drive::moved).fold((0.0, 0.0), |sum, moved| {
        (sum.0 + moved.0 as f64 / elapsed, sum.1 + moved.1 as f64 / elapsed)
      })
    });
    // A new disk counts from here on.
    if let Some(list) = self.lists.take() {
      self.drives = Some(Drive::follow(self.drives.take().unwrap_or_default(), list));
    }
    rates
  }
}

/// Whose turn it is to read the CPU. `sysinfo` gives the old value again when asked twice within 200 ms, so for shorter
/// steps two take turns.
struct Turns {
  /// The last reading of all.
  last: Instant,
  next: usize,
  step: Duration,
  /// When each was last used.
  used: Vec<Instant>,
}

impl Turns {
  fn new(step: Duration, now: Instant) -> Self {
    let count = if step < MINIMUM_CPU_UPDATE_INTERVAL { 2 } else { 1 };
    Self {
      last: now,
      next: 0,
      step,
      used: vec![now; count],
    }
  }

  /// The one to use, and how long it still has to wait. Without the wait for a whole step, one late reading would leave
  /// the two so close together that all later ones come in pairs.
  fn next(&self, now: Instant) -> (usize, Duration) {
    let ready = (self.used[self.next] + MINIMUM_CPU_UPDATE_INTERVAL).max(self.last + self.step);
    (self.next, ready.saturating_duration_since(now))
  }

  fn used(&mut self, turn: usize, now: Instant) {
    self.last = now;
    self.used[turn] = now;
    self.next = (turn + 1) % self.used.len();
  }
}

/// Nothing while another thread is at it.
fn list_disks() -> Option<Vec<Disk>> {
  let _guard = LISTING.try_lock().ok()?;
  let disks = Disks::new_with_refreshed_list_specifics(DiskRefreshKind::nothing().with_io_usage()).ok()?;
  Some(disks.into())
}

#[cfg(test)]
mod tests {
  use super::*;

  const STEP: Duration = Duration::from_millis(100);

  mod drive {
    use super::*;

    mod follow {
      use pretty_assertions::assert_eq;

      use super::*;

      /// A disk with a name, a mount and the bytes that it read and wrote.
      struct Fake(&'static str, &'static str, (u64, u64));

      impl Counted for Fake {
        fn count(&mut self) -> (u64, u64) {
          self.2
        }

        fn counted(&self) -> (u64, u64) {
          self.2
        }

        fn place(&self) -> (&OsStr, &Path) {
          (self.0.as_ref(), self.1.as_ref())
        }
      }

      #[test]
      fn it_goes_on_with_a_disk_that_was_there_and_starts_a_new_one_at_nothing() {
        let before = vec![Fake("a", "/", (10, 20)), Fake("b", "/b", (30, 40))];
        let after = vec![
          Fake("b", "/b", (35, 46)),
          Fake("new", "/new", (7, 8)),
          Fake("a", "/moved", (11, 21)),
          Fake("b", "/again", (35, 46)),
          Fake("dataset", "/dataset", (0, 0)),
        ];
        let drives = Drive::follow(Drive::follow(Vec::new(), before), after);
        let moved = drives.into_iter().map(|mut drive| (drive.disk.0, drive.moved()));
        assert_eq!(
          moved.collect::<Vec<_>>(),
          [("b", (5, 6)), ("new", (0, 0)), ("a", (0, 0))]
        );
      }
    }
  }

  mod lap {
    use super::*;

    mod take {
      use std::cmp::Ordering;

      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_shows_no_spike_after_a_late_reading() {
        let start = Instant::now();
        let mut lap = Lap(start);
        let mut before = 0;
        for at in [100, 200, 1700, 1800, 1890] {
          // A steady 1000 bytes a second.
          let rate = (at - before) as f64 / lap.take(start + Duration::from_millis(at));
          let error = (rate - 1000.0).abs();
          assert_eq!(error.partial_cmp(&0.01), Some(Ordering::Less), "{rate} at {at}");
          before = at;
        }
      }
    }
  }

  mod lists {
    use super::*;

    mod take {
      use pretty_assertions::assert_eq;

      use super::*;

      type Lab = (Lists<Arc<u32>>, mpsc::Sender<Option<Arc<u32>>>, mpsc::Receiver<()>);

      /// Lists what a test sends, one after the other, and says when it asks for the next one.
      fn start() -> Lab {
        let (sender, results) = mpsc::channel();
        let (ask, asked) = mpsc::channel();
        let lists = Lists::start(Duration::ZERO, move || {
          let _ = ask.send(());
          results.recv().ok()?
        });
        (lists, sender, asked)
      }

      #[test]
      fn it_ends_the_thread_with_its_reader() {
        let (lists, sender, asked) = start();
        asked.recv().unwrap();
        drop(lists);
        sender.send(Some(Arc::new(1))).unwrap();
        assert!(asked.recv().is_err());
      }

      #[test]
      fn it_gives_the_newest_list_once_and_keeps_no_other() {
        let (lists, sender, asked) = start();
        let found: Vec<_> = (0..4).map(Arc::new).collect();
        asked.recv().unwrap();
        assert_eq!(lists.take(), None);
        for list in &found {
          sender.send(Some(list.clone())).unwrap();
          asked.recv().unwrap();
        }
        assert_eq!(found.iter().map(Arc::strong_count).collect::<Vec<_>>(), [1, 1, 1, 2]);
        // The thread waits for the next list all the while.
        assert_eq!(lists.take().as_deref(), Some(&3));
        assert_eq!(lists.take(), None);
      }
    }
  }

  mod quick {
    use super::*;

    mod snapshot {
      use mako_model::{Process, Tasks, Volume};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::Collector;

      #[test]
      fn it_puts_in_what_the_others_read_and_says_what_has_not_come() {
        let mut quick = Quick::new(STEP).unwrap();
        let early = quick.snapshot(None, None);
        assert!(early.gpus_pending() && early.tasks_pending());
        let slow = Snapshot::default()
          .with_cpu_temperature(Some(45.0))
          .with_tasks(Tasks::Processes(vec![Process::new(1, "init", "root", 0.0, 9)]))
          .with_volumes(vec![Volume::new("/", 40, 100)]);
        let whole = quick.snapshot(Some(vec![Gpu::new("card", 12.0)]), Some(&slow));
        assert!(!whole.gpus_pending() && !whole.tasks_pending());
        assert_eq!(whole.gpus(), &[Gpu::new("card", 12.0)]);
        assert_eq!(
          (whole.cpu_temperature(), whole.tasks(), whole.volumes()),
          (slow.cpu_temperature(), slow.tasks(), slow.volumes())
        );
      }

      #[test]
      fn it_reads_the_same_host_as_a_full_reading() {
        let full = Collector::new(false).unwrap().snapshot();
        let mut quick = Quick::new(STEP).unwrap();
        for _ in 0..3 {
          let snapshot = quick.snapshot(None, None);
          assert_eq!(snapshot.cores().len(), full.core_count());
          assert_eq!(snapshot.memory().total(), full.memory().total());
          assert_eq!(snapshot.load().is_some(), full.load().is_some());
          assert!((0.0..=100.0).contains(&snapshot.cpu()));
        }
      }

      #[test]
      fn it_waits_for_no_disk() {
        let (release, hang) = mpsc::channel::<()>();
        let list = move || {
          let _ = hang.recv();
          None
        };
        let mut quick = Quick::with_list(STEP, list).unwrap();
        for _ in 0..3 {
          let snapshot = quick.snapshot(None, None);
          assert_eq!((snapshot.disk_read(), snapshot.disk_write()), (None, None));
          assert!(snapshot.memory().total() > 0);
        }
        drop(release);
      }
    }
  }

  mod turns {
    use super::*;

    mod next {
      use pretty_assertions::assert_eq;

      use super::*;

      /// The times of 50 readings by a caller that asks on a fixed beat, but for call 20, which comes late.
      fn follow(step: Duration, late: Duration) -> Vec<Instant> {
        let start = Instant::now();
        let mut turns = Turns::new(step, start);
        let mut used = turns.used.clone();
        let mut now = start;
        let mut times = Vec::new();
        for index in 1..=50 {
          now = now.max(start + step * index) + if index == 20 { late } else { Duration::ZERO };
          let (turn, wait) = turns.next(now);
          now += wait;
          assert!(now - used[turn] >= MINIMUM_CPU_UPDATE_INTERVAL, "{step:?} {index}");
          used[turn] = now;
          turns.used(turn, now);
          times.push(now);
        }
        times
      }

      #[test]
      fn it_keeps_readings_a_step_apart_also_after_a_late_one() {
        for step in [100, 200, 300].map(Duration::from_millis) {
          for late in [0, 50, 100, 170].map(Duration::from_millis) {
            let times = follow(step, late);
            for (index, pair) in times.windows(2).enumerate() {
              let gap = pair[1] - pair[0];
              let longest = if index == 18 { step + late } else { step };
              assert_eq!(gap, gap.clamp(step, longest), "{step:?} {late:?} {index}");
            }
          }
        }
      }
    }
  }
}
