//! Runs the built agent as a watcher of other hosts.

use std::{
  fs::File,
  net::SocketAddr,
  path::{Path, PathBuf},
  process::{Child, Command, Stdio},
  time::{Duration, Instant},
};

use mako_model::{
  Condition, Destination, HostSource, Item, ItemId, Rule, RuleHosts, Secret, Service, Setup, WatchedHost,
};
use mako_stand_in::{Reply, Site};

/// An agent that runs until the test ends.
struct Agent {
  log: PathBuf,
  process: Child,
}

impl Agent {
  /// Starts an agent on this folder, with a log of its own beside it.
  fn start(state: &Path, name: &str, change: impl FnOnce(&mut Command)) -> Self {
    let log = state.with_file_name(name);
    let mut command = Command::new(env!("CARGO_BIN_EXE_mako-agent"));
    command
      .env_remove("MAKO_AGENT_WATCH")
      .env("MAKO_AGENT_LISTEN", "127.0.0.1:0")
      .env("MAKO_AGENT_NO_UPDATE", "true")
      .env("MAKO_AGENT_STATE", state)
      .stderr(File::create(&log).unwrap())
      .stdin(Stdio::null());
    change(&mut command);
    Self {
      log,
      process: command.spawn().unwrap(),
    }
  }

  /// Where it takes connections.
  fn address(&self) -> SocketAddr {
    self.wait_for("listens on ");
    let log = self.log();
    let (_, rest) = log.split_once("listens on ").unwrap();
    rest.lines().next().unwrap().trim().parse().unwrap()
  }

  fn log(&self) -> String {
    std::fs::read_to_string(&self.log).unwrap()
  }

  /// Waits until the log has a whole line with this text.
  fn wait_for(&self, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !self
      .log()
      .split_inclusive('\n')
      .any(|line| line.contains(text) && line.ends_with('\n'))
    {
      assert!(Instant::now() < deadline, "no {text:?} in {}", self.log());
      std::thread::sleep(Duration::from_millis(20));
    }
  }
}

impl Drop for Agent {
  fn drop(&mut self) {
    let _ = self.process.kill();
    let _ = self.process.wait();
  }
}

fn id(number: u8) -> ItemId {
  format!("{number:016x}").try_into().unwrap()
}

/// Makes a state folder with the setup of a watcher: one agent, one webhook, and a rule about hosts that are down.
fn prepare(folder: &Path, host: SocketAddr, site: &Site) -> PathBuf {
  let service = Service::Webhook {
    address: Some(Secret::new(site.url())),
    header: None,
  };
  let condition = Condition::HostDown {
    minutes: 1,
  };
  let setup = Setup {
    destinations: vec![Item::new(id(1), Destination::new("Webhook", service))],
    hosts: vec![Item::new(
      id(2),
      WatchedHost::new("box", &host.to_string(), HostSource::Agent),
    )],
    rules: vec![Item::new(
      id(3),
      Rule::new("Down", condition, RuleHosts::Every, vec![id(1)], None),
    )],
    ..Setup::default()
  };
  let state = folder.join("watcher");
  std::fs::create_dir(&state).unwrap();
  let contents = serde_json::json!({ "format": 1, "id": "0".repeat(32), "setup": setup });
  std::fs::write(state.join("watcher.json"), contents.to_string()).unwrap();
  state
}

mod watch {
  use pretty_assertions::assert_eq;

  use super::*;

  #[test]
  fn it_does_nothing_unless_somebody_turned_it_on() {
    let folder = tempfile::tempdir().unwrap();
    let site = Site::http();
    // The site is also the host, so any call at all shows up there.
    let state = prepare(folder.path(), SocketAddr::from(([127, 0, 0, 1], site.port())), &site);
    let file = state.join("watcher.json");
    let before = (
      std::fs::read(&file).unwrap(),
      file.metadata().unwrap().modified().unwrap(),
    );
    let agent = Agent::start(&state, "off", |_| {});
    agent.address();
    std::thread::sleep(Duration::from_secs(3));
    let after = (
      std::fs::read(&file).unwrap(),
      file.metadata().unwrap().modified().unwrap(),
    );
    assert_eq!(after, before);
    assert_eq!(site.requests().len(), 0);
    assert!(!agent.log().contains("the watcher is on"), "{}", agent.log());
  }

  #[test]
  fn it_starts_in_each_way_to_turn_it_on() {
    let ways: [fn(&mut Command); 3] = [
      |command| {
        command.arg("--watch");
      },
      |command| {
        command.args(["run", "--watch"]);
      },
      |command| {
        command.env("MAKO_AGENT_WATCH", "true");
      },
    ];
    for way in ways {
      let folder = tempfile::tempdir().unwrap();
      let state = folder.path().join("state");
      let agent = Agent::start(&state, "log", way);
      agent.wait_for("mako-agent: the watcher is on, with hosts: 0, rules: 0, destinations: 0");
      agent.address();
      assert!(state.join("watcher.json").exists());
    }
  }

  #[test]
  fn it_tells_of_a_host_that_goes_away_and_comes_back() {
    let folder = tempfile::tempdir().unwrap();
    let site = Site::http();
    site.answer([Reply::status(200)]);
    let other = folder.path().join("other");
    let host = Agent::start(&other, "host", |_| {});
    let address = host.address();
    let state = prepare(folder.path(), address, &site);
    let on = |command: &mut Command| {
      command.arg("--watch");
    };
    let watcher = Agent::start(&state, "first", on);
    host.wait_for(" connected");
    drop(host);
    // It takes a whole minute before a host counts as down.
    let deadline = Instant::now() + Duration::from_secs(90);
    while site.requests().is_empty() {
      assert!(Instant::now() < deadline, "no alert came: {}", watcher.log());
      std::thread::sleep(Duration::from_millis(100));
    }
    // The watcher stops as in a crash, and still knows what is open.
    drop(watcher);
    let watcher = Agent::start(&state, "second", on);
    watcher.wait_for("the watcher is on");
    let _host = Agent::start(&other, "again", |command| {
      command.env("MAKO_AGENT_LISTEN", address.to_string());
    });
    let requests = site.wait_for(2);
    let told: Vec<serde_json::Value> = requests
      .iter()
      .map(|request| serde_json::from_slice(&request.body).unwrap())
      .collect();
    let states: Vec<_> = told.iter().map(|body| (&body["state"], &body["host"])).collect();
    assert_eq!(
      serde_json::json!(states),
      serde_json::json!([["started", "box"], ["ended", "box"]])
    );
    assert_eq!(told[0]["id"], told[1]["id"]);
  }

  #[test]
  fn it_watches_from_one_of_two_agents_on_a_folder() {
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path().join("state");
    let on = |command: &mut Command| {
      command.arg("--watch");
    };
    let first = Agent::start(&state, "first", on);
    first.wait_for("the watcher is on");
    let second = Agent::start(&state, "second", on);
    second.wait_for("watching no host and sending no alert, since this agent does not hold its folder");
    second.address();
    assert!(!second.log().contains("the watcher is on"));
    // The next one gets the folder once the first is gone.
    drop(second);
    drop(first);
    Agent::start(&state, "third", on).wait_for("the watcher is on");
  }
}
