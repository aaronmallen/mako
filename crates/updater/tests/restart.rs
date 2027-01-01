//! Runs an agent that updates twice in a row. This file is the agent too, since the restart needs a program that calls
//! `follow` and `start`, and so it has no test harness.

use std::{
  env::consts::EXE_SUFFIX,
  fs,
  io::{BufRead, BufReader, Read, Write},
  net::{TcpListener, TcpStream},
  path::{Path, PathBuf},
  process::{Command, ExitCode, Stdio},
  sync::mpsc::{RecvTimeoutError, channel},
  time::Duration,
};

use mako_stand_in::{Fault, Releases};
use mako_updater::{Error, Progress, Updater};
use pretty_assertions::assert_eq;

const ARGUMENTS: [&str; 2] = ["run", "two words"];
/// Where each version waits until the test has a newer one on offer.
const GATE: &str = "STAND_IN_GATE";
const KEY: &str = "STAND_IN_KEY";
/// A file that each version locks, as `mako-agent` does with its folder.
const LOCK: &str = "STAND_IN_LOCK";
const MANIFEST: &str = "STAND_IN_MANIFEST";
/// Comes before the version at the end of a program. Its two halves keep it from being in the program twice.
const MARK: [&str; 2] = ["stand-in", "-version:"];
const NAME: &str = "it_updates_twice_in_a_row_and_leaves_nothing_behind";
/// Only ends a test that hangs. Each step takes a second or two, and more than a minute on a computer with far too much
/// to do.
const PATIENCE: Duration = Duration::from_secs(300);
/// The variable that tells an agent on Windows that another one started it.
const ROLE: &str = "MAKO_AGENT_ROLE";
const VERSIONS: [&str; 3] = ["99.9.1", "99.9.2", "99.9.3"];

fn agent(program: &Path, version: &str) -> ExitCode {
  mako_updater::follow(program);
  let arguments: Vec<String> = std::env::args().skip(1).collect();
  if arguments == ["--version"] {
    println!("mako-agent {version}");
    return ExitCode::SUCCESS;
  }
  let variable = |name| std::env::var(name).unwrap();
  let lock = fs::File::open(variable(LOCK)).unwrap();
  lock.lock().unwrap();
  let updater = Updater::custom(variable(MANIFEST), variable(KEY), program).for_agent();
  let mut gate = TcpStream::connect(variable(GATE)).unwrap();
  println!("{version} {arguments:?} {}", std::process::id());
  // The newest version waits here until the test stops it.
  gate.read_exact(&mut [0]).unwrap();
  let release = updater.check().release.unwrap().unwrap();
  let download = release.download(&Progress::default()).unwrap();
  // On a computer with far too much to do, a program can take too long to say its version. The next try can be good.
  while let Err(error) = download.replace(program) {
    let (Error::DoesNotStart(reason) | Error::Installed(reason)) = &error else {
      panic!("{error}");
    };
    assert!(reason.starts_with("it did not answer"), "{error}");
  }
  // On Windows this version stays while the new one runs.
  drop(lock);
  mako_updater::start(program).unwrap()
}

fn files(folder: &Path) -> Vec<PathBuf> {
  let entries = fs::read_dir(folder).unwrap();
  entries.map(|entry| entry.unwrap().path()).collect()
}

fn main() -> ExitCode {
  let program = std::env::current_exe().unwrap();
  if let Some(version) = version(&program) {
    return agent(&program, &version);
  }
  // What nextest asks before it runs a test.
  let arguments: Vec<String> = std::env::args().collect();
  if arguments.iter().any(|argument| argument == "--list") {
    if !arguments.iter().any(|argument| argument == "--ignored") {
      println!("{NAME}: test");
    }
    return ExitCode::SUCCESS;
  }
  it_updates_twice_in_a_row_and_leaves_nothing_behind();
  ExitCode::SUCCESS
}

/// The version at the end of a program that `make` made.
fn version(program: &Path) -> Option<String> {
  let bytes = fs::read(program).unwrap();
  let end = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]).into_owned();
  end.split_once(&MARK.concat()).map(|(_, version)| version.to_owned())
}

fn it_updates_twice_in_a_row_and_leaves_nothing_behind() {
  let own = fs::read(std::env::current_exe().unwrap()).unwrap();
  let make = |version: &str| [&own[..], MARK.concat().as_bytes(), version.as_bytes()].concat();
  // What stops: the program that the user started, or the newest one. Only on Windows are these two processes.
  // An agent that no other one started has no role that it knows.
  let cases: &[(bool, &str)] = if cfg!(windows) {
    &[(true, ""), (false, "unknown")]
  } else {
    &[(true, "")]
  };
  for (stops_first, role) in cases {
    let folder = tempfile::tempdir().unwrap();
    let lock = tempfile::NamedTempFile::new().unwrap();
    let program = folder.path().join(format!("mako-agent{EXE_SUFFIX}"));
    fs::write(&program, make(VERSIONS[0])).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let releases = Releases::start();
    releases.offer(VERSIONS[1], &make(VERSIONS[1]), Fault::None);
    let gate = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut first = Command::new(&program)
      .args(ARGUMENTS)
      .env(GATE, gate.local_addr().unwrap().to_string())
      .env(KEY, releases.key())
      .env(LOCK, lock.path())
      .env(MANIFEST, releases.manifest())
      .env(ROLE, role)
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .spawn()
      .unwrap();
    // Every version writes to the output of the first. The lines end when no version runs any more.
    let output = BufReader::new(first.stdout.take().unwrap());
    let (sender, lines) = channel();
    std::thread::spawn(move || {
      output
        .lines()
        .map_while(Result::ok)
        .try_for_each(|line| sender.send(line))
    });
    // Waits until the next version has started, and returns its process and its way through the gate.
    let started = |version: &str| {
      let line = lines.recv_timeout(PATIENCE);
      let line = line.unwrap_or_else(|error| panic!("{version} did not start: {error}"));
      let (start, process) = line.rsplit_once(' ').unwrap();
      assert_eq!(start, format!("{version} {ARGUMENTS:?}"));
      // It connected before it wrote the line.
      (process.to_owned(), gate.accept().unwrap().0)
    };
    started(VERSIONS[0]).1.write_all(b"1").unwrap();
    let (_, mut second) = started(VERSIONS[1]);
    releases.offer(VERSIONS[2], &make(VERSIONS[2]), Fault::None);
    second.write_all(b"1").unwrap();
    let (newest, _third) = started(VERSIONS[2]);
    assert!(first.try_wait().unwrap().is_none());
    assert_eq!(version(&program).as_deref(), Some(VERSIONS[2]));
    if *stops_first {
      first.kill().unwrap();
    } else {
      let stopped = Command::new("taskkill").args(["/F", "/PID", &newest]).status();
      assert!(stopped.unwrap().success());
    }
    // On Windows the first one also says so when the newest did not end well.
    assert!(!first.wait().unwrap().success());
    // The output ends with the last process that had it, which on Windows removes the old files first.
    assert_eq!(lines.recv_timeout(PATIENCE), Err(RecvTimeoutError::Disconnected));
    assert_eq!(files(folder.path()), [program]);
  }
}
