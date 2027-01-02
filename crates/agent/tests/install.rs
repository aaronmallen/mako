//! Runs `site/install` in a home folder of its own, with stand-ins for the commands that reach the network or the
//! service manager of this computer.
#![cfg(unix)]

use std::{
  collections::HashMap,
  fs,
  net::TcpListener,
  os::unix::fs::{PermissionsExt, symlink},
  path::{Path, PathBuf},
  process::{Command, Output, Stdio},
  time::Duration,
};

use mako_config::SourceType;
use mako_files::rights;
use mako_model::{Key, Target, UpdateOrders};
use mako_sources::{ApprovalRequest, Cancel, Event, MOST_EVENTS, Source};
use pretty_assertions::assert_eq;

const AGENT: &str = env!("CARGO_BIN_EXE_mako-agent");

/// Gives the files that a release has.
const CURL: &str = r#"
while [ $# -gt 1 ]; do [ "$1" = --output ] && out=$2; shift; done
case "$1" in
*/releases/latest) printf '{"id":1,"tag_name":"27.1.1","name":"27.1.1"}' >"$out" ;;
*) cp "$LAB/release/$(basename "$1")" "$out" ;;
esac
"#;

const LAUNCHCTL: &str = r#"
echo "$*" >>"$LAB/calls"
file="$HOME/Library/LaunchAgents/dev.aaronmallen.mako-agent.plist"
value() { sed -n "/<key>$1</{n;s/.*<string>\(.*\)<.*/\1/p;}" "$file"; }
case "$*" in
bootout*) stop ;;
bootstrap*)
  value MAKO_AGENT_STATE >"$LAB/state"; value MAKO_AGENT_LISTEN >"$LAB/listen"
  value MAKO_AGENT_NO_INVENTORY >"$LAB/no-inventory"; value MAKO_AGENT_NO_UPDATE >"$LAB/no-update"
  value StandardErrorPath >"$LAB/log"
  start ;;
"print "*/dev.*) runs && echo "state = running" ;;
"print gui/"*) [ ! -f "$LAB/no-login" ] ;;
esac
"#;

const LINUX: &str = ".config/systemd/user/mako-agent.service";
const MACOS: &str = "Library/LaunchAgents/dev.aaronmallen.mako-agent.plist";

/// Starts the program of a service with only what the file of the service gives it. An empty setting is not there.
const START: &str = r#"
stop() {
  # A real service manager waits too, so the port is free for the next start.
  if [ -f "$LAB/pid" ] && kill "$(cat "$LAB/pid")" 2>/dev/null; then wait_for end; fi
  rm -f "$LAB/pid"
}
start() {
  log=$(cat "$LAB/log")
  no_inventory=$(cat "$LAB/no-inventory")
  no_update=$(cat "$LAB/no-update")
  rm -f "$LAB/end" "$LAB/said" "$LAB/up"
  mkfifo "$LAB/end" "$LAB/said" "$LAB/up"
  exec 6<>"$LAB/up" 9<>"$LAB/end"
  # This one writes the log, and holds its pipe open until the program listens or has said its last.
  (
    while IFS= read -r line; do
      printf '%s\n' "$line" >>"$log"
      case $line in *"listens on"*) exec 6>&- ;; esac
    done <"$LAB/said"
  ) >/dev/null 2>&1 9>&- &
  exec 6>&-
  # This shell holds the pipe open until the program has ended.
  (
    env -i HOME="$HOME" MAKO_AGENT_STATE="$(cat "$LAB/state")" MAKO_AGENT_LISTEN="$(cat "$LAB/listen")" \
      ${no_inventory:+MAKO_AGENT_NO_INVENTORY="$no_inventory"} ${no_update:+MAKO_AGENT_NO_UPDATE="$no_update"} \
      "$HOME/.local/bin/mako-agent" 2>"$LAB/said" 9>&- &
    echo $! >&9
    wait $!
  ) >/dev/null 2>&1 &
  read -r pid <&9
  echo "$pid" >"$LAB/pid"
  exec 9>&-
}
# In a container without an init, a process that ended keeps its ID. It does not run any more.
runs() {
  [ -f "$LAB/pid" ] && kill -0 "$(cat "$LAB/pid")" 2>/dev/null &&
    ! grep -qs '^State:[[:space:]]*Z' "/proc/$(cat "$LAB/pid")/status"
}
# Waits until nothing holds this pipe open any more, and gives up after a minute.
wait_for() {
  [ -p "$LAB/$1" ] || return 0
  # A pipe that nobody writes to cannot be opened to read alone.
  exec 8<>"$LAB/$1" 7<"$LAB/$1" 8>&-
  perl -e 'alarm 60; 1 while <STDIN>' <&7
  exec 7<&-
}
"#;

const SYSTEMCTL: &str = r#"
echo "$*" >>"$LAB/calls"
file="$HOME/.config/systemd/user/mako-agent.service"
value() { sed -n "s/^Environment=\"$1=\(.*\)\"/\1/p" "$file"; }
case "$*" in
*firewalld*) exit 3 ;;
*show-environment) [ ! -f "$LAB/no-systemd" ] ;;
*" stop "* | *"disable --now"*) stop ;;
*restart*)
  value MAKO_AGENT_STATE >"$LAB/state"; value MAKO_AGENT_LISTEN >"$LAB/listen"
  value MAKO_AGENT_NO_INVENTORY >"$LAB/no-inventory"; value MAKO_AGENT_NO_UPDATE >"$LAB/no-update"
  sed -n 's/^StandardError=append://p' "$file" >"$LAB/log"
  start ;;
*is-active*) runs ;;
esac
"#;

const VERSION: &str = "27.1.1";

struct Lab {
  /// Keeps the port for this test. The lock goes with the file.
  _port: fs::File,
  folder: tempfile::TempDir,
  system: &'static str,
  variables: HashMap<&'static str, String>,
}

impl Lab {
  /// A computer with this system, and no release to download.
  fn bare(system: &'static str) -> Self {
    // A space, since the folder for state on macOS has one.
    let folder = tempfile::Builder::new().prefix("mako lab").tempdir().unwrap();
    let (port, lock) = take_port();
    let lab = Self {
      folder,
      _port: lock,
      system,
      variables: HashMap::from([("MAKO_AGENT_LISTEN", format!("127.0.0.1:{port}"))]),
    };
    fs::create_dir_all(lab.path("bin")).unwrap();
    fs::create_dir_all(lab.path("home")).unwrap();
    lab.stand_in("curl", CURL);
    lab.stand_in("launchctl", &format!("{START}{LAUNCHCTL}"));
    lab.stand_in(
      "loginctl",
      "[ \"$1\" != show-user ] || cat \"$LAB/linger\" 2>/dev/null || echo no",
    );
    // The script looks again each second. Here it looks again once the agent listens or has ended.
    lab.stand_in("sleep", &format!("{START}wait_for up"));
    lab.stand_in("sysctl", "echo 1");
    lab.stand_in("systemctl", &format!("{START}{SYSTEMCTL}"));
    lab.stand_in(
      "uname",
      &format!("case \"$1\" in -s) echo {system} ;; -m) echo x86_64 ;; *) echo squid ;; esac"),
    );
    lab
  }

  /// The same, with a release that holds this agent.
  fn new(system: &'static str) -> Self {
    let lab = Self::bare(system);
    lab.release(AGENT.as_ref());
    lab
  }

  fn agent(&self) -> PathBuf {
    self.path("home/.local/bin/mako-agent")
  }

  /// Asks the agent for approval as Mako does, and gives what this command says to the code that it got.
  fn approve(&self, command: &str) -> String {
    let target = Target::new("box", &self.variables["MAKO_AGENT_LISTEN"], SourceType::Agent);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (key, cancel) = (Key::random().unwrap(), Cancel::default());
    let request = runtime
      .block_on(ApprovalRequest::start(&target, &key, "desk", &cancel))
      .unwrap();
    let code = request.code;
    // It answers the pings of the agent meanwhile, as Mako does.
    runtime.spawn(async move { request.end(&cancel).await });
    self.paste(&format!("{command} {code}"))
  }

  fn assert_untouched(&self) {
    assert_eq!(fs::read_dir(self.path("home")).unwrap().count(), 0);
  }

  /// Whether the agent that runs now looks at this host, and what it does with an order to update.
  fn greeting(&self) -> (Option<bool>, Option<UpdateOrders>) {
    let target = Target::new("box", &self.variables["MAKO_AGENT_LISTEN"], SourceType::Agent);
    let runtime = tokio::runtime::Builder::new_current_thread()
      .enable_all()
      .build()
      .unwrap();
    runtime.block_on(async {
      let (sender, mut receiver) = tokio::sync::mpsc::channel(MOST_EVENTS);
      let source = tokio::spawn(Source::new(target).run(sender));
      // It tries again until the agent takes connections.
      let greeting = async {
        loop {
          if let Event::Agent {
            looks,
            orders,
            ..
          } = receiver.recv().await.unwrap()
          {
            return (looks, orders);
          }
        }
      };
      let greeting = tokio::time::timeout(Duration::from_secs(60), greeting).await;
      source.abort();
      greeting.expect("no connection")
    })
  }

  /// Runs the script as `curl | sh` does, and gives what it printed.
  fn install(&self, arguments: &[&str]) -> (bool, String) {
    let script = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../site/install")).unwrap();
    self.pipe(&script, arguments)
  }

  /// Whether the agent that runs now says that it looks at this host.
  fn looks(&self) -> Option<bool> {
    self.greeting().0
  }

  /// Connects to the agent that runs now, as Mako does, and returns what it does with an order to update.
  fn orders(&self) -> Option<UpdateOrders> {
    self.greeting().1
  }

  /// Does the same with an agent that this command starts.
  fn orders_of(&self, mut command: Command) -> Option<UpdateOrders> {
    let mut agent = command.stderr(Stdio::null()).spawn().unwrap();
    // The end of the test stops it when nothing answers.
    fs::write(self.path("pid"), agent.id().to_string()).unwrap();
    let orders = self.orders();
    fs::remove_file(self.path("pid")).unwrap();
    agent.kill().unwrap();
    agent.wait().unwrap();
    orders
  }

  /// Runs a line in a shell of this user that knows nothing of the install.
  fn paste(&self, line: &str) -> String {
    let mut shell = self.shell("/bin/sh");
    for name in self.variables.keys().filter(|name| name.starts_with("MAKO_")) {
      shell.env_remove(name);
    }
    text(&shell.arg("-c").arg(line).output().unwrap())
  }

  fn path(&self, name: &str) -> PathBuf {
    self.folder.path().join(name)
  }

  fn pipe(&self, script: &str, arguments: &[&str]) -> (bool, String) {
    fs::write(self.path("script"), script).unwrap();
    let mut shell = self.shell("/bin/sh");
    shell.arg("-s").arg("--").args(arguments);
    shell.stdin(fs::File::open(self.path("script")).unwrap());
    let output = shell.output().unwrap();
    (output.status.success(), text(&output))
  }

  /// Makes the newest release, which holds this program.
  fn release(&self, program: &Path) {
    self.release_as(VERSION, program);
  }

  fn release_as(&self, version: &str, program: &Path) {
    let target = if self.system == "Darwin" {
      "aarch64-apple-darwin"
    } else {
      "x86_64-unknown-linux-gnu"
    };
    let name = format!("mako-agent-{version}-{target}");
    let release = self.path("release");
    fs::create_dir_all(release.join(&name)).unwrap();
    let copy = release.join(&name).join("mako-agent");
    // A build cache can make the program read-only, and so its last copy too.
    let _ = fs::remove_file(&copy);
    fs::copy(program, copy).unwrap();
    // The least compression, since each test packs its own.
    for command in [
      &["tar", "-cf", &format!("{name}.tar"), &name][..],
      &["gzip", "-1f", &format!("{name}.tar")],
    ] {
      let done = Command::new(command[0])
        .current_dir(&release)
        .args(&command[1..])
        .status();
      assert!(done.unwrap().success());
    }
    let archive = fs::read(release.join(format!("{name}.tar.gz"))).unwrap();
    let hash = ring::digest::digest(&ring::digest::SHA256, &archive);
    let hash: String = hash.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    fs::write(release.join("SHA256SUMS"), format!("{hash}  {name}.tar.gz\n")).unwrap();
  }

  fn service(&self) -> PathBuf {
    let file = if self.system == "Darwin" { MACOS } else { LINUX };
    self.path("home").join(file)
  }

  /// A command that sees what a shell of this user would.
  fn shell(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    let path = std::env::var("PATH").unwrap();
    command
      .env_clear()
      .env("HOME", self.path("home"))
      .env("LAB", self.folder.path())
      .env("PATH", format!("{}:{path}", self.path("bin").display()))
      .env("TMPDIR", self.folder.path())
      .envs(&self.variables)
      .stdin(Stdio::null());
    command
  }

  fn stand_in(&self, name: &str, script: &str) {
    let file = self.path("bin").join(name);
    fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
  }

  /// The token of the certificate that an agent finds, which tells two state folders apart.
  fn token(&self, state: Option<&Path>) -> String {
    let mut agent = self.shell(self.agent());
    if let Some(state) = state {
      agent.arg("--state").arg(state);
    }
    let output = agent.arg("token").output().unwrap();
    assert!(output.status.success(), "{}", text(&output));
    String::from_utf8(output.stdout).unwrap()
  }
}

impl Drop for Lab {
  fn drop(&mut self) {
    if let Ok(pid) = fs::read_to_string(self.path("pid")) {
      let _ = Command::new("kill").arg(pid.trim()).status();
    }
  }
}

/// The command that the script names for approving a Mako.
fn approve_command(said: &str) -> Option<&str> {
  let (_, rest) = said.split_once("Then run here:\n")?;
  rest.lines().next().map(str::trim)
}

/// Finds a port that stays free while the agent stops and starts. Systems give the ports from 32768 on to whoever asks
/// for any, so one from there can be gone before the next start. Each test locks the one it takes.
fn take_port() -> (u16, fs::File) {
  // Every user of the computer can write to the folder for temporary files. One of them could have put a folder of this
  // name there, with links in it that lead to files of this user.
  let user = rustix::process::geteuid().as_raw();
  let folder = std::env::temp_dir().join(format!("mako-test-ports-{user}"));
  rights::create_folder(&folder).unwrap();
  rights::check_own(&folder).unwrap();
  let is_free = |port| TcpListener::bind(("127.0.0.1", port)).is_ok();
  let mut ports = (20_000..30_000).filter_map(|port| {
    let mut options = fs::OpenOptions::new();
    let lock = options.create(true).truncate(false).write(true);
    let lock = lock.open(folder.join(port.to_string())).unwrap();
    (lock.try_lock().is_ok() && is_free(port)).then_some((port, lock))
  });
  ports.next().expect("one of these ports is free")
}

fn text(output: &Output) -> String {
  let both = [&output.stdout[..], &output.stderr[..]].concat();
  String::from_utf8(both).unwrap()
}

#[test]
fn it_changes_nothing_when_it_cannot_go_on() {
  let assert_stops = |lab: &Lab, why: &str| {
    let (is_installed, said) = lab.install(&[]);
    assert!(!is_installed && said.contains(why), "{said}");
    lab.assert_untouched();
  };
  assert_stops(&Lab::bare("FreeBSD"), "knows Linux and macOS");

  let lab = Lab::bare("Linux");
  lab.stand_in("uname", "case \"$1\" in -s) echo Linux ;; *) echo riscv64 ;; esac");
  assert_stops(&lab, "no mako-agent for riscv64");

  let lab = Lab::bare("Linux");
  lab.stand_in("small", "exit 0");
  lab.release(&lab.path("bin/small"));
  let sums = lab.path("release/SHA256SUMS");
  let wrong = fs::read_to_string(&sums).unwrap().replace(['0', '1'], "2");
  fs::write(&sums, wrong).unwrap();
  assert_stops(&lab, "does not match SHA256SUMS");
  fs::write(&sums, "").unwrap();
  assert_stops(&lab, "does not match SHA256SUMS");

  let lab = Lab::bare("Linux");
  lab.stand_in("broken", "echo 'no such library' >&2; exit 1");
  lab.release(&lab.path("bin/broken"));
  assert_stops(&lab, "cannot run mako-agent");

  let mut lab = Lab::bare("Linux");
  lab.variables.insert("MAKO_AGENT_VERSION", "../27".into());
  assert_stops(&lab, "is not a version");
  lab.variables.insert("MAKO_AGENT_VERSION", "26.12.1".into());
  assert_stops(&lab, "Cannot download");

  let mut lab = Lab::bare("Linux");
  lab.variables.insert("MAKO_AGENT_STATE", "/tmp/a\"b".into());
  assert_stops(&lab, "because of a character");
}

#[test]
fn it_changes_nothing_with_no_login_on_the_screen_of_a_mac() {
  let mut lab = Lab::new("Darwin");
  fs::write(lab.path("no-login"), "").unwrap();
  let (is_installed, said) = lab.install(&[]);
  assert!(!is_installed && said.contains("Nothing was changed."), "{said}");
  assert!(!said.contains("Downloading"), "{said}");
  lab.assert_untouched();

  fs::remove_file(lab.path("no-login")).unwrap();
  let (is_installed, said) = lab.install(&[]);
  assert!(is_installed, "{said}");
  let read = |lab: &Lab| (fs::read(lab.agent()).unwrap(), fs::read(lab.service()).unwrap());
  let before = read(&lab);
  let process = fs::read(lab.path("pid")).unwrap();

  // The release now holds another program, and the user wants another setting.
  lab.stand_in("other", "exit 0");
  lab.release(&lab.path("bin/other"));
  lab.variables.insert("MAKO_AGENT_NO_UPDATE", "true".into());
  fs::write(lab.path("no-login"), "").unwrap();
  let (is_installed, said) = lab.install(&[]);
  assert!(!is_installed && said.contains("Nothing was changed."), "{said}");
  assert!(read(&lab) == before);
  assert_eq!(fs::read(lab.path("pid")).unwrap(), process);
}

#[test]
fn it_gives_a_command_that_keeps_the_settings() {
  for (setting, is_refused) in [("true", true), ("false", false)] {
    let mut lab = Lab::new("Linux");
    fs::write(lab.path("no-systemd"), "").unwrap();
    lab.variables.insert("MAKO_AGENT_NO_UPDATE", setting.into());
    let (_, said) = lab.install(&[]);
    let command = said
      .lines()
      .find(|line| line.trim().starts_with("MAKO_AGENT_STATE="))
      .unwrap();
    let mut shell = Command::new("/bin/sh");
    shell
      .env_clear()
      .env("HOME", lab.path("home"))
      .arg("-c")
      .arg(format!("exec env {}", command.trim()));
    assert_eq!(lab.orders_of(shell) == Some(UpdateOrders::Off), is_refused, "{setting}");
  }
}

#[test]
fn it_keeps_the_approvals_for_the_next_run() {
  for system in ["Darwin", "Linux"] {
    let mut lab = Lab::new(system);
    let state = lab.path("own 'state' folder");
    lab.variables.insert("MAKO_AGENT_STATE", state.display().to_string());
    let (is_installed, said) = lab.install(&[]);
    assert!(is_installed, "{said}");
    let (program, state) = (lab.agent(), state.display().to_string());
    let command = format!("\"{}\" approve --state \"{state}\"", program.display());
    assert_eq!(approve_command(&said), Some(command.as_str()));
    let approved = lab.approve(&command);
    assert!(approved.starts_with("Approved."), "{approved}");

    for version in [VERSION, "99.1.1"] {
      if version != VERSION {
        lab.release_as(version, AGENT.as_ref());
      }
      lab.variables.insert("MAKO_AGENT_VERSION", version.into());
      let (is_installed, said) = lab.install(&[]);
      assert!(is_installed, "{said}");
      let approvals = || lab.paste(&command.replace(" approve ", " approvals "));
      let mut list = approvals();
      // On a busy computer the new agent can take longer to answer than the command waits.
      for _ in 0..10 {
        if !list.starts_with("mako-agent: an agent holds") {
          break;
        }
        list = approvals();
      }
      assert!(list.starts_with("1 Mako is approved on this agent."), "{list}");
    }
    let (_, said) = lab.install(&["--uninstall"]);
    assert!(
      said.contains("its approvals and the changes it found are still in"),
      "{said}"
    );
    assert!(
      said.ends_with("An agent installed there again knows the same Makos.\n"),
      "{said}"
    );
    assert!(Path::new(&state).join("approvals.json").exists());
  }
}

#[test]
fn it_runs_nothing_of_a_script_that_breaks_off() {
  let lab = Lab::bare("Linux");
  let script = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../site/install")).unwrap();
  let end = script.trim_end().len();
  for length in [end / 2, end - 8, end - 1] {
    let (is_installed, said) = lab.pipe(&script[..length], &[]);
    assert!(!is_installed, "{said}");
    lab.assert_untouched();
  }
  assert!(!lab.path("calls").exists());
}

#[test]
fn it_says_how_to_approve_a_mako() {
  for system in ["Darwin", "Linux"] {
    let mut lab = Lab::new(system);
    let (_, said) = lab.install(&[]);
    // The program is not on the path.
    let command = format!("\"{}\" approve", lab.agent().display());
    let words = format!(
      "To approve your Mako, if you have not yet, press \"Not approved\" of this host on Servers, then\n\"Ask for \
       approval\". Then run here:\n  {command}\n"
    );
    assert!(said.ends_with(&words), "{said}");
    // The agent here is built for this system, so it has a default of its own when the script plays the other one.
    if cfg!(target_os = "macos") == (system == "Darwin") {
      let approved = lab.approve(&command);
      assert!(approved.starts_with("Approved."), "{approved}");
    }
    let path = std::env::var("PATH").unwrap();
    let bin = lab.path("bin").display().to_string();
    let programs = lab.path("home/.local/bin").display().to_string();
    lab.variables.insert("PATH", format!("{bin}:{programs}:{path}"));
    let (_, said) = lab.install(&[]);
    assert_eq!(approve_command(&said), Some("mako-agent approve"));

    // A release that cannot do it.
    lab.stand_in(
      "old",
      &format!("case \"$1\" in approve) exit 2 ;; esac; exec \"{AGENT}\" \"$@\""),
    );
    lab.release_as("26.12.2", &lab.path("bin/old"));
    lab.variables.insert("MAKO_AGENT_VERSION", "26.12.2".into());
    let (is_installed, said) = lab.install(&[]);
    assert!(is_installed && !said.contains("approv"), "{said}");
  }
}

#[test]
fn it_says_how_to_start_the_agent_with_no_systemd() {
  let lab = Lab::new("Linux");
  fs::write(lab.path("no-systemd"), "").unwrap();
  let (is_installed, said) = lab.install(&[]);
  assert!(
    is_installed && said.contains("This is not a service") && !said.contains("runs now"),
    "{said}"
  );
  assert!(approve_command(&said).is_some(), "{said}");
  assert!(lab.agent().exists() && !lab.service().exists());
}

#[test]
fn it_says_what_an_administrator_has_to_do_for_lingering() {
  let lab = Lab::new("Linux");
  let (_, said) = lab.install(&[]);
  assert!(said.contains("sudo loginctl enable-linger"), "{said}");
  fs::write(lab.path("linger"), "yes").unwrap();
  let (_, said) = lab.install(&[]);
  assert!(
    !said.contains("sudo") && said.contains("starts with this computer"),
    "{said}"
  );
}

#[test]
fn it_says_what_others_can_do_with_the_agent() {
  let last = |settings: &[(&'static str, &str)], version: &str| {
    let mut lab = Lab::bare("Linux");
    lab.variables.insert("MAKO_AGENT_LISTEN", "127.0.0.1:7332".into());
    // Nothing starts, so that the port may be in use here.
    fs::write(lab.path("no-systemd"), "").unwrap();
    lab.release_as(version, AGENT.as_ref());
    lab.variables.insert("MAKO_AGENT_VERSION", version.into());
    for (name, setting) in settings {
      lab.variables.insert(name, (*setting).into());
    }
    let (is_installed, said) = lab.install(&[]);
    assert!(is_installed, "{said}");
    let (_, last) = said.split_once("  squid\n").unwrap();
    let (last, _) = last.split_once("To approve your Mako").unwrap();
    last.replace(&lab.path("").display().to_string(), "")
  };
  let all = "the stats, hardware, software, containers and open ports of this host";
  let stats = "the stats of this host";
  let says = |sees: &str, can_update: bool| {
    let more = if can_update { ", and update the agent" } else { "" };
    format!("Anyone who can reach port 7332 can see {sees}{more}.\nSo keep it on a network you trust.\n")
  };
  let basics = "the CPU, GPU, memory, disk, network, load and temperatures of this host";
  let guarded = says(basics, false) + "The agent shows the rest only to a Mako that you approve here.\n";
  let token = "Mako also asks for a token. To see it, run:\n  \"home/.local/bin/mako-agent\" --state \
               \"home/.local/state/mako-agent\" token\n";
  let (inventory, update) = ("MAKO_AGENT_NO_INVENTORY", "MAKO_AGENT_NO_UPDATE");
  assert_eq!(last(&[], VERSION), guarded);
  assert_eq!(last(&[(inventory, "true"), (update, "true")], VERSION), guarded);
  // These keep nothing back.
  assert_eq!(last(&[], "26.12.3"), says(all, true));
  let old = "26.12.4";
  assert_eq!(last(&[(inventory, "false"), (update, "false")], old), says(all, true));
  assert_eq!(last(&[(update, "true")], old), says(all, false));
  assert_eq!(last(&[(inventory, "true")], old), says(stats, true));
  assert_eq!(last(&[(inventory, "true"), (update, "true")], old), says(stats, false));
  assert_eq!(last(&[], "26.12.2"), says(stats, true));
  assert_eq!(last(&[], "26.12.1"), token);
}

#[test]
fn it_shares_an_inventory_unless_the_setting_keeps_it() {
  for system in ["Darwin", "Linux"] {
    let mut lab = Lab::new(system);
    // A run with no setting keeps the one before it.
    for (setting, expected) in [
      (None, true),
      (Some("true"), false),
      (None, false),
      (Some("false"), true),
      (None, true),
    ] {
      lab.variables.remove("MAKO_AGENT_NO_INVENTORY");
      if let Some(setting) = setting {
        lab.variables.insert("MAKO_AGENT_NO_INVENTORY", setting.into());
      }
      let (is_installed, said) = lab.install(&[]);
      assert!(is_installed, "{said}");
      assert_eq!(lab.looks(), Some(expected), "{system}, {setting:?}");
    }
  }
}

#[test]
fn it_shares_one_state_folder_with_a_shell_and_keeps_it() {
  for system in ["Darwin", "Linux"] {
    for has_folder in [false, true] {
      let mut lab = Lab::new(system);
      let default = if system == "Darwin" {
        "home/Library/Application Support/mako-agent"
      } else {
        "home/.local/state/mako-agent"
      };
      let mut state = lab.path(default);
      if has_folder {
        let folder = lab.path("own state");
        lab.variables.insert("XDG_STATE_HOME", folder.display().to_string());
        state = folder.join("mako-agent");
      }
      let (is_installed, said) = lab.install(&[]);
      assert!(is_installed, "{said}");
      assert!(said.contains("squid:") && said.contains("can see the CPU"), "{said}");
      let token = lab.token(Some(&state));
      // The agent here is built for this system, so it has a default of its own when the script plays the other one.
      if cfg!(target_os = "macos") == (system == "Darwin") || has_folder {
        assert_eq!(lab.token(None), token);
      }

      // The next run comes from a shell that knows none of this.
      let variables = std::mem::take(&mut lab.variables);
      let before = fs::read_to_string(lab.service()).unwrap();
      // Without its address the agent would listen on every one.
      assert!(before.contains(&variables["MAKO_AGENT_LISTEN"]), "{before}");
      let (is_installed, said) = lab.install(&[]);
      assert!(is_installed, "{said}");
      assert_eq!(fs::read_to_string(lab.service()).unwrap(), before);
      assert_eq!(lab.token(Some(&state)), token);

      lab.variables = variables;
      let changes = state.join("changes.jsonl");
      fs::write(&changes, "").unwrap();
      let (is_removed, said) = lab.install(&["--uninstall"]);
      assert!(
        changes.exists() && said.contains("the changes it found are still in"),
        "{said}"
      );
      assert!(is_removed && said.contains(&state.display().to_string()), "{said}");
      assert!(!lab.agent().exists() && !lab.service().exists() && !lab.path("pid").exists());
      assert!(state.is_dir());
    }
  }
}

#[test]
fn it_shows_the_log_of_an_agent_that_does_not_start() {
  let mut lab = Lab::new("Linux");
  let taken = TcpListener::bind("127.0.0.1:0").unwrap();
  let address = taken.local_addr().unwrap().to_string();
  lab.variables.insert("MAKO_AGENT_LISTEN", address);
  // The script looks 20 times. An agent that never ends is stopped after a minute.
  lab.stand_in("sleep", &format!("{START}wait_for up; wait_for end; stop"));
  let (is_installed, said) = lab.install(&[]);
  assert!(
    !is_installed && said.contains("in use") && said.contains("did not start"),
    "{said}"
  );
  assert!(!said.contains("approv"), "{said}");
}

/// A service or a script that was made for 26.12.1 can hold any of these.
#[test]
fn it_starts_as_the_first_release_was_started() {
  for (arguments, variable) in [
    (&["run", "--no-update"][..], None),
    (&["run"], Some("true")),
    (&[], Some("true")),
  ] {
    let lab = Lab::bare("Linux");
    let state = lab.path("state");
    let listen = &lab.variables["MAKO_AGENT_LISTEN"];
    let mut command = Command::new(AGENT);
    command.env_clear().env("HOME", lab.path("home"));
    if arguments.is_empty() {
      command.env("MAKO_AGENT_LISTEN", listen).env("MAKO_AGENT_STATE", &state);
    } else {
      command
        .args(arguments)
        .arg("--listen")
        .arg(listen)
        .arg("--state")
        .arg(&state);
    }
    command.envs(variable.map(|value| ("MAKO_AGENT_NO_UPDATE", value)));
    assert_eq!(lab.orders_of(command), Some(UpdateOrders::Off));
  }
}

#[test]
fn it_stops_with_no_tool_to_check_the_download() {
  let mut lab = Lab::bare("Linux");
  fs::create_dir(lab.path("few")).unwrap();
  for tool in [
    "awk", "basename", "cat", "cp", "grep", "id", "mktemp", "rm", "sed", "tar",
  ] {
    let found = std::env::split_paths(&std::env::var("PATH").unwrap())
      .map(|folder| folder.join(tool))
      .find(|file| file.exists());
    symlink(found.unwrap(), lab.path("few").join(tool)).unwrap();
  }
  let path = format!("{}:{}", lab.path("bin").display(), lab.path("few").display());
  lab.variables.insert("PATH", path);
  let (is_installed, said) = lab.install(&[]);
  assert!(
    !is_installed && said.contains("needs sha256sum, shasum or openssl"),
    "{said}"
  );
  lab.assert_untouched();
}

#[test]
fn it_takes_the_order_to_update_unless_the_setting_refuses_it() {
  // The agent of a test may be built with no update key, and then it says that it cannot update.
  let accepted = if mako_updater::Updater::agent().can_install() {
    UpdateOrders::Accepted
  } else {
    UpdateOrders::Impossible
  };
  for system in ["Darwin", "Linux"] {
    let mut lab = Lab::new(system);
    // A run with no setting keeps the one before it.
    for (setting, expected) in [
      (None, accepted),
      (Some("true"), UpdateOrders::Off),
      (None, UpdateOrders::Off),
      (Some("false"), accepted),
    ] {
      lab.variables.remove("MAKO_AGENT_NO_UPDATE");
      if let Some(setting) = setting {
        lab.variables.insert("MAKO_AGENT_NO_UPDATE", setting.into());
      }
      let (is_installed, said) = lab.install(&[]);
      assert!(is_installed, "{said}");
      assert_eq!(lab.orders(), Some(expected), "{system}, {setting:?}");
    }
  }
}
