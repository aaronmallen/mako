//! Servers on this computer and a search for leaked secrets, for the tests of the other crates.

mod acceptor;
pub mod leaks;
mod releases;
mod request;
mod site;

use std::io::Read;

pub use releases::{Fault, Releases};
pub use request::Received;
pub use site::{Certificate, Reply, Site};

/// Keeps a connection open until the client leaves.
fn wait(mut stream: impl Read) -> std::io::Result<()> {
  std::io::copy(&mut stream, &mut std::io::sink()).map(|_| ())
}
