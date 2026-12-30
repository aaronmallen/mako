use std::{
  collections::HashSet,
  process::Command,
  sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, RecvTimeoutError},
  },
  time::{Duration, Instant},
};

use mako_model::{Gpu, Interface, Memory, Process, Snapshot, Tasks, Volume};
use sysinfo::{
  Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, ProcessRefreshKind, ProcessesToUpdate, System,
  UpdateKind, Users,
};

use crate::{PROCESS_LIMIT, filter, gpu, inventory};

/// How long a program that reads the GPUs may take.
const GPU_PATIENCE: Duration = Duration::from_secs(30);
/// The least time between two probes of the GPUs, each of which starts a program.
const GPU_REST: Duration = Duration::from_secs(2);
/// The same on a computer that showed none.
pub const NO_GPU_REST: Duration = Duration::from_secs(60);

pub struct Collector {
  components: Option<Components>,
  disks: Disks,
  /// Hears of each snapshot, so that nothing asks for the GPUs more often than somebody reads them. Absent when this
  /// reads no GPUs.
  gpu_uses: Option<mpsc::Sender<Instant>>,
  gpus: Arc<Mutex<(Instant, Vec<Gpu>)>>,
  has_processes: bool,
  networks: Networks,
  refreshed: Instant,
  system: System,
  users: Users,
  users_refreshed: Instant,
}

impl Collector {
  /// The process list costs the most, so a caller that reads none can leave it out.
  pub fn new(has_processes: bool) -> Result<Self, sysinfo::Error> {
    let mut collector = Self::without_gpus(has_processes)?;
    let latest = collector.gpus.clone();
    let (gpu_uses, uses) = mpsc::channel();
    std::thread::spawn(move || {
      let mut pace = GpuPace::default();
      loop {
        let read = read_gpus(&AtomicBool::new(false));
        let now = Instant::now();
        pace.probe(now, read.as_ref().is_none_or(|read| !read.is_empty()));
        if let Some(read) = read {
          *latest.lock().unwrap() = (now, read);
        }
        // The thread ends with its collector.
        if !pace.wait(&uses) {
          return;
        }
      }
    });
    collector.gpu_uses = Some(gpu_uses);
    Ok(collector)
  }

  pub(crate) fn without_gpus(has_processes: bool) -> Result<Self, sysinfo::Error> {
    let mut collector = Self {
      components: Components::new_with_refreshed_list().ok(),
      disks: Disks::new_with_refreshed_list()?,
      gpu_uses: None,
      gpus: Arc::new(Mutex::new((Instant::now(), Vec::new()))),
      has_processes,
      networks: Networks::new_with_refreshed_list()?,
      refreshed: Instant::now(),
      system: System::new()?,
      users: if has_processes {
        Users::new_with_refreshed_list()?
      } else {
        Users::new()?
      },
      users_refreshed: Instant::now(),
    };
    collector.refresh();
    Ok(collector)
  }

  /// Goes on after a rest in which others read this host: with their GPUs, and with rates that count from now on.
  pub fn resume(&mut self, newest: &Snapshot) {
    if !newest.gpus_pending() {
      *self.gpus.lock().unwrap() = (Instant::now(), newest.gpus().clone());
    }
    self.refresh();
  }

  pub fn snapshot(&mut self) -> Snapshot {
    let elapsed = self.refreshed.elapsed().as_secs_f64().max(0.001);
    self.refresh();
    let cores: Vec<f64> = self.system.cpus().iter().map(|cpu| cpu.usage().into()).collect();
    let (read, write) = self.disk_rates(elapsed);
    Snapshot::default()
      .with_at(mako_model::now())
      .with_core_count(cores.len())
      .with_cpu(f64::from(self.system.global_cpu_usage()).clamp(0.0, 100.0))
      .with_cpu_temperature(self.cpu_temperature())
      .with_disk_read(Some(read))
      .with_disk_write(Some(write))
      .with_gpus(self.gpus())
      .with_interfaces(interfaces(&self.networks, elapsed))
      .with_load(load())
      .with_memory(memory(&self.system))
      .with_tasks(Tasks::Processes(self.processes(cores.len())))
      .with_uptime(System::uptime().unwrap_or_default())
      .with_volumes(self.volumes())
      .with_cores(cores)
  }

  fn cpu_temperature(&self) -> Option<f64> {
    let labels = [
      "coretemp package",
      "k10temp tctl",
      "zenpower tdie",
      "cpu_thermal",
      "pmu tdie",
      "coretemp",
      "k10temp",
      "cpu",
    ];
    let components = self.components.as_ref()?;
    labels
      .iter()
      .find_map(|label| {
        components
          .iter()
          .filter(|component| component.label().to_lowercase().starts_with(label))
          .filter_map(|component| component.temperature())
          .filter(|temperature| temperature.is_finite() && *temperature > 0.0)
          .max_by(f32::total_cmp)
      })
      .map(f64::from)
  }

  fn disk_rates(&self, elapsed: f64) -> (f64, f64) {
    let mut seen = HashSet::new();
    self
      .disks
      .iter()
      .filter(|disk| seen.insert(disk.name()))
      .map(|disk| disk.usage())
      .fold((0.0, 0.0), |(read, write), usage| {
        (
          read + usage.read_bytes as f64 / elapsed,
          write + usage.written_bytes as f64 / elapsed,
        )
      })
  }

  fn gpus(&self) -> Vec<Gpu> {
    // The thread lives as long as this sender.
    if let Some(uses) = &self.gpu_uses {
      let _ = uses.send(Instant::now());
    }
    let gpus = self.gpus.lock().unwrap();
    if gpus.0.elapsed() > Duration::from_secs(90) {
      return Vec::new();
    }
    gpus.1.clone()
  }

  fn processes(&self, cores: usize) -> Vec<Process> {
    Process::busiest(
      self
        .system
        .processes()
        .values()
        .filter(|process| process.thread_kind().is_none())
        .map(|process| {
          let user = process.user_id().and_then(|id| self.users.get_user_by_id(id));
          Process::new(
            process.pid().as_u32(),
            process.name().to_string_lossy(),
            user.map_or("", |user| user.name()),
            f64::from(process.cpu_usage()) / cores.max(1) as f64,
            process.memory(),
          )
        })
        .collect(),
      PROCESS_LIMIT,
    )
  }

  fn refresh(&mut self) {
    self.refreshed = Instant::now();
    self
      .system
      .refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage());
    self.system.refresh_memory_specifics(MemoryRefreshKind::everything());
    if let Some(components) = &mut self.components {
      components.refresh(false);
    }
    self.disks.refresh(true);
    self.networks.refresh(true);
    if !self.has_processes {
      return;
    }
    self.system.refresh_processes_specifics(
      ProcessesToUpdate::All,
      true,
      ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
        .with_user(UpdateKind::OnlyIfNotSet)
        .without_tasks(),
    );
    if self.users_refreshed.elapsed() > Duration::from_secs(300) {
      self.users.refresh();
      self.users_refreshed = Instant::now();
    }
  }

  fn volumes(&self) -> Vec<Volume> {
    filter::volumes(
      self
        .disks
        .iter()
        .filter_map(|disk| {
          let mount = disk.mount_point().to_string_lossy();
          filter::is_storage(&disk.file_system().to_string_lossy(), &mount).then(|| {
            Volume::new(
              mount,
              disk.total_space().saturating_sub(disk.available_space()),
              disk.total_space(),
            )
          })
        })
        .collect(),
    )
  }
}

/// When to ask for the GPUs again: just before the next snapshot, going by the time between the last two.
#[derive(Default)]
struct GpuPace {
  /// The end of the wait that follows each probe.
  not_before: Option<Instant>,
  /// The time between the last two snapshots.
  step: Duration,
  /// The last snapshot, and whether it came after the last probe.
  used: Option<(Instant, bool)>,
}

impl GpuPace {
  /// Absent while no snapshot used the last probe.
  fn due(&self) -> Option<Instant> {
    let (used, _) = self.used.filter(|(_, is_new)| *is_new)?;
    // A probe can take a second, and has to be done when the snapshot comes.
    let next = used + self.step.saturating_sub(GPU_REST);
    Some(self.not_before.map_or(next, |not_before| next.max(not_before)))
  }

  fn probe(&mut self, now: Instant, has_found: bool) {
    self.not_before = Some(now + if has_found { GPU_REST } else { NO_GPU_REST });
    self.used = self.used.map(|(used, _)| (used, false));
  }

  fn take(&mut self, now: Instant) {
    self.step = self
      .used
      .map_or(Duration::ZERO, |(used, _)| now.saturating_duration_since(used));
    self.used = Some((now, true));
  }

  /// Returns when the next probe is due, or with `false` when no snapshot will come any more.
  fn wait(&mut self, uses: &mpsc::Receiver<Instant>) -> bool {
    loop {
      let result = match self.due() {
        None => uses.recv().map_err(|_| RecvTimeoutError::Disconnected),
        Some(due) => uses.recv_timeout(due.saturating_duration_since(Instant::now())),
      };
      match result {
        Ok(at) => self.take(at),
        Err(RecvTimeoutError::Disconnected) => return false,
        Err(RecvTimeoutError::Timeout) => return true,
      }
    }
  }
}

/// Takes the seconds since the refresh of `networks` before the last one.
pub fn interfaces(networks: &Networks, elapsed: f64) -> Vec<Interface> {
  filter::interfaces(
    networks
      .iter()
      .filter(|(_, network)| network.total_received() + network.total_transmitted() > 0)
      .map(|(name, network)| {
        Interface::new(
          name.to_string_lossy(),
          network.received() as f64 / elapsed,
          network.transmitted() as f64 / elapsed,
        )
      })
      .collect(),
  )
}

/// Absent on a host that has none, such as Windows.
pub fn load() -> Option<[f64; 3]> {
  System::load_average()
    .ok()
    .filter(|_| !cfg!(windows))
    .map(|load| [load.one, load.five, load.fifteen])
}

pub fn memory(system: &System) -> Memory {
  let total = system.total_memory();
  let used = system.used_memory();
  Memory::default()
    .with_cached(total.saturating_sub(used).saturating_sub(system.free_memory()))
    .with_swap_total(system.total_swap())
    .with_swap_used(system.used_swap())
    .with_total(total)
    .with_used(used)
}

/// Nothing when the program did not end in time or `is_over` came first. That does not mean that there is no GPU.
pub fn read_gpus(is_over: &AtomicBool) -> Option<Vec<Gpu>> {
  let text = run(gpu_command(), GPU_PATIENCE, is_over)?;
  if cfg!(windows) {
    return Some(text.lines().filter_map(gpu::nvidia).collect());
  }
  Some(gpu::parse(&text.lines().collect::<Vec<_>>()))
}

fn gpu_command() -> Command {
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new("nvidia-smi");
    // Without a window of its own.
    command.args(gpu::NVIDIA_QUERY).creation_flags(0x0800_0000);
    command
  }
  #[cfg(not(windows))]
  {
    use std::os::unix::process::CommandExt;
    let mut command = Command::new("sh");
    command.args(["-c", gpu::SCRIPT]).process_group(0);
    command
  }
}

/// What a program printed, which is nothing for one that is not there. It ends one that takes too long.
fn run(command: Command, patience: Duration, is_over: &AtomicBool) -> Option<String> {
  let Ok((mut child, output)) = inventory::start(command, "") else {
    return Some(String::new());
  };
  let started = Instant::now();
  loop {
    match output.recv_timeout(patience.min(Duration::from_millis(100))) {
      Ok(Ok(bytes)) => {
        let _ = child.wait();
        return Some(String::from_utf8_lossy(&bytes).into_owned());
      }
      Err(RecvTimeoutError::Timeout) if started.elapsed() < patience && !is_over.load(Ordering::Relaxed) => {}
      _ => {
        inventory::end(&mut child);
        return None;
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod collector {
    use super::*;

    mod resume {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_goes_on_with_the_gpus_that_others_read() {
        let mut collector = Collector::without_gpus(false).unwrap();
        let newest = Snapshot::default().with_gpus(vec![Gpu::new("card", 12.0)]);
        collector.resume(&newest);
        assert_eq!(collector.snapshot().gpus(), newest.gpus());
        collector.resume(&Snapshot::default().with_gpus_pending(true));
        assert_eq!(collector.snapshot().gpus(), newest.gpus());
      }
    }

    mod snapshot {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_no_process_when_nobody_wants_them() {
        let mut collector = Collector::new(false).unwrap();
        let snapshot = collector.snapshot();
        assert_eq!(snapshot.tasks(), &Tasks::Processes(Vec::new()));
        assert!(snapshot.memory().total() > 0);
        assert!(collector.system.processes().is_empty() && collector.users.is_empty());
      }

      #[test]
      fn it_reads_this_host() {
        let mut collector = Collector::new(true).unwrap();
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        let snapshot = collector.snapshot();
        assert!(snapshot.core_count() > 0);
        assert!(snapshot.memory().used() > 0 && snapshot.memory().used() <= snapshot.memory().total());
        assert!((0.0..=100.0).contains(&snapshot.cpu()));
        let Tasks::Processes(processes) = snapshot.tasks() else {
          panic!("a host lists processes");
        };
        assert!(processes.iter().any(|process| process.memory() > 0));
      }
    }
  }

  mod gpu_pace {
    use super::*;

    mod due {
      use pretty_assertions::assert_eq;

      use super::*;

      /// Takes snapshots at these seconds. It returns when it probed, and the greatest age of what a snapshot showed.
      fn follow(snapshots: impl IntoIterator<Item = u64>, has_found: bool) -> (Vec<u64>, u64) {
        let start = Instant::now();
        let mut pace = GpuPace::default();
        pace.probe(start, has_found);
        let (mut probes, mut oldest) = (vec![0], 0);
        for second in snapshots {
          let now = start + Duration::from_secs(second);
          while let Some(due) = pace.due().filter(|due| *due < now) {
            pace.probe(due, has_found);
            probes.push((due - start).as_secs());
          }
          oldest = oldest.max(second - probes[probes.len() - 1]);
          pace.take(now);
        }
        (probes, oldest)
      }

      #[test]
      fn it_goes_back_to_a_fast_pace_at_once() {
        let (probes, _) = follow([1, 10, 20, 30, 31, 32, 33, 34], true);
        assert_eq!(probes, [0, 2, 17, 28, 31, 33]);
      }

      #[test]
      fn it_probes_every_two_seconds_for_a_reading_each_second() {
        let (probes, oldest) = follow(1..=60, true);
        assert_eq!(probes, (0..60).step_by(2).collect::<Vec<_>>());
        assert!(oldest <= 2, "{oldest}");
      }

      #[test]
      fn it_probes_once_just_before_each_slow_reading() {
        let (probes, oldest) = follow((10..=60).step_by(10), true);
        assert_eq!(probes, [0, 10, 28, 38, 48, 58]);
        assert!(oldest <= 10, "{oldest}");
      }

      #[test]
      fn it_waits_a_minute_when_it_found_none() {
        let (probes, _) = follow(1..=130, false);
        assert_eq!(probes, [0, 60, 120]);
      }
    }
  }

  #[cfg(unix)]
  mod run {
    use std::os::unix::process::CommandExt;

    use pretty_assertions::assert_eq;

    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    fn shell(script: &str) -> Command {
      let mut command = Command::new("sh");
      command.args(["-c", script]).process_group(0);
      command
    }

    #[test]
    fn it_ends_a_program_that_hangs_or_that_nobody_needs() {
      for (patience, is_over) in [(Duration::from_millis(300), false), (LONG, true)] {
        let started = Instant::now();
        // The output stays open until the inner program is gone too.
        let read = run(shell("sleep 50 | cat"), patience, &AtomicBool::new(is_over));
        assert_eq!(read, None);
        assert!(started.elapsed() < Duration::from_secs(25));
      }
    }

    #[test]
    fn it_reads_nothing_from_a_program_that_is_not_there() {
      let over = AtomicBool::new(false);
      assert_eq!(run(Command::new("/no/such/program"), LONG, &over), Some(String::new()));
      assert_eq!(run(shell("echo one"), LONG, &over), Some("one\n".into()));
    }
  }
}
