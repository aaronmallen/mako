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
pub use quick::Quick;
pub use remote::{Error, Group, Heard, Parser, script};
pub use slower::Slower;

const PROCESS_LIMIT: usize = 100;

/// The name of this computer without its domain, or nothing when it has none.
pub fn computer_name() -> String {
  let name = sysinfo::System::host_name().unwrap_or_default();
  name.split('.').next().unwrap_or_default().to_owned()
}
