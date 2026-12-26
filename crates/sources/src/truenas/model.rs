use std::collections::BTreeMap;

use mako_model::{App, AppState, DiskUse};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct AppStats {
  pub(super) app_name: String,
  #[serde(default)]
  blkio: Option<BlockIo>,
  cpu_usage: f64,
  memory: u64,
  #[serde(default)]
  networks: Vec<AppNetwork>,
}

/// Bytes a second, not totals.
#[derive(Deserialize)]
struct AppNetwork {
  rx_bytes: f64,
  tx_bytes: f64,
}

#[derive(Deserialize)]
pub struct Application {
  #[serde(default)]
  action_required: bool,
  #[serde(default)]
  image_updates_available: bool,
  #[serde(default)]
  latest_app_version: Option<String>,
  #[serde(default)]
  latest_version: Option<String>,
  #[serde(default)]
  metadata: Metadata,
  pub(super) name: String,
  state: AppState,
  #[serde(default)]
  upgrade_available: bool,
  #[serde(default)]
  version: String,
}

impl Application {
  pub fn app(&self, stats: Option<&AppStats>) -> App {
    let app_version = self.metadata.app_version.as_ref();
    let newer = self
      .latest_app_version
      .as_ref()
      .filter(|latest| app_version.is_some_and(|version| version != *latest));
    let (version, update) = if self.upgrade_available {
      match newer {
        Some(latest) => (app_version, Some(latest.clone())),
        None => (
          None,
          self.latest_version.clone().or_else(|| Some("newer version".into())),
        ),
      }
    } else {
      (
        app_version,
        self.image_updates_available.then(|| "newer image".to_owned()),
      )
    };
    App::default()
      .with_action_required(self.action_required)
      .with_cpu(stats.map_or(0.0, |stats| stats.cpu_usage))
      .with_disk(
        stats
          .and_then(|stats| stats.blkio.as_ref())
          .map(|disk| DiskUse::Total(disk.read, disk.write)),
      )
      .with_memory(stats.map_or(0, |stats| stats.memory))
      .with_name(self.name.clone())
      .with_network(stats.map(|stats| {
        stats.networks.iter().fold((0.0, 0.0), |(down, up), network| {
          (down + network.rx_bytes.max(0.0), up + network.tx_bytes.max(0.0))
        })
      }))
      .with_state(self.state)
      .with_update(update)
      .with_version(version.unwrap_or(&self.version).clone())
  }
}

/// Bytes since the app started.
#[derive(Deserialize)]
struct BlockIo {
  read: f64,
  write: f64,
}

#[derive(Deserialize)]
pub struct Container {
  #[serde(default)]
  description: String,
  pub(super) id: u64,
  name: String,
  status: ContainerStatus,
}

impl Container {
  /// The live stats count CPU as a share of one core.
  pub fn app(&self, stats: Option<&ContainerStats>, cores: usize) -> App {
    const MIB: f64 = 1024.0 * 1024.0;
    let cpu = stats.map_or(0.0, |stats| {
      stats.cpu.cpu_system_percentage + stats.cpu.cpu_user_percentage
    });
    App::default()
      .with_cpu(cpu / cores.max(1) as f64)
      .with_disk(
        stats.map(|stats| DiskUse::Rate(stats.io.io_read_kib_s * 1024.0, stats.io.io_write_kib_s.abs() * 1024.0)),
      )
      .with_memory(stats.map_or(0, |stats| (stats.mem_usage.mem_usage_ram_mib * MIB) as u64))
      .with_name(self.name.clone())
      .with_state(self.status.state)
      .with_version(self.description.lines().next().unwrap_or_default().to_owned())
  }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ContainerCpu {
  cpu_system_percentage: f64,
  cpu_user_percentage: f64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ContainerIo {
  io_read_kib_s: f64,
  io_write_kib_s: f64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ContainerMemory {
  mem_usage_ram_mib: f64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct ContainerStats {
  cpu: ContainerCpu,
  io: ContainerIo,
  mem_usage: ContainerMemory,
}

#[derive(Deserialize)]
struct ContainerStatus {
  state: AppState,
}

#[derive(Deserialize)]
pub struct Cpu {
  #[serde(default)]
  pub(super) temp: Option<f64>,
  pub(super) usage: f64,
}

#[derive(Deserialize)]
pub struct Disks {
  pub(super) read_bytes: f64,
  pub(super) write_bytes: f64,
}

#[derive(Deserialize)]
pub struct Interface {
  #[serde(default)]
  pub(super) received_bytes_rate: f64,
  #[serde(default)]
  pub(super) sent_bytes_rate: f64,
}

#[derive(Deserialize)]
pub struct Memory {
  #[serde(default)]
  pub(super) arc_free_memory: Option<u64>,
  pub(super) arc_size: u64,
  pub(super) physical_memory_available: u64,
  pub(super) physical_memory_total: u64,
}

#[derive(Default, Deserialize)]
struct Metadata {
  #[serde(default)]
  app_version: Option<String>,
}

#[derive(Deserialize)]
pub struct Metrics {
  pub(super) cpu: BTreeMap<String, Cpu>,
  #[serde(default)]
  pub(super) disks: Option<Disks>,
  pub(super) interfaces: BTreeMap<String, Interface>,
  pub(super) memory: Memory,
  #[serde(default)]
  pub(super) pools: BTreeMap<String, Pool>,
}

#[derive(Deserialize)]
pub struct Pool {
  #[serde(default)]
  pub(super) total: Option<f64>,
  #[serde(default)]
  pub(super) used: Option<f64>,
}

#[derive(Deserialize)]
pub struct SystemInfo {
  pub(super) loadavg: [f64; 3],
  pub(super) uptime_seconds: f64,
}
