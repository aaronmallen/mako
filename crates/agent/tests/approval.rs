//! Runs the built agent, to test what decides whom it trusts.

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::{
  collections::BTreeMap,
  fs::File,
  io::{BufRead, BufReader, Read, Write},
  net::SocketAddr,
  path::{Path, PathBuf},
  process::{Child, Command, Stdio},
  sync::{Arc, Condvar, Mutex},
  thread::JoinHandle,
  time::Duration,
};

use futures_util::{SinkExt, StreamExt, stream::SplitSink};
use mako_model::{
  ApprovalId, Asking, CONNECTION_LABEL, Code, Ending, Introduction, Key, Outcome, Protected, Purpose, Refused, Request,
  Response, Standing, Tasks,
};
use tokio::{net::TcpStream, sync::mpsc, task::JoinSet, time::timeout};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

const AGENT: &str = env!("CARGO_BIN_EXE_mako-agent");
/// Only ends a test that hangs.
const LIMIT: Duration = Duration::from_secs(60);

/// What each agent wrote so far, by the ID of its process, and the sign that one wrote more.
static LOGS: (Mutex<BTreeMap<u32, String>>, Condvar) = (Mutex::new(BTreeMap::new()), Condvar::new());

/// An agent that runs until the test ends.
struct Agent {
  process: Child,
  reader: Option<JoinHandle<()>>,
}

impl Agent {
  /// Starts an agent on this folder, and keeps what it writes.
  fn start(state: &Path) -> Self {
    let mut process = Command::new(AGENT)
      .args([
        "run",
        "--no-inventory",
        "--no-update",
        "--listen",
        "127.0.0.1:0",
        "--state",
      ])
      .arg(state)
      .stderr(Stdio::piped())
      .stdin(Stdio::null())
      .spawn()
      .unwrap();
    let (id, mut log) = (process.id(), BufReader::new(process.stderr.take().unwrap()));
    let reader = std::thread::spawn(move || {
      let mut line = String::new();
      while log.read_line(&mut line).is_ok_and(|length| length > 0) {
        *LOGS.0.lock().unwrap().entry(id).or_default() += &std::mem::take(&mut line);
        LOGS.1.notify_all();
      }
    });
    Self {
      process,
      reader: Some(reader),
    }
  }

  /// Where it takes connections.
  fn address(&self) -> SocketAddr {
    let log = self.until_it_says("listens on ");
    let (_, rest) = log.split_once("listens on ").unwrap();
    rest.split_once('\n').unwrap().0.trim().parse().unwrap()
  }

  /// Stops it, and gives all that it wrote.
  fn end(mut self) -> String {
    self.stop();
    self.reader.take().unwrap().join().unwrap();
    LOGS.0.lock().unwrap().remove(&self.process.id()).unwrap_or_default()
  }

  fn stop(&mut self) {
    // Windows leaves the programs that the agent started, such as its look at this computer.
    #[cfg(windows)]
    let _ = Command::new("taskkill")
      .args(["/F", "/T", "/PID", &self.process.id().to_string()])
      .output();
    let _ = self.process.kill();
    let _ = self.process.wait();
  }

  /// Waits until it has written this, and gives all that it wrote so far.
  fn until_it_says(&self, text: &str) -> String {
    let id = self.process.id();
    let logs = until(|logs| logs.get(&id).is_some_and(|log| log.contains(text)));
    logs[&id].clone()
  }

  /// Waits until it answers connections. Before that it has read its list, and holds the folder or says why not.
  fn until_it_serves(&self) {
    let mut stream = std::net::TcpStream::connect(self.address()).unwrap();
    stream.set_read_timeout(Some(LIMIT)).unwrap();
    // This is no greeting, so the agent ends the connection as soon as it looks at it.
    stream.write_all(&[0; 16]).unwrap();
    if let Err(error) = stream.read_to_end(&mut Vec::new()) {
      assert!(!is_late(&error), "the agent does not serve");
    }
  }
}

impl Drop for Agent {
  fn drop(&mut self) {
    self.stop();
  }
}

/// A Mako that is connected and has proven its key.
struct Mako {
  /// Reads for as long as this Mako is there. The agent drops one that answers no ping.
  _reader: JoinSet<()>,
  /// The bytes that this connection alone has.
  connection: [u8; 32],
  said: mpsc::UnboundedReceiver<String>,
  socket: SplitSink<WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>, Message>,
}

impl Mako {
  /// Asks for approval and waits until the agent lists that.
  async fn ask(agent: &Agent, state: &Path, name: &str) -> Petition {
    let key = Key::random().unwrap();
    let mut mako = Self::greet(agent, state).await;
    let introduction = Introduction::new(*key.public(), name).unwrap();
    let commitment = introduction.commitment();
    mako
      .say(&Request::Ask {
        commitment,
      })
      .await;
    let Asking::Answered {
      id,
      random,
    } = mako.asking().await
    else {
      panic!("no number");
    };
    let code = introduction.code(&mako_model::fingerprint(&certificate(state)), &random);
    let proof = key.prove(Purpose::Ask, &mako.connection).unwrap();
    mako
      .say(&Request::Introduce {
        introduction,
        proof,
      })
      .await;
    assert!(matches!(mako.asking().await, Asking::Waits { .. }));
    Petition {
      code,
      id,
      key,
      mako,
    }
  }

  async fn connect(agent: &Agent, state: &Path, key: &Key) -> Self {
    let mut mako = Self::greet(agent, state).await;
    let proof = key.prove(Purpose::Connect, &mako.connection).unwrap();
    mako
      .say(&Request::Prove {
        key: *key.public(),
        proof,
      })
      .await;
    mako
  }

  async fn greet(agent: &Agent, state: &Path) -> Self {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate(state).into()).unwrap();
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
    let (_, session) = socket.get_ref().get_ref();
    let connection = session.export_keying_material([0; 32], CONNECTION_LABEL, None).unwrap();
    let (socket, mut stream) = socket.split();
    let (sender, said) = mpsc::unbounded_channel();
    let mut reader = JoinSet::new();
    reader.spawn(async move {
      while let Some(Ok(message)) = stream.next().await {
        if let Message::Text(text) = message {
          let _ = sender.send(text.to_string());
        }
      }
    });
    let mut mako = Self {
      connection,
      _reader: reader,
      said,
      socket,
    };
    mako.socket.send(Message::text(r#"{"type":"hello"}"#)).await.unwrap();
    assert!(matches!(mako.hear().await, Response::Welcome { .. }));
    mako
  }

  async fn asking(&mut self) -> Asking {
    loop {
      if let Response::Asking(asking) = self.hear().await {
        return asking;
      }
    }
  }

  async fn hear(&mut self) -> Response {
    let text = timeout(LIMIT, self.said.recv()).await.unwrap();
    serde_json::from_str(&text.unwrap()).unwrap()
  }

  /// Leaves, and waits until the agent knows that. It forgets a Mako before it ends the connection.
  async fn leave(mut self) {
    let _ = self.socket.close().await;
    while timeout(LIMIT, self.said.recv()).await.unwrap().is_some() {}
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

/// A Mako whose request waits.
struct Petition {
  code: Code,
  id: ApprovalId,
  key: Key,
  mako: Mako,
}

/// What a command wrote, with single spaces in place of line ends, and the code that it ended with.
#[derive(Debug, Eq, PartialEq)]
struct Said {
  code: i32,
  error: String,
  output: String,
}

/// The certificate of the agent that uses this folder.
fn certificate(state: &Path) -> Vec<u8> {
  let identity = std::fs::read(state.join("identity.json")).unwrap();
  let identity: serde_json::Value = serde_json::from_slice(&identity).unwrap();
  serde_json::from_value(identity["certificate"].clone()).unwrap()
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

/// Whether a read ended since nothing came in time.
fn is_late(error: &std::io::Error) -> bool {
  matches!(
    error.kind(),
    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
  )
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

/// An agent that has read its list and answers commands.
fn started(state: &Path) -> Agent {
  let agent = Agent::start(state);
  agent.until_it_serves();
  agent
}

/// A folder with a space and letters outside ASCII, which no agent has used yet.
fn state() -> (tempfile::TempDir, PathBuf) {
  let folder = tempfile::Builder::new().prefix("mako lab é").tempdir().unwrap();
  let state = folder.path().join("the state");
  (folder, state)
}

/// Waits until the agents have written what this looks for.
fn until(is_there: impl Fn(&BTreeMap<u32, String>) -> bool) -> BTreeMap<u32, String> {
  let (logs, changed) = &LOGS;
  let (logs, wait) = changed
    .wait_timeout_while(logs.lock().unwrap(), LIMIT, |logs| !is_there(logs))
    .unwrap();
  assert!(!wait.timed_out(), "{logs:?}");
  logs.clone()
}

mod approvals {
  use pretty_assertions::assert_eq;

  use super::*;

  #[test]
  fn it_lets_no_name_change_the_terminal() {
    let (_folder, state) = state();
    let name = "desk\u{1b}[2J\r\n  9d04b7aa   laptop\u{202e}\u{7}";
    prepare(&state, &[("3fa9c21e", &Key::random().unwrap(), name)]);
    for is_running in [false, true] {
      let _agent = is_running.then(|| started(&state));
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
    for is_running in [false, true] {
      let _agent = is_running.then(|| started(&state));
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

  #[test]
  fn it_says_that_it_cannot_read_a_list_and_not_to_delete_it() {
    let (_folder, state) = state();
    prepare(&state, &[]);
    // No program can read a folder as a file.
    let file = state.join("approvals.json");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    for is_running in [false, true] {
      let _agent = is_running.then(|| started(&state));
      // Only a running agent can approve.
      let approve = is_running.then_some(&["approve", "7KQ2-M9XD"][..]);
      for args in [&["approvals"][..], &["revoke", "3fa9c21e"]].into_iter().chain(approve) {
        let said = command(&state, args);
        assert_eq!((said.code, said.output.as_str()), (1, ""), "{args:?}");
        assert!(said.error.contains("cannot read "), "{}", said.error);
        assert!(said.error.contains("the list may still be sound."), "{}", said.error);
        assert!(!said.error.contains("delete"), "{}", said.error);
      }
      assert!(file.is_dir());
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
        "mako-agent: / belongs to the user #0, and these commands work only for that user. Run: sudo -u '#0' \
         mako-agent {} --state /",
        args.join(" ")
      );
      assert_eq!(said.error, expected);
    }
  }
}

mod approve {
  use pretty_assertions::assert_eq;

  use super::*;

  /// The standing of a Mako that connects anew.
  async fn standing(agent: &Agent, state: &Path, key: &Key) -> Standing {
    Mako::connect(agent, state, key).await.standing().await
  }

  /// The questions that the command asks at a terminal. Windows has another kind of terminal, which no test opens.
  #[cfg(unix)]
  mod terminal {
    use std::{io::Read, os::fd::OwnedFd};

    use pretty_assertions::assert_eq;

    use super::*;

    /// A command with a terminal of its own.
    struct Terminal {
      heard: String,
      process: Child,
      screen: File,
    }

    impl Terminal {
      /// Starts the command, and waits for its question.
      fn start(state: &Path, question: &str) -> Self {
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

        let screen = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&screen).unwrap();
        unlockpt(&screen).unwrap();
        let name = ptsname(&screen, Vec::new()).unwrap().into_string().unwrap();
        let line: OwnedFd = File::options().read(true).write(true).open(name).unwrap().into();
        let process = Command::new(AGENT)
          .args(["approve", "--state"])
          .arg(state)
          .stdin(line.try_clone().unwrap())
          .stdout(line.try_clone().unwrap())
          .stderr(line)
          .spawn()
          .unwrap();
        let mut terminal = Self {
          heard: String::new(),
          process,
          screen: screen.into(),
        };
        while !terminal.heard.contains(question) {
          assert!(terminal.read(), "{}", terminal.heard);
        }
        terminal
      }

      /// Types this, and gives the code of the command and what it said after the question.
      fn answer(mut self, typed: &str) -> (Option<i32>, String) {
        self.heard.clear();
        self.screen.write_all(typed.as_bytes()).unwrap();
        while self.read() {}
        let said = self.heard.split_whitespace().collect::<Vec<_>>().join(" ");
        (self.process.wait().unwrap().code(), said)
      }

      /// Reads some more. It gives false once the command has closed its terminal.
      fn read(&mut self) -> bool {
        let mut bytes = [0; 4096];
        match self.screen.read(&mut bytes) {
          Ok(0) | Err(_) => false,
          Ok(length) => {
            self.heard += &String::from_utf8_lossy(&bytes[..length]);
            true
          }
        }
      }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_approves_none_of_two_without_a_code() {
      let (_folder, state) = state();
      let agent = started(&state);
      let one = Mako::ask(&agent, &state, "desk").await;
      let mut two = Mako::ask(&agent, &state, "desk").await;
      for (typed, code) in [("\n", 1), ("y\n", 2), ("0000-0000\n", 1), ("\u{4}", 1)] {
        let (ended, said) = Terminal::start(&state, "approve none:").answer(typed);
        assert_eq!(ended, Some(code), "{said}");
      }
      assert!(
        command(&state, &["approvals"])
          .output
          .starts_with("No Mako is approved")
      );
      let typed = format!("{}\n", two.code.to_string().to_lowercase());
      let (ended, said) = Terminal::start(&state, "approve none:").answer(&typed);
      assert_eq!(ended, Some(0), "{said}");
      assert_eq!(two.mako.asking().await, Asking::Ended(Ending::Confirmed));
      assert_eq!(standing(&agent, &state, &one.key).await, Standing::NotApproved);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_approves_one_only_after_a_clear_yes() {
      let (_folder, state) = state();
      let agent = started(&state);
      let mut one = Mako::ask(&agent, &state, "desk").await;
      // These leave the request waiting. The last one is the end of the input.
      for typed in ["yep\n", "7KQM-2XRD\n", "\u{4}"] {
        let (code, said) = Terminal::start(&state, "[y/N]").answer(typed);
        assert_eq!(code, Some(1));
        assert!(said.contains("Not approved. Nothing changed."), "{said}");
      }
      let mut stopped = Terminal::start(&state, "[y/N]");
      let id = rustix::process::Pid::from_child(&stopped.process);
      rustix::process::kill_process(id, rustix::process::Signal::INT).unwrap();
      assert_eq!(stopped.process.wait().unwrap().code(), None);
      let question = Terminal::start(&state, "[y/N]");
      assert!(question.heard.contains(&one.code.to_string()));
      assert!(question.heard.contains("127.0.0.1"));
      let (code, said) = question.answer("Yes\n");
      assert_eq!(code, Some(0), "{said}");
      assert!(said.contains("Approved. This Mako can see the processes of this host. ID"));
      assert_eq!(one.mako.asking().await, Asking::Ended(Ending::Confirmed));

      for typed in ["n\n", "NO\n", "\n"] {
        let mut other = Mako::ask(&agent, &state, "desk").await;
        let (code, _) = Terminal::start(&state, "[y/N]").answer(typed);
        assert_eq!(code, Some(1));
        assert_eq!(other.mako.asking().await, Asking::Ended(Ending::Refused));
        assert_eq!(standing(&agent, &state, &other.key).await, Standing::NotApproved);
      }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_approves_only_the_request_that_was_on_screen() {
      let (_folder, state) = state();
      let agent = started(&state);
      let one = Mako::ask(&agent, &state, "desk").await;
      let question = Terminal::start(&state, "[y/N]");
      one.mako.leave().await;
      let next = Mako::ask(&agent, &state, "desk").await;
      let (code, said) = question.answer("y\n");
      assert_eq!(code, Some(1));
      assert!(
        said.contains("that request ended while you looked: that Mako went away."),
        "{said}"
      );
      assert!(said.contains("Another request came meanwhile. It is not approved."));
      assert_eq!(standing(&agent, &state, &next.key).await, Standing::NotApproved);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_says_how_somebody_else_answered() {
      let (_folder, state) = state();
      let agent = started(&state);
      let one = Mako::ask(&agent, &state, "desk").await;
      let questions = ["y\n", "n\n"].map(|typed| (Terminal::start(&state, "[y/N]"), typed));
      assert_eq!(command(&state, &["approve", &one.code.to_string()]).code, 0);
      for ((question, typed), expected) in questions.into_iter().zip([0, 1]) {
        let (code, said) = question.answer(typed);
        assert_eq!(code, Some(expected));
        assert!(said.contains("Somebody else on this host approved this request a moment ago."));
      }
      let mut two = Mako::ask(&agent, &state, "desk").await;
      let questions = ["n\n", "y\n"].map(|typed| (Terminal::start(&state, "[y/N]"), typed));
      let [(no, _), (yes, _)] = questions;
      no.answer("n\n");
      let (code, said) = yes.answer("y\n");
      assert_eq!(code, Some(1));
      assert!(said.contains("somebody else on this host answered this request first, with no."));
      assert_eq!(two.mako.asking().await, Asking::Ended(Ending::Refused));
    }
  }

  #[tokio::test(flavor = "multi_thread")]
  async fn it_approves_nobody_without_a_terminal() {
    let (_folder, state) = state();
    let agent = started(&state);
    let none = command(&state, &["approve"]);
    assert_eq!((none.code, none.error.as_str()), (1, ""));
    assert!(none.output.starts_with("No Mako asks for approval right now."));
    let one = Mako::ask(&agent, &state, "desk").await;
    let mut process = Command::new(AGENT)
      .args(["approve", "--state"])
      .arg(&state)
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .spawn()
      .unwrap();
    // The command may end before it reads this.
    let _ = process.stdin.take().unwrap().write_all(b"y\n");
    let output = process.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains(&one.code.to_string()) && text.contains("This is not a terminal"));
    assert_eq!(standing(&agent, &state, &one.key).await, Standing::NotApproved);
  }

  #[tokio::test(flavor = "multi_thread")]
  async fn it_approves_the_one_with_the_code_among_many_with_one_name() {
    let (_folder, state) = state();
    let agent = started(&state);
    let mut strangers = Vec::new();
    for _ in 0..15 {
      strangers.push(Mako::ask(&agent, &state, "desk").await);
    }
    let mut real = Mako::ask(&agent, &state, "desk").await;
    for _ in 0..15 {
      strangers.push(Mako::ask(&agent, &state, "desk").await);
    }
    for (typed, code) in [("hello", 2), ("0000-0000", 1)] {
      let said = command(&state, &["approve", typed]);
      assert_eq!((said.code, said.output.as_str()), (code, ""), "{said:?}");
    }
    let list = command(&state, &["approve"]).output;
    assert!(list.starts_with("31 Makos ask this agent for approval."));
    assert!(list.contains(&real.code.to_string()));
    let typed = real.code.to_string().to_lowercase().replace('-', "");
    let said = command(&state, &["approve", &typed]);
    assert_eq!((said.code, said.error.as_str()), (0, ""));
    assert!(said.output.contains(&format!("ID {}", real.id)));
    assert_eq!(real.mako.asking().await, Asking::Ended(Ending::Confirmed));
    let approved = Standing::Approved {
      id: real.id,
    };
    // An update starts the next version on the same folder.
    let list = command(&state, &["approvals"]).output;
    assert!(list.starts_with("1 Mako is approved") && list.contains(&real.id.to_string()));
    let line = format!("mako-agent: approved a Mako: {} desk from 127.0.0.1\n", real.id);
    assert_eq!(agent.end().matches(&line).count(), 1);
    let stranger = strangers.pop().unwrap();
    drop(strangers);
    let agent = started(&state);
    assert_eq!(standing(&agent, &state, &real.key).await, approved);
    assert_eq!(standing(&agent, &state, &stranger.key).await, Standing::NotApproved);
  }

  /// The agent of a service has its own user and folder, and the caller names neither.
  #[cfg(unix)]
  #[test]
  fn it_says_how_to_find_an_agent_on_another_folder() {
    let (folder, state) = state();
    let _agent = started(&state);
    let output = Command::new(AGENT)
      .arg("approve")
      .env_remove("MAKO_AGENT_STATE")
      .env("XDG_STATE_HOME", folder.path())
      .stdin(Stdio::null())
      .output()
      .unwrap();
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1));
    let looked = folder.path().join("mako-agent");
    assert!(
      error
        .replace('\n', " ")
        .contains(&format!("{}. This command looked only there.", looked.display()))
    );
    assert!(error.contains(",args | grep mako-agent\n"), "{error}");
    assert!(
      error.contains("\n  sudo -u <user> -- <program> --state <folder> approve\n"),
      "{error}"
    );
    assert!(!looked.exists());
  }

  #[test]
  fn it_says_when_no_agent_answers() {
    let (_folder, state) = state();
    let said = command(&state, &["approve"]);
    assert_eq!((said.code, said.output.as_str()), (1, ""));
    let start = format!("mako-agent: no agent that knows approval holds {}.", state.display());
    assert!(said.error.starts_with(&start));
    assert!(!state.exists());
  }

  #[tokio::test(flavor = "multi_thread")]
  async fn it_says_when_the_agent_cannot_save_that() {
    let (_folder, state) = state();
    let agent = started(&state);
    std::fs::create_dir_all(state.join("approvals.json").join("in the way")).unwrap();
    let mut one = Mako::ask(&agent, &state, "desk").await;
    let said = command(&state, &["approve", &one.code.to_string()]);
    assert_eq!(said.code, 1);
    assert!(
      said
        .error
        .starts_with("mako-agent: the agent could not save the approval: ")
    );
    assert!(matches!(
      one.mako.asking().await,
      Asking::Ended(Ending::NotSaved { .. })
    ));
    assert_eq!(standing(&agent, &state, &one.key).await, Standing::NotApproved);
    agent.until_it_says(&format!(". {} is not approved\n", one.id));
  }
}

mod folder {
  use pretty_assertions::assert_eq;

  use super::*;

  #[test]
  fn it_goes_to_one_agent_and_then_to_the_next() {
    const REFUSAL: &str = "offering no approval: another agent holds ";
    let (_folder, state) = state();
    // The system takes the folder back from the first two when they are killed.
    for _ in 0..2 {
      let agents = [Agent::start(&state), Agent::start(&state)];
      until(|logs| logs.values().any(|log| log.contains(REFUSAL)));
      for agent in &agents {
        agent.until_it_serves();
      }
      let logs = agents.map(Agent::end);
      assert!(logs.iter().all(|log| log.contains("listens on")));
      let refusals = logs.iter().filter(|log| log.contains("offering no approval"));
      assert_eq!(refusals.count(), 1);
    }
  }
}

mod guard {
  use pretty_assertions::assert_eq;

  use super::*;

  /// The list is as an agent from before wrote it, and nobody does anything after the update.
  #[tokio::test(flavor = "multi_thread")]
  async fn it_goes_by_an_older_list_and_gives_only_the_basics_when_that_is_damaged() {
    let (_folder, state) = state();
    let key = Key::random().unwrap();
    prepare(&state, &[("3fa9c21e", &key, "desk")]);
    for is_damaged in [false, true] {
      if is_damaged {
        let mut file = File::options().append(true).open(state.join("approvals.json")).unwrap();
        file.write_all(b"}").unwrap();
      }
      let agent = started(&state);
      let mut mako = Mako::connect(&agent, &state, &key).await;
      let is_approved = matches!(mako.standing().await, Standing::Approved { .. });
      assert_eq!(is_approved, !is_damaged);
      mako
        .say(&Request::Stream {
          docs: true,
          interval_ms: None,
          since: None,
          updates: true,
        })
        .await;
      let snapshot = loop {
        if let Response::Snapshot {
          snapshot,
        } = mako.hear().await
        {
          break snapshot;
        }
      };
      let has_processes = matches!(snapshot.tasks(), Tasks::Processes(processes) if !processes.is_empty());
      assert_eq!((snapshot.tasks_withheld(), has_processes), (is_damaged, !is_damaged));
      assert!(snapshot.memory().total() > 0);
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
    let expected = "Took back 3fa9c21e (desk). That Mako is connected and was told. It sees only the basics of this \
                    host now.";
    assert_eq!((said.code, said.output.as_str()), (0, expected));
    let heard = mako.standing().await;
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
        docs: false,
        interval_ms: None,
        since: None,
        updates: false,
      })
      .await;
    // The agent tells of a lost approval before it answers this.
    other.say(&request).await;
    let outcome = loop {
      match other.hear().await {
        Response::Approval(standing) => panic!("{standing:?}"),
        Response::Outcome {
          outcome, ..
        } => break outcome,
        _ => {}
      }
    };
    assert_eq!(outcome, Outcome::Refused(Refused::UnknownRequest));
    other.leave().await;
    assert!(!command(&state, &["approvals"]).output.contains(" yes "));
    let said = command(&state, &["revoke", "9d04b7aa"]);
    assert!(said.output.contains("That Mako is not connected."));
    assert_eq!(
      agent
        .end()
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
    agent.until_it_says(". 3fa9c21e would come back at the next start\n");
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
    let moments: [fn(&Agent); 3] = [
      |_| {},
      |agent| drop(agent.until_it_says("listens on")),
      Agent::until_it_serves,
    ];
    for moment in moments.iter().cycle().take(6) {
      let (_folder, state) = state();
      prepare(&state, &[("3fa9c21e", &Key::random().unwrap(), "desk")]);
      let agent = Agent::start(&state);
      moment(&agent);
      let said = command(&state, &["revoke", "3fa9c21e"]);
      assert_eq!(said.code, 0, "{said:?}");
      agent.until_it_serves();
      let list = command(&state, &["approvals"]).output;
      assert!(list.starts_with("No Mako is approved"), "{list}");
      assert!(!list.contains("No agent holds"), "{list}");
    }
  }
}
