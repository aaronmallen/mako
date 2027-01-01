use std::{
  collections::{HashMap, HashSet},
  io::ErrorKind,
  path::Path,
  process::Command,
  sync::{
    Arc, Mutex, PoisonError,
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

use crate::{PROCESS_LIMIT, cores, filter, gpu, inventory};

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

  /// Reads only what `Quick` leaves out: the temperatures, the tasks and the volumes.
  pub(crate) fn slow_snapshot(&mut self) -> Snapshot {
    self.refresh_slow();
    self.slow()
  }

  pub fn snapshot(&mut self) -> Snapshot {
    let elapsed = self.refreshed.elapsed().as_secs_f64().max(0.001);
    self.refresh();
    let cores: Vec<f64> = self.system.cpus().iter().map(|cpu| cpu.usage().into()).collect();
    let (read, write) = self.disk_rates(elapsed);
    self
      .slow()
      .with_at(mako_model::now())
      .with_core_count(cores.len())
      .with_cpu(f64::from(self.system.global_cpu_usage()).clamp(0.0, 100.0))
      .with_disk_read(Some(read))
      .with_disk_write(Some(write))
      .with_gpus(self.gpus())
      .with_interfaces(interfaces(&self.networks, elapsed))
      .with_load(load())
      .with_memory(memory(&self.system))
      .with_uptime(System::uptime().unwrap_or_default())
      .with_cores(cores)
  }

  fn core_temperatures(&self) -> Vec<Option<f64>> {
    let temperatures = cores::read(Path::new("/sys"));
    // A container can see only some of the cores, under other numbers.
    if temperatures.len() == self.system.cpus().len() {
      temperatures
    } else {
      Vec::new()
    }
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

  fn processes(&self) -> Vec<Process> {
    let cores = self.system.cpus().len().max(1);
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
            f64::from(process.cpu_usage()) / cores as f64,
            process.memory(),
          )
        })
        .collect(),
      PROCESS_LIMIT,
    )
  }

  fn refresh(&mut self) {
    self.refreshed = Instant::now();
    self.system.refresh_memory_specifics(MemoryRefreshKind::everything());
    self.networks.refresh(true);
    self.refresh_slow();
  }

  fn refresh_slow(&mut self) {
    // The CPU time of a process counts as a part of that of the host.
    self
      .system
      .refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage());
    if let Some(components) = &mut self.components {
      components.refresh(false);
    }
    self.disks.refresh(true);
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

  fn slow(&self) -> Snapshot {
    Snapshot::default()
      .with_temperatures(self.cpu_temperature(), self.core_temperatures())
      .with_tasks(Tasks::Processes(self.processes()))
      .with_volumes(self.volumes())
  }

  fn volumes(&self) -> Vec<Volume> {
    let devices = devices();
    filter::volumes(
      self
        .disks
        .iter()
        .filter_map(|disk| {
          let mount = disk.mount_point().to_string_lossy();
          let filesystem = disk.file_system().to_string_lossy();
          filter::is_storage(&filesystem, &mount).then(|| {
            let name = disk.name().to_string_lossy();
            let device = disk.id().and_then(|id| devices.get(&id)).map_or(&*name, String::as_str);
            let volume = Volume::new(
              mount,
              disk.total_space().saturating_sub(disk.available_space()),
              disk.total_space(),
            );
            (volume, filter::space(&filesystem, device))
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

/// Nothing when the program did not end in time or `is_over` came first, or when it failed a moment after it found a
/// GPU. None of these means that there is no GPU.
pub fn read_gpus(is_over: &AtomicBool) -> Option<Vec<Gpu>> {
  /// When a probe last found one.
  static FOUND: Mutex<Option<Instant>> = Mutex::new(None);
  let (text, is_success) = run(gpu_command(), GPU_PATIENCE, is_over)?;
  let lines: Vec<&str> = text.lines().collect();
  let gpus = if cfg!(windows) {
    lines.iter().copied().filter_map(gpu::nvidia).collect()
  } else {
    gpu::parse(&lines)
  };
  let has_failed = !is_success || lines.contains(&"nvidia @@ failed");
  let mut found = FOUND.lock().unwrap_or_else(PoisonError::into_inner);
  settle(gpus, has_failed, &mut found, Instant::now())
}

/// The devices of a Mac by their IDs, since `sysinfo` gives the name of a volume there. Empty on any other system.
fn devices() -> HashMap<u64, String> {
  #[cfg(target_os = "macos")]
  {
    use std::os::unix::fs::MetadataExt;
    let files = std::fs::read_dir("/dev").into_iter().flatten().flatten();
    files
      .filter(|file| file.file_name().to_string_lossy().starts_with("disk"))
      .filter_map(|file| Some((file.metadata().ok()?.rdev(), file.path().to_string_lossy().into_owned())))
      .collect()
  }
  #[cfg(not(target_os = "macos"))]
  HashMap::new()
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
    // `run` ends all of it when it takes too long.
    let script = format!("within() {{ \"$@\"; }}\n{}", gpu::SCRIPT);
    command.args(["-c", &script]).process_group(0);
    command
  }
}

/// What a program printed and whether it did its work, or nothing for one that takes too long. One that is not there has
/// nothing to print, and one that prints too much is ended.
fn run(command: Command, patience: Duration, is_over: &AtomicBool) -> Option<(String, bool)> {
  let (mut child, output) = match inventory::start(command, "") {
    Ok(started) => started,
    Err(error) => return Some((String::new(), error.kind() == ErrorKind::NotFound)),
  };
  let (started, mut text) = (Instant::now(), None);
  let mut result = None;
  while started.elapsed() < patience && !is_over.load(Ordering::Relaxed) {
    if text.is_none() {
      match output.recv_timeout(patience.min(Duration::from_millis(100))) {
        Ok(Ok(bytes)) if bytes.len() as u64 <= inventory::OUTPUT_LIMIT => {
          text = Some(String::from_utf8_lossy(&bytes).into_owned());
        }
        Err(RecvTimeoutError::Timeout) => {}
        _ => {
          result = Some((String::new(), false));
          break;
        }
      }
      continue;
    }
    // A program can close its output and go on.
    match child.try_wait() {
      Ok(None) => std::thread::sleep(Duration::from_millis(5)),
      Ok(Some(status)) => return text.map(|text| (text, status.success())),
      Err(_) => break,
    }
  }
  inventory::end(&mut child);
  result
}

/// Leaves the last GPUs as they are when a probe fails, and says that there is none once that goes on for a while.
fn settle(gpus: Vec<Gpu>, has_failed: bool, found: &mut Option<Instant>, now: Instant) -> Option<Vec<Gpu>> {
  if !gpus.is_empty() {
    *found = Some(now);
  } else if has_failed && found.is_some_and(|found| now < found + NO_GPU_REST) {
    return None;
  }
  Some(gpus)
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

    mod slow_snapshot {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_no_memory_and_no_network() {
        let mut collector = Collector::without_gpus(true).unwrap();
        collector.system = System::new().unwrap();
        collector.networks = Networks::new().unwrap();
        let slow = collector.slow_snapshot();
        assert_eq!(collector.system.total_memory(), 0);
        assert_eq!(collector.networks.len(), 0);
        assert!(!collector.system.cpus().is_empty());
        let Tasks::Processes(processes) = slow.tasks() else {
          panic!("a host lists processes");
        };
        assert!(processes.iter().any(|process| process.memory() > 0));
        let tasks = slow.tasks().clone();
        let expected = Snapshot::default()
          .with_core_temperatures(slow.core_temperatures().clone())
          .with_cpu_temperature(slow.cpu_temperature())
          .with_tasks(tasks)
          .with_volumes(slow.volumes().clone());
        assert_eq!(slow, expected);
        assert!(collector.snapshot().memory().total() > 0);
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

  #[cfg(target_os = "macos")]
  mod devices {
    use super::*;

    #[test]
    fn it_finds_the_container_of_the_first_disk() {
      let collector = Collector::without_gpus(false).unwrap();
      let disk = collector.disks.iter().find(|disk| disk.mount_point() == Path::new("/"));
      let device = &super::super::devices()[&disk.unwrap().id().unwrap()];
      let space = filter::space("apfs", device).unwrap();
      assert!(space.len() > "disk".len(), "{space}");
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
    use crate::pipe::{LONG, Pipe};

    fn shell(script: &str) -> Command {
      let mut command = Command::new("sh");
      command.args(["-c", script]).process_group(0);
      command
    }

    #[test]
    fn it_ends_a_program_that_hangs_or_that_nobody_needs() {
      // The output of the first stays open until the inner program is gone too. The second closes it and goes on.
      for (before, after) in [("", " | cat"), ("exec >&-; ", "")] {
        for (patience, is_over) in [(Duration::from_millis(300), false), (Duration::MAX, true)] {
          let (begun, hold) = (Pipe::new(), Pipe::new());
          let script = format!(
            "exec 9>{}; {before}{{ echo >&9; read -r _ <{}; }}{after}",
            begun.path(),
            hold.path()
          );
          let over = AtomicBool::new(false);
          let (end, ended) = mpsc::channel::<()>();
          let (read, _hold) = std::thread::scope(|scope| {
            let (begun, over) = (&begun, &over);
            let holder = scope.spawn(move || {
              // A slow computer can end the other one before it begins.
              if is_over {
                begun.wait();
                over.store(true, Ordering::Relaxed);
              }
              // One that nobody ends comes to its own end here, and then the result is a text.
              (ended.recv_timeout(LONG) != Err(RecvTimeoutError::Timeout)).then_some(hold)
            });
            let read = run(shell(&script), patience, over);
            drop(end);
            (read, holder.join().unwrap())
          });
          assert_eq!(read, None);
          begun.wait_for_end();
        }
      }
    }

    #[test]
    fn it_ends_a_program_that_prints_too_much() {
      let script = |bytes: u64| format!("head -c {bytes} /dev/zero");
      let read = |script: &str| run(shell(script), LONG, &AtomicBool::new(false));
      let limit = inventory::OUTPUT_LIMIT;
      assert_eq!(read(&script(limit)).map(|(text, _)| text.len() as u64), Some(limit));
      let (begun, hold) = (Pipe::new(), Pipe::new());
      assert_eq!(
        read(&format!(
          "exec 9>{}; {}; cat {}",
          begun.path(),
          script(limit + 1),
          hold.path()
        )),
        Some((String::new(), false))
      );
      begun.wait_for_end();
    }

    #[test]
    fn it_reads_nothing_from_a_program_that_is_not_there() {
      let over = AtomicBool::new(false);
      assert_eq!(
        run(Command::new("/no/such/program"), LONG, &over),
        Some((String::new(), true))
      );
      assert_eq!(run(shell("echo one"), LONG, &over), Some(("one\n".into(), true)));
    }

    #[test]
    fn it_tells_a_program_that_failed_from_one_that_found_nothing() {
      let over = AtomicBool::new(false);
      assert_eq!(run(shell("exit 0"), LONG, &over), Some((String::new(), true)));
      assert_eq!(
        run(shell("echo one; exit 3"), LONG, &over),
        Some(("one\n".into(), false))
      );
      // This one is there, and cannot start.
      assert_eq!(run(Command::new("/"), LONG, &over), Some((String::new(), false)));
    }

    #[test]
    fn it_tells_that_nvidia_smi_failed() {
      use std::os::unix::fs::PermissionsExt;

      let folder = tempfile::tempdir().unwrap();
      let program = folder.path().join("nvidia-smi");
      std::fs::write(&program, "#!/bin/sh\necho 'Failed to initialize NVML'\nexit 9\n").unwrap();
      std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
      let mut command = gpu_command();
      command.env("PATH", format!("{}:/usr/bin:/bin:/usr/sbin", folder.path().display()));
      let (text, _) = run(command, LONG, &AtomicBool::new(false)).unwrap();
      assert!(text.lines().any(|line| line == "nvidia @@ failed"), "{text}");
    }
  }

  mod settle {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_the_last_gpus_through_a_short_failure_only() {
      let (start, mut found) = (Instant::now(), None);
      let gpus = vec![Gpu::new("card", 12.0)];
      let mut after = |seconds, gpus: &[Gpu], has_failed| {
        let now = start + Duration::from_secs(seconds);
        super::super::settle(gpus.to_vec(), has_failed, &mut found, now)
      };
      // A driver that never worked shows no card, and nobody waits for one.
      assert_eq!(after(0, &[], true), Some(Vec::new()));
      assert_eq!(after(1, &gpus, false), Some(gpus.clone()));
      assert_eq!(after(3, &[], true), None);
      assert_eq!(after(60, &[], true), None);
      assert_eq!(after(61, &[], true), Some(Vec::new()));
      assert_eq!(after(62, &gpus, true), Some(gpus.clone()));
      assert_eq!(after(63, &[], false), Some(Vec::new()));
    }
  }
}
