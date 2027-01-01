mod cores;
mod fast;
mod filter;
mod gpu;
pub mod inventory;
mod local;
#[cfg(all(test, unix))]
mod pipe;
mod quick;
mod remote;
mod slower;

pub use fast::read_fast;
pub use filter::interfaces;
pub use local::Collector;
use mako_model::Snapshot;
pub use quick::Quick;
pub use remote::{Error, Group, Heard, Parser, script};
pub use slower::Slower;

const PROCESS_LIMIT: usize = 100;

/// The name of this computer without its domain, or nothing when it has none.
pub fn computer_name() -> String {
  let name = sysinfo::System::host_name().unwrap_or_default();
  name.split('.').next().unwrap_or_default().to_owned()
}

/// Puts what only a slow reading has into the quick numbers, or says that it has not come yet.
pub(crate) fn with_slow(snapshot: Snapshot, slow: Option<&Snapshot>) -> Snapshot {
  // A core can come or go between the two readings, and a container can see only some of them. Nothing tells then which
  // temperature belongs to which core.
  let core_temperatures = slow
    .map(|slow| slow.core_temperatures().clone())
    .filter(|temperatures| temperatures.len() == snapshot.cores().len())
    .unwrap_or_default();
  let snapshot = snapshot.with_tasks_pending(slow.is_none());
  match slow {
    None => snapshot,
    Some(slow) => snapshot
      .with_core_temperatures(core_temperatures)
      .with_cpu_temperature(slow.cpu_temperature())
      .with_tasks(slow.tasks().clone())
      .with_volumes(slow.volumes().clone()),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod with_slow {
    use mako_model::{Gpu, Process, Tasks, Volume};
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_changes_only_what_a_slow_reading_has() {
      let quick = Snapshot::default()
        .with_cpu(12.0)
        .with_gpus(vec![Gpu::new("card", 12.0)])
        .with_gpus_pending(true)
        .with_uptime(7);
      let slow = Snapshot::default()
        .with_cpu(99.0)
        .with_cpu_temperature(Some(45.0))
        .with_tasks(Tasks::Processes(vec![Process::new(1, "init", "root", 0.0, 9)]))
        .with_uptime(99)
        .with_volumes(vec![Volume::new("/", 40, 100)]);
      assert_eq!(
        super::super::with_slow(quick.clone(), None),
        quick.clone().with_tasks_pending(true)
      );
      assert_eq!(
        super::super::with_slow(quick.clone().with_tasks_pending(true), Some(&slow)),
        quick
          .with_cpu_temperature(Some(45.0))
          .with_tasks(slow.tasks().clone())
          .with_tasks_pending(false)
          .with_volumes(slow.volumes().clone())
      );
    }

    #[test]
    fn it_leaves_out_temperatures_of_other_cores() {
      let slow = Snapshot::default().with_temperatures(None, vec![Some(40.0), Some(45.0)]);
      let read = |cores: usize| {
        let quick = Snapshot::default().with_cores(vec![1.0; cores]);
        super::super::with_slow(quick, Some(&slow))
      };
      assert_eq!(read(2).core_temperatures(), slow.core_temperatures());
      assert_eq!(read(1).core_temperatures(), &[]);
      assert_eq!(read(1).cpu_temperature(), Some(45.0));
    }
  }
}
