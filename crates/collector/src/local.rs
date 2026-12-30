use std::{
  collections::HashSet,
  process::Command,
  sync::{Arc, Mutex},
  time::{Duration, Instant},
};

use mako_model::{Gpu, Interface, Memory, Process, Snapshot, Tasks, Volume};
use sysinfo::{
  Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, ProcessRefreshKind, ProcessesToUpdate, System,
  UpdateKind, Users,
};

use crate::{PROCESS_LIMIT, filter, gpu};

pub struct Collector {
  components: Option<Components>,
  disks: Disks,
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
    let gpus = Arc::new(Mutex::new((Instant::now(), Vec::new())));
    let latest = Arc::downgrade(&gpus);
    std::thread::spawn(move || {
      while let Some(gpus) = latest.upgrade() {
        let read = read_gpus();
        let found = !read.is_empty();
        *gpus.lock().unwrap() = (Instant::now(), read);
        drop(gpus);
        std::thread::sleep(Duration::from_secs(if found { 2 } else { 60 }));
      }
    });
    let mut collector = Self {
      components: Components::new_with_refreshed_list().ok(),
      disks: Disks::new_with_refreshed_list()?,
      gpus,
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
      .with_interfaces(self.interfaces(elapsed))
      .with_load(
        System::load_average()
          .ok()
          .filter(|_| !cfg!(windows))
          .map(|load| [load.one, load.five, load.fifteen]),
      )
      .with_memory(self.memory())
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
    let gpus = self.gpus.lock().unwrap();
    if gpus.0.elapsed() > Duration::from_secs(90) {
      return Vec::new();
    }
    gpus.1.clone()
  }

  fn interfaces(&self, elapsed: f64) -> Vec<Interface> {
    filter::interfaces(
      self
        .networks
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

  fn memory(&self) -> Memory {
    let total = self.system.total_memory();
    let used = self.system.used_memory();
    Memory::default()
      .with_cached(total.saturating_sub(used).saturating_sub(self.system.free_memory()))
      .with_swap_total(self.system.total_swap())
      .with_swap_used(self.system.used_swap())
      .with_total(total)
      .with_used(used)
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

fn read_gpus() -> Vec<Gpu> {
  let output = if cfg!(windows) {
    Command::new("nvidia-smi").args(gpu::NVIDIA_QUERY).output()
  } else {
    Command::new("sh").args(["-c", gpu::SCRIPT]).output()
  };
  let text = output
    .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
    .unwrap_or_default();
  if cfg!(windows) {
    return text.lines().filter_map(gpu::nvidia).collect();
  }
  gpu::parse(&text.lines().collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
  use super::*;

  mod collector {
    use super::*;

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
}
