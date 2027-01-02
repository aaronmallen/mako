use getset::{CopyGetters, Getters, WithSetters};
use serde::{Deserialize, Serialize};

use crate::{
  Reading,
  names::{clean_name, clean_reason},
};

#[derive(Clone, CopyGetters, Debug, Default, Deserialize, Getters, PartialEq, Serialize, WithSetters)]
#[getset(set_with = "pub")]
#[serde(default)]
pub struct App {
  #[getset(get_copy = "pub")]
  action_required: bool,
  #[getset(get_copy = "pub")]
  cpu: f64,
  #[getset(get_copy = "pub")]
  disk: Option<DiskUse>,
  #[getset(get_copy = "pub")]
  memory: u64,
  #[getset(get = "pub")]
  name: String,
  /// Bytes a second, down and up.
  #[getset(get_copy = "pub")]
  network: Option<(f64, f64)>,
  #[getset(get_copy = "pub")]
  state: AppState,
  /// The new version, or `NEWER_IMAGE` or `NEWER_VERSION` when TrueNAS says only that there is one.
  #[getset(get = "pub")]
  update: Option<String>,
  #[getset(get = "pub")]
  version: String,
}

impl App {
  pub const NEWER_IMAGE: &str = "newer image";
  pub const NEWER_VERSION: &str = "newer version";

  /// The version that an update brings, when TrueNAS says which one it is.
  pub fn new_version(&self) -> Option<&str> {
    self
      .update
      .as_deref()
      .filter(|update| !update.is_empty() && ![Self::NEWER_IMAGE, Self::NEWER_VERSION].contains(update))
  }

  fn clean_names(&mut self) {
    clean_name(&mut self.name);
    clean_name(&mut self.version);
    self.update.iter_mut().for_each(clean_name);
  }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AppState {
  Crashed,
  Deploying,
  Running,
  #[default]
  Stopped,
  Stopping,
  Suspended,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheType {
  Arc,
  #[default]
  Page,
}

/// What an app or a container moved on disk, in bytes.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskUse {
  /// Bytes read and written a second.
  Rate(f64, f64),
  /// Bytes read and written since it started.
  Total(f64, f64),
}

#[derive(Clone, CopyGetters, Debug, Default, Deserialize, Getters, PartialEq, Serialize, WithSetters)]
#[getset(get_copy = "pub", set_with = "pub")]
pub struct Gpu {
  fan: Option<f64>,
  memory_total: Option<u64>,
  memory_used: Option<u64>,
  #[getset(skip)]
  name: String,
  power: Option<f64>,
  power_limit: Option<f64>,
  temperature: Option<f64>,
  usage: f64,
}

impl Gpu {
  pub fn new(name: impl Into<String>, usage: f64) -> Self {
    Self {
      name: name.into(),
      usage,
      ..Self::default()
    }
  }

  pub fn name(&self) -> &str {
    &self.name
  }
}

#[derive(Clone, CopyGetters, Debug, Deserialize, Getters, PartialEq, Serialize)]
pub struct Interface {
  #[getset(get_copy = "pub")]
  download: f64,
  #[getset(get = "pub")]
  name: String,
  #[getset(get_copy = "pub")]
  upload: f64,
}

impl Interface {
  pub fn new(name: impl Into<String>, download: f64, upload: f64) -> Self {
    Self {
      download,
      name: name.into(),
      upload,
    }
  }
}

/// The round trip measured by the reader of a host.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Latency {
  Busy,
  Local,
  Milliseconds(f64),
  NoAnswer,
  #[default]
  Pending,
}

#[derive(Clone, Copy, CopyGetters, Debug, Default, Deserialize, PartialEq, Serialize, WithSetters)]
#[getset(get_copy = "pub", set_with = "pub")]
#[serde(default)]
pub struct Memory {
  /// What the ZFS cache could still grow by.
  arc_free: Option<u64>,
  cache: CacheType,
  cached: u64,
  swap_total: u64,
  swap_used: u64,
  total: u64,
  used: u64,
}

impl Memory {
  pub fn free(&self) -> u64 {
    self.total.saturating_sub(self.used).saturating_sub(self.cached)
  }
}

#[derive(Clone, CopyGetters, Debug, Deserialize, Getters, PartialEq, Serialize)]
pub struct Process {
  #[getset(get_copy = "pub")]
  cpu: f64,
  #[getset(get_copy = "pub")]
  memory: u64,
  #[getset(get = "pub")]
  name: String,
  #[getset(get_copy = "pub")]
  pid: u32,
  #[getset(get = "pub")]
  user: String,
}

impl Process {
  pub fn busiest(mut processes: Vec<Self>, limit: usize) -> Vec<Self> {
    processes.sort_by_key(|process| std::cmp::Reverse(process.memory));
    let split = limit.min(processes.len());
    processes[split..].sort_by(|left, right| right.cpu.total_cmp(&left.cpu));
    processes.truncate(split.saturating_add(limit));
    processes.sort_by(|left, right| right.cpu.total_cmp(&left.cpu).then_with(|| left.pid.cmp(&right.pid)));
    processes
  }

  pub fn new(pid: u32, name: impl Into<String>, user: impl Into<String>, cpu: f64, memory: u64) -> Self {
    Self {
      cpu,
      memory,
      name: name.into(),
      pid,
      user: user.into(),
    }
  }
}

#[derive(Clone, CopyGetters, Debug, Default, Deserialize, Getters, PartialEq, Serialize, WithSetters)]
#[getset(set_with = "pub")]
#[serde(default)]
pub struct Snapshot {
  /// Whether `tasks` holds the app list of the host. Until TrueNAS has sent it, the list there is empty.
  apps_known: bool,
  #[getset(get_copy = "pub")]
  at: i64,
  /// Whether the host can say that an app needs action, which TrueNAS does from version 27 on.
  #[getset(get_copy = "pub")]
  can_need_action: bool,
  /// Absent on a host that does not run containers beside its apps.
  #[getset(get = "pub")]
  containers: Option<Vec<App>>,
  #[getset(get_copy = "pub")]
  core_count: usize,
  /// In °C, one for each of `cores` and in the same order. Empty on a host that reports none for each core.
  #[getset(get = "pub")]
  #[serde(skip_serializing_if = "Vec::is_empty")]
  core_temperatures: Vec<Option<f64>>,
  #[getset(get = "pub")]
  cores: Vec<f64>,
  #[getset(get_copy = "pub")]
  cpu: f64,
  /// The highest of the temperature of the whole CPU and those of its cores.
  #[getset(get_copy = "pub")]
  cpu_temperature: Option<f64>,
  #[getset(get_copy = "pub")]
  disk_read: Option<f64>,
  #[getset(get_copy = "pub")]
  disk_write: Option<f64>,
  #[getset(get = "pub")]
  gpus: Vec<Gpu>,
  /// Whether `gpus` is empty only because no reading of them has come yet.
  #[getset(get_copy = "pub")]
  #[serde(skip_serializing_if = "std::ops::Not::not")]
  gpus_pending: bool,
  #[getset(get = "pub")]
  interfaces: Vec<Interface>,
  #[getset(get_copy = "pub")]
  #[serde(skip)]
  latency: Latency,
  #[getset(get_copy = "pub")]
  load: Option<[f64; 3]>,
  #[getset(get_copy = "pub")]
  memory: Memory,
  #[getset(get = "pub")]
  tasks: Tasks,
  /// The same as `gpus_pending` for `tasks`, and for the temperatures and the volumes, which come with them.
  #[getset(get_copy = "pub")]
  #[serde(skip_serializing_if = "std::ops::Not::not")]
  tasks_pending: bool,
  /// Whether an agent left out `tasks` and `containers`, since it has not approved this Mako. They do not come later
  /// unless it does.
  #[getset(get_copy = "pub")]
  #[serde(skip_serializing_if = "std::ops::Not::not")]
  tasks_withheld: bool,
  /// Why an agent at 26.12.1 could not update itself. Later ones wait for an order and never say this.
  #[getset(get = "pub")]
  update_error: Option<String>,
  #[getset(get_copy = "pub")]
  uptime: u64,
  #[getset(get = "pub")]
  volumes: Vec<Volume>,
}

impl Snapshot {
  /// How many apps have an update and how many need action. One app can count in both.
  pub fn app_counts(&self) -> (usize, usize) {
    let Tasks::Apps(apps) = &self.tasks else {
      return (0, 0);
    };
    let updates = apps.iter().filter(|app| app.update.is_some()).count();
    (updates, apps.iter().filter(|app| app.action_required).count())
  }

  /// The apps, or nothing while the host has not sent its list yet and on a host that has no apps.
  pub fn apps(&self) -> Option<&[App]> {
    match &self.tasks {
      Tasks::Apps(apps) if self.apps_known => Some(apps),
      _ => None,
    }
  }

  /// What an agent sends of this to a Mako that it has not approved. It names every field, so that a new one does not
  /// build before somebody has sorted it here.
  #[must_use]
  pub fn basics(&self) -> Self {
    let Self {
      apps_known: _,
      at,
      can_need_action: _,
      containers: _,
      core_count,
      core_temperatures,
      cores,
      cpu,
      cpu_temperature,
      disk_read,
      disk_write,
      gpus,
      gpus_pending,
      interfaces,
      latency,
      load,
      memory,
      tasks: _,
      tasks_pending,
      tasks_withheld: _,
      // It can name a path.
      update_error: _,
      uptime,
      volumes,
    } = self;
    Self {
      apps_known: false,
      at: *at,
      can_need_action: false,
      containers: None,
      core_count: *core_count,
      core_temperatures: core_temperatures.clone(),
      cores: cores.clone(),
      cpu: *cpu,
      cpu_temperature: *cpu_temperature,
      disk_read: *disk_read,
      disk_write: *disk_write,
      gpus: gpus.clone(),
      gpus_pending: *gpus_pending,
      interfaces: interfaces.clone(),
      latency: *latency,
      load: *load,
      memory: *memory,
      tasks: Tasks::default(),
      // The temperatures and the volumes wait for it too.
      tasks_pending: *tasks_pending,
      tasks_withheld: true,
      update_error: None,
      uptime: *uptime,
      volumes: volumes.clone(),
    }
  }

  pub fn busiest_gpu(&self) -> Option<&Gpu> {
    self
      .gpus
      .iter()
      .max_by(|left, right| left.usage.total_cmp(&right.usage))
  }

  pub fn reading(&self) -> Reading {
    // `sum` gives -0 for a host without interfaces.
    let sum = |rate: fn(&Interface) -> f64| self.interfaces.iter().map(rate).fold(0.0, |total, rate| total + rate);
    // A host can say any size, and the sum of two may not fit in 64 bits.
    let bytes = |size: fn(&Volume) -> u64| self.volumes.iter().map(|volume| u128::from(size(volume))).sum();
    Reading::default()
      .with_at(self.at)
      .with_cpu(Some(self.cpu))
      .with_disk(percent(bytes(Volume::used), bytes(Volume::total)))
      .with_download(Some(sum(Interface::download)))
      .with_gpu(self.busiest_gpu().map(Gpu::usage))
      .with_latency(match self.latency {
        Latency::Milliseconds(ms) => Some(ms),
        _ => None,
      })
      .with_load(self.load.map(|[one, ..]| one))
      .with_memory(percent(self.memory.used.into(), self.memory.total.into()))
      .with_upload(Some(sum(Interface::upload)))
  }

  /// Makes each name that the host sent one short line. Two names that differ stay two, and one that is fine stays as it
  /// is.
  #[must_use]
  pub fn with_clean_names(mut self) -> Self {
    match &mut self.tasks {
      Tasks::Apps(apps) => apps.iter_mut().for_each(App::clean_names),
      Tasks::Processes(processes) => {
        for process in processes {
          clean_name(&mut process.name);
          clean_name(&mut process.user);
        }
      }
    }
    self.containers.iter_mut().flatten().for_each(App::clean_names);
    self.gpus.iter_mut().for_each(|gpu| clean_name(&mut gpu.name));
    self
      .interfaces
      .iter_mut()
      .for_each(|interface| clean_name(&mut interface.name));
    self.update_error.iter_mut().for_each(clean_reason);
    self.volumes.iter_mut().for_each(|volume| clean_name(&mut volume.name));
    self
  }

  /// Takes the temperature of the whole CPU and that of each core. One that is zero or not a number counts as none.
  pub fn with_temperatures(self, cpu: Option<f64>, mut cores: Vec<Option<f64>>) -> Self {
    let real = |value: &f64| value.is_finite() && *value > 0.0;
    for core in &mut cores {
      *core = core.filter(real);
    }
    if cores.iter().all(Option::is_none) {
      cores.clear();
    }
    let highest = cores
      .iter()
      .copied()
      .chain([cpu.filter(real)])
      .flatten()
      .reduce(f64::max);
    self.with_core_temperatures(cores).with_cpu_temperature(highest)
  }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "items")]
pub enum Tasks {
  Apps(Vec<App>),
  Processes(Vec<Process>),
}

impl Default for Tasks {
  fn default() -> Self {
    Self::Processes(Vec::new())
  }
}

#[derive(Clone, CopyGetters, Debug, Deserialize, Getters, PartialEq, Serialize)]
pub struct Volume {
  #[getset(get = "pub")]
  name: String,
  #[getset(get_copy = "pub")]
  total: u64,
  #[getset(get_copy = "pub")]
  used: u64,
}

impl Volume {
  pub fn new(name: impl Into<String>, used: u64, total: u64) -> Self {
    Self {
      name: name.into(),
      total,
      used,
    }
  }

  pub fn percent(&self) -> f64 {
    percent(self.used.into(), self.total.into()).unwrap_or_default()
  }
}

fn percent(part: u128, whole: u128) -> Option<f64> {
  (whole > 0).then(|| (part as f64 / whole as f64 * 100.0).min(100.0))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod process {
    use super::*;

    mod busiest {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_top_processes_by_cpu_and_by_memory() {
        let processes = vec![
          Process::new(1, "idle", "root", 0.0, 1),
          Process::new(2, "hungry", "root", 0.0, 900),
          Process::new(3, "busy", "root", 80.0, 2),
        ];
        let pids: Vec<u32> = Process::busiest(processes, 1).iter().map(Process::pid).collect();
        assert_eq!(pids, [3, 2]);
      }
    }
  }

  mod snapshot {
    use super::*;

    mod apps {
      use pretty_assertions::assert_eq;
      use serde_json::Value;

      use super::*;

      /// A snapshot as 26.12.2 wrote it, before a host could say that its apps are not known.
      const SECOND_RELEASE: &str = r#"{
        "at": 5,
        "containers": [
          {"action_required": false, "cpu": 1.5, "disk": {"rate": [1.0, 2.0]}, "memory": 7, "name": "dev",
            "network": null, "state": "SUSPENDED", "update": null, "version": "Debian 13"}
        ],
        "core_count": 1,
        "cores": [3.5],
        "cpu": 3.5,
        "cpu_temperature": 45.0,
        "disk_read": 10.0,
        "disk_write": 20.0,
        "gpus": [
          {"fan": 30.0, "memory_total": 8, "memory_used": 4, "name": "card", "power": 90.0, "power_limit": 200.0,
            "temperature": 50.0, "usage": 12.5}
        ],
        "interfaces": [{"download": 7.0, "name": "eno1", "upload": 3.0}],
        "load": [1.5, 1.0, 0.5],
        "memory": {"arc_free": 1, "cache": "arc", "cached": 2, "swap_total": 4, "swap_used": 3, "total": 9, "used": 5},
        "tasks": {
          "type": "apps",
          "items": [
            {"action_required": true, "cpu": 2.5, "disk": {"total": [9.0, 4.0]}, "memory": 64, "name": "photos",
              "network": [150.0, 50.0], "state": "RUNNING", "update": "0.9.1", "version": "0.9.0"}
          ]
        },
        "update_error": "no room",
        "uptime": 120,
        "volumes": [{"name": "tank", "total": 100, "used": 40}]
      }"#;

      /// Whether `new` has all that `old` has. It may have more fields.
      fn has_all(new: &Value, old: &Value) -> bool {
        match (new, old) {
          (Value::Object(new), Value::Object(old)) => old
            .iter()
            .all(|(name, old)| new.get(name).is_some_and(|new| has_all(new, old))),
          (Value::Array(new), Value::Array(old)) => {
            new.len() == old.len() && new.iter().zip(old).all(|(new, old)| has_all(new, old))
          }
          _ => new == old,
        }
      }

      #[test]
      fn it_reads_a_snapshot_from_before_it_and_the_other_way_round() {
        let read: Snapshot = serde_json::from_str(SECOND_RELEASE).unwrap();
        assert_eq!((read.apps(), read.can_need_action()), (None, false));
        let new = read.with_apps_known(true).with_can_need_action(true);
        assert_eq!(new.apps().unwrap()[0].name(), "photos");
        let old: Value = serde_json::from_str(SECOND_RELEASE).unwrap();
        let written = serde_json::to_value(&new).unwrap();
        assert!(has_all(&written, &old), "{written:#}");
      }

      #[test]
      fn it_tells_a_list_that_has_not_arrived_from_an_empty_one() {
        let snapshot = Snapshot::default().with_tasks(Tasks::Apps(Vec::new()));
        assert_eq!(snapshot.apps(), None);
        assert_eq!(snapshot.with_apps_known(true).apps(), Some(&[][..]));
        assert_eq!(Snapshot::default().with_apps_known(true).apps(), None);
      }
    }

    mod basics {
      use std::collections::BTreeSet;

      use pretty_assertions::assert_eq;
      use serde_json::{Value, json};

      use super::*;

      /// The names of all fields, also of those inside others.
      fn names(value: &Value, found: &mut BTreeSet<String>) {
        match value {
          Value::Array(items) => items.iter().for_each(|item| names(item, found)),
          Value::Object(fields) => fields.iter().for_each(|(name, value)| {
            found.insert(name.clone());
            names(value, found);
          }),
          _ => {}
        }
      }

      /// `Snapshot::basics` does not build without a new field of its own. This also finds one inside another field, and
      /// one that `basics` lets through: it is in neither list below. `Debug` names it even when it is left out of the
      /// JSON for being empty.
      #[test]
      fn it_sorts_every_field() {
        let open = json!({
          "at": 5,
          "core_count": 1,
          "core_temperatures": [45.0],
          "cores": [3.5],
          "cpu": 3.5,
          "cpu_temperature": 45.0,
          "disk_read": 10.0,
          "disk_write": 20.0,
          "gpus": [
            {"fan": 30.0, "memory_total": 8, "memory_used": 4, "name": "card", "power": 90.0, "power_limit": 200.0,
              "temperature": 50.0, "usage": 12.5}
          ],
          "gpus_pending": true,
          "interfaces": [{"download": 7.0, "name": "eno1", "upload": 3.0}],
          "load": [1.5, 1.0, 0.5],
          "memory": {"arc_free": 1, "cache": "arc", "cached": 2, "swap_total": 4, "swap_used": 3, "total": 9, "used": 5},
          "tasks_pending": true,
          "uptime": 120,
          "volumes": [{"name": "tank", "total": 100, "used": 40}],
        });
        let app = json!({"action_required": true, "cpu": 2.5, "disk": null, "memory": 64, "name": "photos",
          "network": null, "state": "RUNNING", "update": "0.9.1", "version": "0.9.0"});
        let process = json!({"cpu": 1.0, "memory": 2, "name": "sshd", "pid": 7, "user": "sam"});
        // Each guarded field, and what goes out in its place.
        let guarded = [
          ("apps_known", json!(true), json!(false)),
          ("can_need_action", json!(true), json!(false)),
          ("containers", json!([app]), Value::Null),
          (
            "tasks",
            json!({"type": "processes", "items": [process]}),
            json!({"type": "processes", "items": []}),
          ),
          ("tasks_withheld", json!(true), json!(true)),
          ("update_error", json!("no room in /srv"), Value::Null),
        ];
        let (mut full, mut expected) = (open.clone(), open);
        for (name, value, kept) in guarded {
          full[name] = value;
          expected[name] = kept;
        }
        let snapshot: Snapshot = serde_json::from_value(full.clone()).unwrap();
        assert_eq!(serde_json::to_value(&snapshot).unwrap(), full);
        // It never leaves the reader of the host.
        let mut sorted = BTreeSet::from(["latency".to_owned()]);
        names(&full, &mut sorted);
        let printed = format!("{snapshot:#?}");
        let fields = printed
          .lines()
          .filter_map(|line| line.trim().split_once(": "))
          .map(|(name, _)| name);
        let new: Vec<_> = fields.filter(|name| !sorted.contains(*name)).collect();
        assert_eq!(new, Vec::<&str>::new());
        assert_eq!(serde_json::to_value(snapshot.basics()).unwrap(), expected);
      }

      #[test]
      fn it_says_that_tasks_are_left_out_and_not_that_they_come() {
        let whole = Snapshot::default();
        assert!(!serde_json::to_string(&whole).unwrap().contains("withheld"));
        let basics = whole.basics();
        assert!(basics.tasks_withheld() && !basics.tasks_pending());
      }
    }

    mod core_temperatures {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_is_written_only_for_a_host_that_has_them() {
        let whole = serde_json::to_string(&Snapshot::default()).unwrap();
        assert!(!whole.contains("core_temperatures"), "{whole}");
        assert_eq!(serde_json::from_str::<Snapshot>(&whole).unwrap(), Snapshot::default());
        let some = Snapshot::default().with_core_temperatures(vec![Some(40.5), None]);
        let written = serde_json::to_string(&some).unwrap();
        assert!(written.contains(r#""core_temperatures":[40.5,null]"#), "{written}");
        assert_eq!(serde_json::from_str::<Snapshot>(&written).unwrap(), some);
      }
    }

    mod gpus_pending {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_is_written_only_while_something_has_not_come() {
        let whole = serde_json::to_string(&Snapshot::default()).unwrap();
        assert!(!whole.contains("pending"), "{whole}");
        let read: Snapshot = serde_json::from_str(&whole).unwrap();
        assert!(!read.gpus_pending() && !read.tasks_pending());
        let early = Snapshot::default().with_gpus_pending(true).with_tasks_pending(true);
        let written = serde_json::to_string(&early).unwrap();
        assert_eq!(serde_json::from_str::<Snapshot>(&written).unwrap(), early);
      }
    }

    mod reading {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_latency_only_on_this_side_of_the_connection() {
        let snapshot = Snapshot::default().with_latency(Latency::Milliseconds(12.5));
        assert_eq!(snapshot.reading().latency(), Some(12.5));
        assert!(!serde_json::to_string(&snapshot).unwrap().contains("latency"));
        assert!(!serde_json::to_string(&snapshot.reading()).unwrap().contains("latency"));
      }

      #[test]
      fn it_leaves_out_what_a_host_does_not_report() {
        let reading = Snapshot::default().reading();
        assert_eq!(reading.gpu(), None);
        assert_eq!(reading.load(), None);
        assert_eq!(reading.disk(), None);
      }

      #[test]
      fn it_reads_no_traffic_as_zero_without_a_minus() {
        let reading = Snapshot::default().reading();
        let rates = [reading.download(), reading.upload()];
        assert_eq!(rates.map(|rate| rate.unwrap().to_string()), ["0", "0"]);
      }

      #[test]
      fn it_sums_the_largest_volumes() {
        const HALF: u64 = 1 << 63;

        for (used, percent) in [(HALF / 2, 50.0), (HALF, 100.0)] {
          let volumes = ["a", "b"].map(|name| Volume::new(name, used, HALF));
          let reading = Snapshot::default().with_volumes(volumes.into()).reading();
          assert_eq!(reading.disk(), Some(percent));
        }
        let empty = Snapshot::default().with_volumes(vec![Volume::new("a", 0, 0)]);
        assert_eq!(empty.reading().disk(), None);
      }

      #[test]
      fn it_sums_volumes_and_interfaces_and_takes_the_busiest_gpu() {
        let reading = Snapshot::default()
          .with_volumes(vec![Volume::new("/", 25, 100), Volume::new("/media", 125, 200)])
          .with_interfaces(vec![
            Interface::new("eth0", 10.0, 1.0),
            Interface::new("wlan0", 5.0, 2.0),
          ])
          .with_gpus(vec![Gpu::new("small", 12.0), Gpu::new("big", 70.0)])
          .reading();
        assert_eq!(reading.disk(), Some(50.0));
        assert_eq!(reading.download(), Some(15.0));
        assert_eq!(reading.upload(), Some(3.0));
        assert_eq!(reading.gpu(), Some(70.0));
      }
    }

    mod with_clean_names {
      use pretty_assertions::assert_eq;
      use serde_json::{Value, json};

      use super::*;

      const MARKED: &str = "na\n\u{202e}me";

      fn snapshot(name: &str) -> Value {
        let app = json!({"name": name, "update": name, "version": name});
        json!({
          "containers": [app],
          "gpus": [{"name": name, "usage": 1.0}],
          "interfaces": [{"download": 7.0, "name": name, "upload": 3.0}],
          "tasks": {"type": "apps", "items": [app]},
          "update_error": name,
          "volumes": [{"name": name, "total": 100, "used": 40}],
        })
      }

      #[test]
      fn it_cleans_every_name() {
        let processes = json!({"tasks": {"type": "processes", "items": [
          {"cpu": 1.0, "memory": 2, "name": MARKED, "pid": 7, "user": MARKED}
        ]}});
        for (sent, count) in [(snapshot(MARKED), 10), (processes, 2)] {
          let sent: Snapshot = serde_json::from_value(sent).unwrap();
          let text = serde_json::to_string(&sent.with_clean_names()).unwrap();
          assert!(!text.contains("\\n") && !text.contains('\u{202e}'), "{text}");
          assert_eq!(text.matches("\"na me").count(), count, "{text}");
        }
      }

      #[test]
      fn it_leaves_names_that_are_fine() {
        for name in ["tank", " two  spaces "] {
          let sent: Snapshot = serde_json::from_value(snapshot(name)).unwrap();
          assert_eq!(sent.clone().with_clean_names(), sent);
        }
      }
    }

    mod with_temperatures {
      use pretty_assertions::assert_eq;

      use super::*;

      fn read(cpu: Option<f64>, cores: &[Option<f64>]) -> (Option<f64>, Vec<Option<f64>>) {
        let snapshot = Snapshot::default().with_temperatures(cpu, cores.to_vec());
        (snapshot.cpu_temperature(), snapshot.core_temperatures().clone())
      }

      #[test]
      fn it_counts_a_reading_that_cannot_be_as_none() {
        let cores = [Some(0.0), Some(f64::NAN), Some(50.0), Some(f64::INFINITY), None];
        assert_eq!(
          read(Some(f64::NAN), &cores),
          (Some(50.0), vec![None, None, Some(50.0), None, None])
        );
        assert_eq!(read(Some(0.0), &[Some(0.0), None]), (None, Vec::new()));
      }

      #[test]
      fn it_takes_the_highest_of_the_whole_and_the_cores() {
        let cores = [Some(50.0), Some(60.0)];
        assert_eq!(read(Some(55.0), &cores).0, Some(60.0));
        assert_eq!(read(Some(65.0), &cores).0, Some(65.0));
        assert_eq!(read(None, &cores).0, Some(60.0));
        assert_eq!(read(Some(51.0), &[]), (Some(51.0), Vec::new()));
      }
    }
  }
}
