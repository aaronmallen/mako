use std::{collections::BTreeMap, net::Ipv4Addr};

use mako_collector::inventory::{Listener, join};
use mako_model::{App, AppState, DiskUse, Protocol};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub struct Application {
  #[serde(default)]
  action_required: bool,
  #[serde(default)]
  active_workloads: Workloads,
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
          self.latest_version.clone().or_else(|| Some(App::NEWER_VERSION.into())),
        ),
      }
    } else {
      (
        app_version,
        self.image_updates_available.then(|| App::NEWER_IMAGE.to_owned()),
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

  /// What the docs say about this app. Whether there is an update changes nothing in it.
  pub fn installed(&self) -> mako_model::Container {
    let listeners = self.active_workloads.used_ports.iter().flat_map(|port| {
      let protocol = match port.protocol.as_str() {
        "udp" => Protocol::Udp,
        _ => Protocol::Tcp,
      };
      port.host_ports.iter().filter_map(move |host| {
        Some(Listener {
          address: host.host_ip.parse().unwrap_or(Ipv4Addr::UNSPECIFIED.into()),
          number: u16::try_from(host.host_port).ok().filter(|number| *number > 0)?,
          program: None,
          protocol,
        })
      })
    });
    let filled = |version: &String| Some(version.clone()).filter(|version| !version.is_empty());
    let program = self.metadata.app_version.as_ref();
    mako_model::Container::default()
      .with_is_running(self.state == AppState::Running)
      .with_name(self.name.clone())
      .with_ports(join(listeners.collect()))
      // Without a version of the program, the revision is the version.
      .with_revision(program.and_then(|_| filled(&self.version)))
      .with_version(filled(program.unwrap_or(&self.version)))
  }
}

/// Bytes a second, not totals.
#[derive(Deserialize)]
struct AppNetwork {
  rx_bytes: f64,
  tx_bytes: f64,
}

/// A port of an app, and where it is on the host.
#[derive(Deserialize)]
struct AppPort {
  host_ports: Vec<HostPort>,
  protocol: String,
}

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

  /// TrueNAS keeps no name of an image for these.
  pub fn installed(&self) -> mako_model::Container {
    let description = self.description.lines().next().map(str::to_owned);
    mako_model::Container::default()
      .with_description(description.filter(|description| !description.is_empty()))
      .with_is_running(self.status.state == AppState::Running)
      .with_name(self.name.clone())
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
  /// Not always a number.
  #[serde(default)]
  temp: Value,
  pub(super) usage: f64,
}

impl Cpu {
  pub fn temperature(&self) -> Option<f64> {
    self.temp.as_f64()
  }
}

#[derive(Deserialize)]
pub struct Disks {
  pub(super) read_bytes: f64,
  pub(super) write_bytes: f64,
}

#[derive(Deserialize)]
struct HostPort {
  #[serde(default)]
  host_ip: String,
  host_port: u32,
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
  /// The name of the CPU.
  #[serde(default)]
  pub(super) model: Option<String>,
  /// The size of the memory in bytes.
  #[serde(default)]
  pub(super) physmem: Option<f64>,
  pub(super) uptime_seconds: f64,
}

#[derive(Default, Deserialize)]
struct Workloads {
  #[serde(default)]
  used_ports: Vec<AppPort>,
}
