//! Runs an agent that updates twice in a row. This file is the agent too, since the restart needs a program that calls
//! `follow` and `start`, and so it has no test harness.

use std::{
  env::consts::EXE_SUFFIX,
  fs,
  io::Write,
  path::{Path, PathBuf},
  process::{Command, ExitCode, Stdio},
  time::{Duration, Instant},
};

use mako_stand_in::{Fault, Releases};
use mako_updater::{Progress, Updater};
use pretty_assertions::assert_eq;

const ARGUMENTS: [&str; 2] = ["run", "two words"];
const KEY: &str = "STAND_IN_KEY";
/// A file that each version locks, as `mako-agent` does with its folder.
const LOCK: &str = "STAND_IN_LOCK";
const LOG: &str = "STAND_IN_LOG";
const MANIFEST: &str = "STAND_IN_MANIFEST";
/// Comes before the version at the end of a program. Its two halves keep it from being in the program twice.
const MARK: [&str; 2] = ["stand-in", "-version:"];
const NAME: &str = "it_updates_twice_in_a_row_and_leaves_nothing_behind";
/// Each step takes a second or two, and more than a minute on a computer with far too much to do.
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
  until(|| lock.try_lock().is_ok());
  let updater = Updater::custom(variable(MANIFEST), variable(KEY), program).for_agent();
  let mut log = fs::File::options().append(true).open(variable(LOG)).unwrap();
  // In one piece, since the test reads this file meanwhile.
  let line = format!("{version} {arguments:?} {}\n", std::process::id());
  log.write_all(line.as_bytes()).unwrap();
  loop {
    let release = updater.check().release.unwrap().unwrap();
    if release.version() != version {
      release
        .download(&Progress::default())
        .unwrap()
        .replace(program)
        .unwrap();
      // On Windows this version stays while the new one runs.
      drop(lock);
      return mako_updater::start(program).unwrap();
    }
    std::thread::sleep(Duration::from_millis(50));
  }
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

fn until(mut is_done: impl FnMut() -> bool) {
  let deadline = Instant::now() + PATIENCE;
  while !is_done() {
    assert!(Instant::now() < deadline, "it took too long");
    std::thread::sleep(Duration::from_millis(50));
  }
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
    let (lock, log) = (
      tempfile::NamedTempFile::new().unwrap(),
      tempfile::NamedTempFile::new().unwrap(),
    );
    let program = folder.path().join(format!("mako-agent{EXE_SUFFIX}"));
    fs::write(&program, make(VERSIONS[0])).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let releases = Releases::start();
    releases.offer(VERSIONS[1], &make(VERSIONS[1]), Fault::None);
    let mut first = Command::new(&program)
      .args(ARGUMENTS)
      .env(KEY, releases.key())
      .env(LOCK, lock.path())
      .env(LOG, log.path())
      .env(MANIFEST, releases.manifest())
      .env(ROLE, role)
      .stdin(Stdio::null())
      .spawn()
      .unwrap();
    // Waits until this many versions have started, and returns the process of the last.
    let mut started = |count: usize| {
      let deadline = Instant::now() + PATIENCE;
      let lines = loop {
        let ended = first.try_wait().unwrap();
        let lines = fs::read_to_string(log.path()).unwrap();
        if lines.ends_with('\n') && lines.lines().count() == count {
          break lines;
        }
        if let Some(status) = ended {
          panic!("the agent ended with {status} before {count} versions started, and its log is:\n{lines}");
        }
        assert!(
          Instant::now() < deadline,
          "{count} versions did not start in time, and the log is:\n{lines}"
        );
        std::thread::sleep(Duration::from_millis(50));
      };
      let mut last = String::new();
      for (line, version) in lines.lines().zip(VERSIONS) {
        let (start, process) = line.rsplit_once(' ').unwrap();
        assert_eq!(start, format!("{version} {ARGUMENTS:?}"));
        process.clone_into(&mut last);
      }
      last
    };
    started(2);
    releases.offer(VERSIONS[2], &make(VERSIONS[2]), Fault::None);
    let newest = started(3);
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
    until(|| files(folder.path()) == [program.clone()]);
    // Windows removes no program that still runs.
    until(|| fs::remove_file(&program).is_ok());
  }
}
