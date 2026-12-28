//! Runs the built agent, to test what decides whom it trusts.

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::{
  fs::File,
  net::SocketAddr,
  path::{Path, PathBuf},
  process::{Child, Command, Stdio},
  sync::Arc,
  time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use mako_model::{
  ApprovalId, CONNECTION_LABEL, Key, Outcome, Protected, Purpose, Refused, Request, Response, Standing,
};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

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

  /// Where it takes connections.
  fn address(&self) -> SocketAddr {
    let find = || {
      let log = self.log();
      let (_, rest) = log.split_once("listens on ")?;
      rest.split_once('\n')?.0.trim().parse().ok()
    };
    until(|| find().is_some());
    find().unwrap()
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

/// A Mako that is connected and has proven its key.
struct Mako {
  socket: WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>,
}

impl Mako {
  async fn connect(agent: &Agent, state: &Path, key: &Key) -> Self {
    let mut mako = Self::greet(agent, state).await;
    let (_, session) = mako.socket.get_ref().get_ref();
    let connection = session.export_keying_material([0; 32], CONNECTION_LABEL, None).unwrap();
    let proof = key.prove(Purpose::Connect, &connection).unwrap();
    mako
      .say(&Request::Prove {
        key: *key.public(),
        proof,
      })
      .await;
    mako
  }

  async fn greet(agent: &Agent, state: &Path) -> Self {
    let identity = std::fs::read(state.join("identity.json")).unwrap();
    let identity: serde_json::Value = serde_json::from_slice(&identity).unwrap();
    let certificate: Vec<u8> = serde_json::from_value(identity["certificate"].clone()).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate.into()).unwrap();
    #[expect(deprecated, reason = "the same provider as the agent")]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
      .with_safe_default_protocol_versions()
      .unwrap()
      .with_root_certificates(roots)
      .with_no_client_auth();
    let stream = TcpStream::connect(agent.address()).await.unwrap();
    let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
      .connect("mako-agent".try_into().unwrap(), stream)
      .await
      .unwrap();
    let (socket, _) = tokio_tungstenite::client_async("wss://mako-agent/", stream)
      .await
      .unwrap();
    let mut mako = Self {
      socket,
    };
    mako.socket.send(Message::text(r#"{"type":"hello"}"#)).await.unwrap();
    assert!(matches!(mako.hear().await, Response::Welcome { .. }));
    mako
  }

  async fn hear(&mut self) -> Response {
    loop {
      let message = timeout(Duration::from_secs(10), self.socket.next()).await.unwrap();
      if let Message::Text(text) = message.unwrap().unwrap() {
        return serde_json::from_str(&text).unwrap();
      }
    }
  }

  async fn say(&mut self, request: &Request) {
    let text = serde_json::to_string(request).unwrap();
    self.socket.send(Message::text(text)).await.unwrap();
  }

  async fn standing(&mut self) -> Standing {
    loop {
      if let Response::Approval(standing) = self.hear().await {
        return standing;
      }
    }
  }
}

/// What a command wrote, with single spaces in place of line ends, and the code that it ended with.
#[derive(Debug, Eq, PartialEq)]
struct Said {
  code: i32,
  error: String,
  output: String,
}

fn command(state: &Path, args: &[&str]) -> Said {
  let output = Command::new(AGENT)
    .args(args)
    .arg("--state")
    .arg(state)
    .stdin(Stdio::null())
    .output()
    .unwrap();
  let flat = |text: &[u8]| {
    let text = String::from_utf8(text.to_vec()).unwrap();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
  };
  Said {
    code: output.status.code().unwrap(),
    error: flat(&output.stderr),
    output: flat(&output.stdout),
  }
}

/// Writes the list of an agent that approved these before, and starts none.
fn prepare(state: &Path, approved: &[(&str, &Key, &str)]) {
  drop(started(state));
  let approvals: Vec<serde_json::Value> = approved
    .iter()
    .map(|(id, key, name)| serde_json::json!({ "at": 0, "id": id, "key": key.public(), "name": name }))
    .collect();
  let contents = serde_json::json!({ "approvals": approvals });
  let file = state.join("approvals.json");
  std::fs::write(&file, contents.to_string()).unwrap();
  // The agent believes no list that others can write.
  #[cfg(unix)]
  std::fs::set_permissions(&file, PermissionsExt::from_mode(0o600)).unwrap();
}

/// An agent that has opened the way for commands.
fn started(state: &Path) -> Agent {
  let agent = Agent::start(state, "log");
  until(|| agent.log().contains("listens on"));
  until(|| command(state, &["approvals"]).code == 0 || agent.log().contains("no approval"));
  agent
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

mod approvals {
  use pretty_assertions::assert_eq;

  use super::*;

  #[test]
  fn it_lets_no_name_change_the_terminal() {
    let (_folder, state) = state();
    let name = "desk\u{1b}[2J\r\n  9d04b7aa   laptop\u{202e}\u{7}";
    prepare(&state, &[("3fa9c21e", &Key::random().unwrap(), name)]);
    for _agent in [None, Some(started(&state))] {
      let output = Command::new(AGENT).args(["approvals", "--state"]).arg(&state).output();
      let output = String::from_utf8(output.unwrap().stdout).unwrap();
      assert!(!output.contains(|character: char| character != '\n' && character.is_control()));
      assert!(!output.contains('\u{202e}'));
      assert!(output.contains("desk[2J 9d04b7aa laptop"), "{output}");
    }
  }

  #[test]
  fn it_reads_the_file_when_no_agent_holds_the_folder() {
    let (_folder, state) = state();
    let none = command(&state, &["approvals"]);
    assert_eq!((none.code, none.error.as_str()), (0, ""));
    assert!(
      none
        .output
        .starts_with("No Mako is approved on this agent. No agent holds ")
    );
    assert!(!state.exists());
    prepare(&state, &[("3fa9c21e", &Key::random().unwrap(), "desk")]);
    let one = command(&state, &["approvals"]);
    assert_eq!(one.code, 0);
    assert!(one.output.contains("3fa9c21e desk 19") && one.output.contains(" not known "));
    assert!(
      one
        .output
        .contains("This is the list an agent would read at its start.")
    );
  }

  #[test]
  fn it_reports_a_damaged_list_and_leaves_it() {
    let (_folder, state) = state();
    prepare(&state, &[]);
    let file = state.join("approvals.json");
    std::fs::write(&file, "{").unwrap();
    for _agent in [None, Some(started(&state))] {
      for args in [&["approvals"][..], &["revoke", "3fa9c21e"]] {
        let said = command(&state, args);
        assert_eq!((said.code, said.output.as_str()), (1, ""));
        assert!(
          said
            .error
            .contains("is damaged, so the agent treats nobody as approved.")
        );
      }
      assert_eq!(std::fs::read(&file).unwrap(), b"{");
    }
  }

  #[cfg(unix)]
  #[test]
  fn it_works_only_for_the_owner_of_the_folder() {
    // The user who owns this folder of the system is another one, unless root runs the test.
    if Path::new("/").metadata().unwrap().uid() == rustix::process::geteuid().as_raw() {
      return;
    }
    for args in [&["approvals"][..], &["revoke", "3fa9c21e"]] {
      let said = command(Path::new("/"), args);
      assert_eq!(said.code, 1);
      let expected = format!(
        "mako-agent: / belongs to the user root, and these commands work only for that user. Run: sudo -u root \
         mako-agent {}",
        args[0]
      );
      assert_eq!(said.error, expected);
    }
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

mod revoke {
  use pretty_assertions::assert_eq;

  use super::*;

  #[tokio::test(flavor = "multi_thread")]
  async fn it_ends_an_approval_in_the_running_agent() {
    let (_folder, state) = state();
    let (one, two) = (Key::random().unwrap(), Key::random().unwrap());
    prepare(&state, &[("3fa9c21e", &one, "desk"), ("9d04b7aa", &two, "desk")]);
    let agent = started(&state);
    let id: ApprovalId = "3fa9c21e".parse().unwrap();
    let approved = |id| Standing::Approved {
      id,
    };
    let mut mako = Mako::connect(&agent, &state, &one).await;
    assert_eq!(mako.standing().await, approved(id));
    let list = command(&state, &["approvals"]);
    assert_eq!((list.code, list.error.as_str()), (0, ""));
    assert!(list.output.contains(" yes ") && list.output.contains(" no "));
    assert!(list.output.contains("Two are named desk."));
    let mut other = Mako::connect(&agent, &state, &two).await;
    assert_eq!(other.standing().await, approved("9d04b7aa".parse().unwrap()));

    // A near one, a name and no ID at all change nothing.
    for (typed, code) in [("3fa9c21f", 1), ("3fa9", 1), ("desk", 1)] {
      let said = command(&state, &["revoke", typed]);
      assert_eq!((said.code, said.output.as_str()), (code, ""));
      assert_eq!(
        said.error,
        format!("mako-agent: no approval has the ID {typed}. Run mako-agent approvals to see the IDs.")
      );
    }
    assert_eq!(command(&state, &["revoke"]).code, 2);

    let said = command(&state, &["revoke", "3fa9c21e"]);
    let expected = "Took back 3fa9c21e (desk). That Mako is connected and was told. It still sees the stats of this \
                    host.";
    assert_eq!((said.code, said.output.as_str()), (0, expected));
    let heard = timeout(Duration::from_secs(1), mako.standing()).await.unwrap();
    assert_eq!(heard, Standing::NotApproved);
    let request = Request::Protected {
      request: Protected::Unknown,
      ticket: 1,
    };
    mako.say(&request).await;
    let Response::Outcome {
      outcome, ..
    } = mako.hear().await
    else {
      panic!("no answer");
    };
    assert_eq!(outcome, Outcome::Refused(Refused::NotApproved));
    drop(mako);

    // The other one hears nothing, and is still approved.
    other
      .say(&Request::Stream {
        interval_ms: None,
        since: None,
        updates: false,
      })
      .await;
    for _ in 0..3 {
      assert!(!matches!(other.hear().await, Response::Approval(_)));
    }
    drop(other);
    until(|| !command(&state, &["approvals"]).output.contains(" yes "));
    let said = command(&state, &["revoke", "9d04b7aa"]);
    assert!(said.output.contains("That Mako is not connected."));
    let log = agent.log();
    assert_eq!(
      log
        .matches("mako-agent: approval taken back on this host: 3fa9c21e desk\n")
        .count(),
      1
    );
  }

  #[test]
  fn it_says_when_the_agent_cannot_save_that() {
    let (_folder, state) = state();
    prepare(&state, &[("3fa9c21e", &Key::random().unwrap(), "desk")]);
    let agent = started(&state);
    let (file, kept) = (state.join("approvals.json"), state.join("kept"));
    std::fs::rename(&file, &kept).unwrap();
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    for _ in 0..2 {
      let said = command(&state, &["revoke", "3fa9c21e"]);
      assert_eq!(said.code, 1);
      assert!(
        said
          .error
          .contains("took back 3fa9c21e in the running agent, but could not save that: ")
      );
      let list = command(&state, &["approvals"]);
      assert!(list.output.contains("taken back, not saved"));
      assert!(list.output.contains("Run mako-agent revoke 3fa9c21e again."));
    }
    assert!(agent.log().contains(". 3fa9c21e would come back at the next start\n"));
    std::fs::remove_dir_all(&file).unwrap();
    std::fs::rename(&kept, &file).unwrap();
    assert_eq!(command(&state, &["revoke", "3fa9c21e"]).code, 0);
    drop(agent);
    assert!(
      command(&state, &["approvals"])
        .output
        .starts_with("No Mako is approved")
    );
  }

  /// This test holds the folder, as an agent does that hangs.
  #[test]
  fn it_touches_nothing_when_the_agent_hangs() {
    let (_folder, state) = state();
    prepare(&state, &[("3fa9c21e", &Key::random().unwrap(), "desk")]);
    let before = std::fs::read(state.join("approvals.json")).unwrap();
    let lock = File::options().write(true).open(state.join("agent.lock")).unwrap();
    lock.lock().unwrap();
    let said = command(&state, &["revoke", "3fa9c21e"]);
    assert_eq!((said.code, said.output.as_str()), (1, ""));
    let error = "but does not answer. Nothing changed. Stop or restart the agent, then run this again.";
    assert!(said.error.ends_with(error), "{}", said.error);
    assert_eq!(command(&state, &["approvals"]).code, 1);
    assert_eq!(std::fs::read(state.join("approvals.json")).unwrap(), before);
  }

  #[test]
  fn it_works_on_the_file_when_no_agent_holds_the_folder() {
    let (_folder, state) = state();
    let said = command(&state, &["revoke", "3fa9c21e"]);
    assert_eq!(said.code, 1);
    assert!(said.error.contains("no approval has the ID 3fa9c21e.") && said.error.contains(&*state.to_string_lossy()));
    assert!(!state.exists());
    let key = Key::random().unwrap();
    prepare(
      &state,
      &[
        ("3fa9c21e", &key, "desk"),
        ("9d04b7aa", &Key::random().unwrap(), "laptop"),
      ],
    );
    let said = command(&state, &["revoke", "3fa9c21e"]);
    assert_eq!((said.code, said.error.as_str()), (0, ""));
    assert!(said.output.starts_with("Took back 3fa9c21e (desk) in "));
    let list = command(&state, &["approvals"]).output;
    assert!(list.contains("9d04b7aa") && !list.contains("3fa9c21e"));
    let file = state.join("approvals.json");
    std::fs::remove_file(&file).unwrap();
  }

  /// Whatever comes first, the agent has the list from before or after, and the command says which.
  #[test]
  fn it_works_while_an_agent_starts() {
    for step in 0..6 {
      let (_folder, state) = state();
      prepare(&state, &[("3fa9c21e", &Key::random().unwrap(), "desk")]);
      let agent = Agent::start(&state, "log");
      std::thread::sleep(Duration::from_millis(step * 10));
      let said = command(&state, &["revoke", "3fa9c21e"]);
      assert_eq!(said.code, 0, "{said:?}");
      until(|| agent.log().contains("listens on"));
      until(|| {
        let list = command(&state, &["approvals"]);
        assert!(list.output.starts_with("No Mako is approved"), "{list:?}");
        !list.output.contains("No agent holds")
      });
    }
  }
}
