//! Runs the built agent, to test what decides whom it trusts.

use std::{
  fs::File,
  path::{Path, PathBuf},
  process::{Child, Command, Stdio},
  time::{Duration, Instant},
};

const AGENT: &str = env!("CARGO_BIN_EXE_mako-agent");

/// An agent that runs until the test ends.
struct Agent {
  log: PathBuf,
  process: Child,
}

impl Agent {
  /// Starts an agent on this folder, and keeps its log beside it.
  fn start(state: &Path, name: &str) -> Self {
    let log = state.with_file_name(name);
    let process = Command::new(AGENT)
      .args(["run", "--no-update", "--listen", "127.0.0.1:0", "--state"])
      .arg(state)
      .stderr(File::create(&log).unwrap())
      .stdin(Stdio::null())
      .spawn()
      .unwrap();
    Self {
      log,
      process,
    }
  }

  fn log(&self) -> String {
    std::fs::read_to_string(&self.log).unwrap()
  }
}

impl Drop for Agent {
  fn drop(&mut self) {
    let _ = self.process.kill();
    let _ = self.process.wait();
  }
}

/// A folder with a space and letters outside ASCII, which no agent has used yet.
fn state() -> (tempfile::TempDir, PathBuf) {
  let folder = tempfile::Builder::new().prefix("mako lab é").tempdir().unwrap();
  let state = folder.path().join("the state");
  (folder, state)
}

fn until(is_done: impl Fn() -> bool) {
  let deadline = Instant::now() + Duration::from_secs(60);
  while !is_done() {
    assert!(Instant::now() < deadline, "it took too long");
    std::thread::sleep(Duration::from_millis(20));
  }
}

mod folder {
  use super::*;

  #[test]
  fn it_goes_to_one_agent_and_then_to_the_next() {
    const REFUSAL: &str = "offering no approval: another agent holds ";
    let (_folder, state) = state();
    // The system takes the folder back from the first two when they are killed.
    for _ in 0..2 {
      let agents = ["first", "second"].map(|name| Agent::start(&state, name));
      until(|| agents.iter().any(|agent| agent.log().contains(REFUSAL)));
      let refusals = agents
        .iter()
        .filter(|agent| agent.log().contains("offering no approval"));
      assert_eq!(refusals.count(), 1);
      for agent in &agents {
        assert!(agent.log().contains("listens on"));
      }
    }
  }
}
