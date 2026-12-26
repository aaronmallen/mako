mod filter;
mod gpu;
mod local;
mod remote;

pub use filter::interfaces;
pub use local::Collector;
pub use remote::{Error, Parser, SCRIPT};

const PROCESS_LIMIT: usize = 100;
