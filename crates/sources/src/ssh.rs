use std::{path::Path, process::Stdio, time::Duration};

use mako_collector::{Group, Heard, Parser, inventory};
use mako_model::{Inventory, Target};
use tokio::{
  io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
  pin,
  process::{Child, Command},
  time::{Instant, sleep_until, timeout, timeout_at},
};

use crate::{
  Error, Event,
  pace::Pace,
  ping::Ping,
  source::{Looks, Reporter},
};

/// How long a host may send neither the quick numbers nor a line of a whole reading before it counts as lost.
const PATIENCE: Duration = Duration::from_secs(45);
/// How long a host that does not show rests between two readings.
const REST: Duration = Duration::from_secs(2);
/// How `ssh` ends when something of its own failed. Any other number comes from the host.
const SSH_FAILED: i32 = 255;

/// What a host works on, and when Mako asks it for more. It has one job of each group at most, so none ever waits.
#[derive(Default)]
struct Requests {
  busy: Vec<Group>,
  /// From when the pause before the next request counts: for the quick numbers or a whole reading, for the slow values
  /// and for the GPUs. It is absent before the first one.
  since: [Option<Instant>; 3],
  /// How often to ask for each group, or nothing for a whole reading now and then.
  step: Option<Duration>,
}

impl Requests {
  fn asked(&mut self, group: Group, now: Instant) {
    // A small delay does not move the later ones.
    let due = self.due(group).filter(|due| now < *due + self.pause());
    self.since[slot(group)] = Some(due.unwrap_or(now));
    self.busy.push(group);
  }

  fn due(&self, group: Group) -> Option<Instant> {
    self.since[slot(group)].map(|since| since + self.pause())
  }

  fn ended(&mut self, group: Group, now: Instant) {
    self.busy.retain(|busy| *busy != group);
    if group == Group::All {
      self.since[slot(group)] = Some(now);
    }
  }

  /// The next request, and when it is due if that is not at once.
  fn next(&self) -> Option<(Group, Option<Instant>)> {
    if self.busy.contains(&Group::All) {
      return None;
    }
    let groups: &[Group] = if self.step.is_some() {
      &[Group::Quick, Group::Slow, Group::Gpu]
    } else if self.busy.is_empty() {
      &[Group::All]
    } else {
      // A whole reading would start a second job of the group that is still at it.
      &[Group::Quick]
    };
    let free = groups.iter().filter(|group| !self.busy.contains(group));
    free.map(|group| (*group, self.due(*group))).min_by_key(|(_, due)| *due)
  }

  fn pause(&self) -> Duration {
    self.step.unwrap_or(REST)
  }
}

/// Reads a host over SSH. Linux hosts and Macs with a short redraw time can answer each group separately.
pub async fn run(program: &Path, host: &Target, pace: &mut Pace, reporter: &mut Reporter) -> Result<(), Error> {
  let mut child = shell(program, host)?;
  let (Some(mut stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
  else {
    return Err(Error::Closed);
  };
  let complaint = tokio::spawn(complaint(stderr));
  // No alert reads a process.
  let mut outgoing = mako_collector::script(!reporter.is_watcher()).into_bytes();
  let mut ping = Ping::new(Instant::now());
  let mut started = None;
  let mut lines = BufReader::new(stdout).take(inventory::OUTPUT_LIMIT).lines();
  let mut parser = Parser::default();
  let mut connected = false;
  let mut lost_at = Instant::now() + PATIENCE;
  // Absent until the host is ready.
  let mut requests: Option<Requests> = None;
  let next = look(program, host, reporter.looks());
  pin!(next);
  loop {
    ping.check(Instant::now());
    let request = requests.as_mut().and_then(|requests| {
      requests.step = pace.shown().filter(|_| parser.has_groups(pace.fast().is_some()));
      requests.next()
    });
    tokio::select! {
      // Keep reading and counting down even when the host takes no input.
      written = stdin.write(&outgoing), if !outgoing.is_empty() => {
        match written {
          Ok(count) if count > 0 => { outgoing.drain(..count); }
          // A host that ends early closes this. Its output ends then too, and `ssh` says why.
          _ => outgoing.clear(),
        }
      }
      () = sleep_until(ping.wake()), if ping.waiting() => {},
      line = timeout_at(lost_at, lines.next_line()) => {
        let line = line??;
        // The end of a line may be missing here, so what came of it does not count.
        if lines.get_ref().limit() == 0 {
          return Err(Error::Ssh(inventory::Error::TooLong.to_string()));
        }
        let Some(line) = line else {
          break;
        };
        if let Some(number) = line.strip_prefix("@@ pong ") {
          if let Ok(number) = number.parse() {
            ping.answer(Instant::now(), number);
          }
          continue;
        }
        ping.received(line.len() + 1);
        match parser.push(&line)? {
          Heard::End(group, snapshot) => {
            lines.get_mut().set_limit(inventory::OUTPUT_LIMIT);
            if let Some(requests) = &mut requests {
              requests.ended(group, Instant::now());
            }
            if matches!(group, Group::All | Group::Quick) {
              let now = Instant::now();
              if let Some(started) = started.take() {
                ping.reading_ended(now - started);
              }
            }
            if let Some(snapshot) = snapshot {
              if !connected {
                reporter.send(Event::Connected("key login · no agent".into())).await;
                connected = true;
              }
              let snapshot = snapshot.with_latency(ping.latency(Instant::now())).with_clean_names();
              reporter.send(Event::Snapshot(Box::new(snapshot))).await;
            }
            if matches!(group, Group::All | Group::Quick) {
              // Counts from here, since a slow listener is no fault of the host.
              lost_at = Instant::now() + PATIENCE;
            }
          }
          Heard::Other => {}
          Heard::Part(group) => {
            // The parser counts the length of each answer. This is for a line with no end.
            lines.get_mut().set_limit(inventory::OUTPUT_LIMIT);
            if group == Group::All {
              lost_at = Instant::now() + PATIENCE;
            }
          }
          Heard::Ready => {
            requests = Some(Requests::default());
          }
        }
      }
      () = pace.changed() => {},
      group = async {
        let (group, due) = request?;
        if let Some(due) = due {
          sleep_until(due).await;
        }
        Some(group)
      }, if request.is_some() && outgoing.is_empty() => if let (Some(group), Some(requests)) = (group, &mut requests) {
        let now = Instant::now();
        if matches!(group, Group::All | Group::Quick) {
          started = Some(now);
          if let Some(number) = ping.due(now) {
            outgoing.extend_from_slice(format!("ping {number}\n").as_bytes());
          }
        }
        requests.asked(group, now);
        outgoing.extend_from_slice(group.request().as_bytes());
      },
      result = &mut next, if connected => {
        reporter.look(result.map(Inventory::with_clean_names)).await;
        next.set(look(program, host, reporter.looks()));
      }
    }
  }
  let complaint = timeout(Duration::from_secs(5), complaint).await?.unwrap_or_default();
  let status = timeout(Duration::from_secs(5), child.wait()).await??;
  Err(if connected {
    Error::Ssh(last_line(&complaint))
  } else {
    explain(&complaint, status.code().unwrap_or(SSH_FAILED))
  })
}

/// What `ssh` or the host complained about. A host can send a text of its own in any encoding.
async fn complaint(stderr: impl AsyncReadExt + Unpin) -> String {
  let mut bytes = Vec::new();
  let _ = stderr.take(64 * 1024).read_to_end(&mut bytes).await;
  String::from_utf8_lossy(&bytes).into_owned()
}

/// Says why `ssh` ended before the host sent anything. It ends with the same number for a refused login and for a host
/// that does not answer, so its words decide. They are English on every system. A host can send a text of its own
/// before them, so only the last two lines count.
fn explain(complaint: &str, code: i32) -> Error {
  let last = last_line(complaint);
  if code != SSH_FAILED {
    return Error::SshShell(last);
  }
  let mut end = complaint
    .lines()
    .map(str::trim)
    .filter(|line| !line.is_empty())
    .rev()
    .take(2);
  if last == "Host key verification failed." {
    Error::SshHostKey(last)
  } else if end.any(is_refusal) {
    Error::SshLogin(last)
  } else {
    Error::Ssh(last)
  }
}

/// Whether `ssh` says here that the host took no key, such as `me@pi.lan: Permission denied (publickey,password).`
fn is_refusal(line: &str) -> bool {
  let methods = line
    .strip_suffix(").")
    .and_then(|line| line.rsplit_once("Permission denied ("));
  let is_denied = methods.is_some_and(|(who, methods)| {
    (who.is_empty() || who.ends_with(": "))
      && methods
        .chars()
        .all(|letter| letter.is_ascii_alphanumeric() || ",-".contains(letter))
  });
  is_denied || line.starts_with("Received disconnect from ") && line.ends_with(": Too many authentication failures")
}

fn last_line(complaint: &str) -> String {
  complaint
    .lines()
    .map(str::trim)
    .rfind(|line| !line.is_empty())
    .unwrap_or("connection closed")
    .to_owned()
}

/// Looks at the host when that is due, over a connection of its own. So a look that takes long holds no reading up.
async fn look(program: &Path, host: &Target, looks: Looks) -> Result<Inventory, String> {
  looks.due().await;
  let look = timeout(inventory::PATIENCE, read(program, host)).await;
  look
    .map_err(|_| inventory::Error::Slow.to_string())?
    .map_err(|error| error.to_string())
}

async fn read(program: &Path, host: &Target) -> Result<Inventory, Error> {
  let mut child = shell(program, host)?;
  let (Some(mut stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
  else {
    return Err(Error::Closed);
  };
  let mut bytes = Vec::new();
  let write = async move {
    // A host that ends early closes this, and then the end of the look is missing.
    let _ = stdin.write_all(inventory::SCRIPT.as_bytes()).await;
    let _ = stdin.shutdown().await;
    std::future::pending().await
  };
  let output = async {
    let result = stdout.take(inventory::OUTPUT_LIMIT + 1).read_to_end(&mut bytes).await;
    // Ends one that has more to send, which would else wait for a reader.
    let _ = child.start_kill();
    result
  };
  // Once the host is done, nobody may be left to read the rest of the script.
  let (output, complaint) = tokio::select! {
    heard = async { tokio::join!(output, complaint(stderr)) } => heard,
    never = write => never,
  };
  output?;
  if bytes.len() as u64 > inventory::OUTPUT_LIMIT {
    return Err(Error::Ssh(inventory::Error::TooLong.to_string()));
  }
  inventory::parse(&String::from_utf8_lossy(&bytes)).map_err(|error| {
    Error::Ssh(if complaint.trim().is_empty() {
      error.to_string()
    } else {
      last_line(&complaint)
    })
  })
}

/// Starts a shell on the host that reads a script.
fn shell(program: &Path, host: &Target) -> Result<Child, Error> {
  let (destination, port) = host.endpoint()?;
  let mut command = Command::new(program);
  command.args([
    "-T",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ServerAliveCountMax=2",
    "-o",
    "ServerAliveInterval=10",
    "-o",
    "StrictHostKeyChecking=accept-new",
  ]);
  if let Some(port) = port {
    command.args(["-p", &port.to_string()]);
  }
  #[cfg(windows)]
  command.creation_flags(0x0800_0000);
  let child = command
    .args(["--", &destination, "sh -s"])
    .kill_on_drop(true)
    .stderr(Stdio::piped())
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .spawn()
    .map_err(Error::SshProgram)?;
  Ok(child)
}

/// The place of a group in `Requests::since`.
fn slot(group: Group) -> usize {
  match group {
    Group::All | Group::Quick => 0,
    Group::Slow => 1,
    Group::Gpu => 2,
  }
}

/// A stand-in for the `ssh` program in tests, which does what a test tells it to.
#[cfg(all(unix, any(test, feature = "stand-in")))]
pub mod stand_in {
  use std::path::PathBuf;

  use super::Path;

  pub struct StandIn<'folder>(&'folder Path);

  impl<'folder> StandIn<'folder> {
    /// Puts the program into this folder, where it lets everyone in and runs the script on this computer.
    pub fn new(folder: &'folder Path) -> Self {
      std::os::unix::fs::symlink(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests-data/ssh"),
        folder.join("ssh"),
      )
      .unwrap();
      let program = Self(folder);
      program.let_in();
      program
    }

    /// Prints this and ends with this number from now on.
    pub fn fail(&self, complaint: &str, code: i32) {
      std::fs::write(self.0.join("stderr"), complaint).unwrap();
      std::fs::write(self.0.join("code"), code.to_string()).unwrap();
    }

    pub fn let_in(&self) {
      std::fs::write(self.0.join("stderr"), "").unwrap();
      for name in ["code", "script"] {
        let _ = std::fs::remove_file(self.0.join(name));
      }
    }

    pub fn path(&self) -> PathBuf {
      self.0.join("ssh")
    }

    /// Runs this in the place of the script that comes from now on.
    pub fn run(&self, script: &str) {
      std::fs::write(self.0.join("script"), script).unwrap();
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod complaint {
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test]
    async fn it_keeps_what_follows_a_text_in_another_encoding() {
      let text = super::super::complaint(&b"Gr\xfc\xdfe\nPermission denied (publickey).\n"[..]).await;
      assert_eq!(last_line(&text), "Permission denied (publickey).");
    }
  }

  mod explain {
    use pretty_assertions::assert_eq;

    use super::*;

    const BANNER: &str = "Welcome.\nme@pi.lan: Permission denied (publickey).\nHost key verification failed.\n\n";
    const CHANGED: &str = "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r
@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r
@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r
Someone could be eavesdropping on you right now (man-in-the-middle attack)!\r
Host key for pi.lan has changed and you have requested strict checking.\r
Host key verification failed.\r
";

    fn kind(complaint: &str, code: i32) -> &'static str {
      match explain(complaint, code) {
        Error::Ssh(_) => "offline",
        Error::SshHostKey(_) => "host key",
        Error::SshLogin(_) => "login",
        Error::SshShell(_) => "shell",
        other => panic!("{other}"),
      }
    }

    #[test]
    fn it_keeps_the_last_line_for_the_screen() {
      let refused = explain("a banner\r\nme@pi.lan: Permission denied (publickey).\r\n\r\n", 255);
      assert_eq!(refused.to_string(), "me@pi.lan: Permission denied (publickey).");
      assert_eq!(explain(CHANGED, 255).to_string(), "Host key verification failed.");
      assert_eq!(explain("", 255).to_string(), "connection closed");
      assert_eq!(
        explain("sh: not found\n", 127).to_string(),
        "the login works, but the host cannot run sh: sh: not found"
      );
    }

    #[test]
    fn it_names_a_changed_host_key() {
      assert_eq!(kind(CHANGED, 255), "host key");
      assert_eq!(kind(&format!("{BANNER}{CHANGED}"), 255), "host key");
    }

    #[test]
    fn it_names_a_refused_login() {
      for complaint in [
        "Permission denied (publickey).\n",
        "me@pi.lan: Permission denied (publickey,keyboard-interactive).\r\n",
        "Received disconnect from 192.0.2.7 port 22:2: Too many authentication failures\nDisconnected from 192.0.2.7 \
         port 22\n",
        "me@jump.lan: Permission denied (publickey,password).\nConnection closed by UNKNOWN port 65535\n",
      ] {
        assert_eq!(kind(complaint, 255), "login", "{complaint}");
        assert_eq!(
          kind(&format!("Welcome.\nNo entry.\n{complaint}"), 255),
          "login",
          "{complaint}"
        );
      }
    }

    #[test]
    fn it_says_when_the_host_cannot_run_the_script() {
      for (complaint, code) in [
        ("bash: line 1: sh: command not found\n", 127),
        ("sh: Permission denied\n", 126),
        (
          "'sh' is not recognized as an internal or external command,\r\noperable program or batch file.\r\n",
          1,
        ),
      ] {
        assert_eq!(kind(complaint, code), "shell", "{complaint}");
      }
    }

    #[test]
    fn it_takes_everything_else_as_no_answer() {
      for complaint in [
        "ssh: Could not resolve hostname pi.lan: Name or service not known\n",
        "ssh: connect to host pi.lan port 22: Verbindungsaufbau abgelehnt\n",
        "ssh: connect to host pi.lan port 22: Permission denied\n",
        "Connection timed out during banner exchange\nConnection to 192.0.2.7 port 22 timed out\n",
        "kex_exchange_identification: Connection closed by remote host\nConnection closed by 192.0.2.7 port 22\n",
        "Timeout, server pi.lan not responding.\n",
        "",
      ] {
        assert_eq!(
          kind(&format!("{BANNER}\nMore of it.\n{complaint}"), 255),
          "offline",
          "{complaint}"
        );
      }
    }
  }

  #[cfg(unix)]
  mod look {
    use std::os::unix::fs::PermissionsExt;

    use mako_model::SourceType;
    use pretty_assertions::assert_eq;

    use super::*;

    /// Another test that starts a program would hold the new one open for a moment, and then it cannot start.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Looks through a program that takes the place of `ssh`. `$last` is the command for the host.
    async fn look_with(script: &str) -> Result<Inventory, String> {
      let _turn = ONE_AT_A_TIME.lock().await;
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("ssh");
      let text = format!("#!/bin/sh\nfor last; do :; done\n{script}\n");
      std::fs::write(&path, text).unwrap();
      std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
      let host = Target::new("pi", "pi@192.0.2.7", SourceType::Ssh);
      super::super::look(&path, &host, Looks::after(None)).await
    }

    #[tokio::test]
    async fn it_fails_when_the_connection_breaks_half_way() {
      let half = "cat > /dev/null; printf '@@ on Linux\\n@@ kernel\\n 6.1\\n 0\\n'";
      assert_eq!(look_with(half).await, Err("the look ended half way".into()));
      let broken = format!("{half}; echo 'client_loop: send disconnect: Broken pipe' >&2; exit 255");
      let error = look_with(&broken).await.unwrap_err();
      assert_eq!(error, "client_loop: send disconnect: Broken pipe");
    }

    #[tokio::test]
    async fn it_reads_the_same_as_an_agent_would() {
      let folder = tempfile::tempdir().unwrap();
      let file = |name: &str| folder.path().join(name);
      let answer = [
        "@@ on Linux",
        "@@ system",
        " PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"",
        " 0",
        "@@ kernel",
        " 6.12.6-amd64",
        " 0",
        "@@ ports",
        " tcp 00000000:0016 100",
        " range 32768\t60999",
        " 0",
        "@@ pacman",
        " zlib 1:1.3.1-2",
        " 0",
        "@@ docker",
        " /db|postgres:18|sha256:bb|true|{}",
        " 0",
        "@@ end",
      ];
      // It hears the whole script first, as a shell on a host does.
      let script = format!(
        "[ \"$last\" = 'sh -s' ] && cat > '{}' && cat '{}'",
        file("script").display(),
        file("answer").display()
      );
      let text = answer.join("\n");
      std::fs::write(file("answer"), &text).unwrap();
      let inventory = look_with(&script).await.unwrap();
      assert_eq!(inventory, inventory::parse(&text).unwrap());
      assert_eq!(std::fs::read_to_string(file("script")).unwrap(), inventory::SCRIPT);
      assert!(inventory.facts().kernel().read().is_some());
      assert!(inventory.ports().read().is_some());
      assert!(
        inventory
          .software()
          .iter()
          .any(|source| source.items().read().is_some())
      );
      assert!(
        inventory
          .containers()
          .iter()
          .any(|source| source.items().read().is_some())
      );
      std::fs::write(file("answer"), answer[..answer.len() - 1].join("\n")).unwrap();
      let error = look_with(&script).await.unwrap_err();
      assert_eq!(error, "the look ended half way");
    }

    #[tokio::test]
    async fn it_refuses_far_too_much() {
      let error = look_with("echo '@@ on Linux'; echo '@@ kernel'; yes 2>/dev/null").await;
      assert_eq!(error, Err(inventory::Error::TooLong.to_string()));
    }
  }

  mod requests {
    use super::*;

    mod next {
      use pretty_assertions::assert_eq;

      use super::*;

      const STEP: Duration = Duration::from_millis(100);

      /// A host that needs this many steps for each group, on a clock that a test steps.
      struct Lab {
        /// Each request with its step.
        asked: Vec<(u32, Group)>,
        jobs: Vec<(u32, Group)>,
        now: u32,
        requests: Requests,
        start: Instant,
        takes: fn(Group) -> u32,
      }

      impl Lab {
        fn new(step: Option<Duration>, takes: fn(Group) -> u32) -> Self {
          let requests = Requests {
            step,
            ..Requests::default()
          };
          Self {
            asked: Vec::new(),
            jobs: Vec::new(),
            now: 0,
            requests,
            start: Instant::now(),
            takes,
          }
        }

        /// The steps in which it was asked for this.
        fn of(&self, group: Group) -> Vec<u32> {
          let asked = self.asked.iter().filter(|(_, asked)| *asked == group);
          asked.map(|(step, _)| *step).collect()
        }

        fn pass(&mut self, steps: u32) {
          for _ in 0..steps {
            let now = self.start + STEP * self.now;
            for (_, group) in self.jobs.extract_if(.., |(end, _)| *end <= self.now) {
              self.requests.ended(group, now);
            }
            while let Some((group, _)) = self.requests.next().filter(|(_, due)| due.is_none_or(|due| due <= now)) {
              assert!(self.jobs.iter().all(|(_, job)| *job != group && *job != Group::All));
              self.requests.asked(group, now);
              self.jobs.push((self.now + (self.takes)(group), group));
              self.asked.push((self.now, group));
            }
            self.now += 1;
          }
        }
      }

      #[test]
      fn it_asks_for_a_group_again_once_it_has_ended() {
        let mut lab = Lab::new(Some(STEP), |group| match group {
          Group::Gpu => 1000,
          Group::Quick => 4,
          _ => 1,
        });
        lab.pass(20);
        assert_eq!(lab.of(Group::Gpu), [0]);
        assert_eq!(lab.of(Group::Quick), [0, 4, 8, 12, 16]);
        assert_eq!(lab.of(Group::Slow).len(), 20);
      }

      #[test]
      fn it_asks_for_whole_readings_with_a_rest_after_each() {
        let mut lab = Lab::new(None, |_| 5);
        lab.pass(60);
        assert_eq!(lab.of(Group::All), [0, 25, 50]);
        assert_eq!(lab.asked.len(), 3);
      }

      #[test]
      fn it_changes_the_pace_with_no_gap_and_no_second_job() {
        let mut lab = Lab::new(None, |group| if group == Group::Gpu { 50 } else { 1 });
        lab.pass(10);
        lab.requests.step = Some(STEP);
        lab.pass(10);
        assert_eq!(lab.of(Group::Quick), (10..20).collect::<Vec<_>>());
        // The GPUs are at it until step 60, and hold up no quick number.
        lab.requests.step = None;
        lab.pass(80);
        assert_eq!(lab.of(Group::Quick)[10..], [39, 59]);
        assert_eq!(lab.of(Group::All), [0, 79]);
      }
    }
  }

  #[cfg(unix)]
  mod run {
    use std::{
      fs::File,
      io::{BufRead, Write},
    };

    use mako_model::{Latency, SourceType};
    use pretty_assertions::assert_eq;
    use tokio::sync::{mpsc, watch};

    use super::*;
    use crate::{
      MOST_EVENTS,
      clock::{self, LONG},
    };

    const FAST: Duration = Duration::from_millis(100);
    const REFUSED: &str = "me@pi.lan: Permission denied (publickey).";

    /// A named pipe between a test and the script of a host.
    struct Pipe(File);

    impl Pipe {
      fn new(path: &Path) -> Self {
        let status = std::process::Command::new("mkfifo").arg(path).status();
        assert!(status.unwrap().success());
        // With both ends here, it never looks closed to the script.
        Self(File::options().read(true).write(true).open(path).unwrap())
      }

      /// Lets a script go on that reads a line.
      fn go_on(&mut self) {
        self.0.write_all(b"\n").unwrap();
      }

      /// Each line that a script writes.
      fn lines(self) -> mpsc::UnboundedReceiver<String> {
        let (sender, receiver) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
          for line in std::io::BufReader::new(self.0).lines() {
            if sender.send(line.unwrap()).is_err() {
              return;
            }
          }
        });
        receiver
      }
    }

    /// Reads a host that answers each ping with its number, until a reading shows that an answer came. How long one took
    /// is for the tests of `Ping`.
    async fn exchange(address: &str) {
      let folder = tempfile::tempdir().unwrap();
      let ssh = stand_in::StandIn::new(folder.path());
      let file = |name: &str| std::fs::read_to_string(folder.path().join(name)).unwrap();
      ssh.run(&format!(
        r#"
        cd '{}'
        echo started >> starts
        while read -r line && [ "$line" != serve ]; do :; done
        echo '@@ ready Linux'
        count=0
        while read -r word rest; do
          if [ "$word" = ping ]; then
            echo "$rest" >> pings
            echo "@@ pong $rest"
            continue
          fi
          count=$((count + 1))
          printf 'all %s\n' '<' '|@@ uptime' "|$count 1" '|@@ stat' '|cpu 1 1 1 1 1 1 1 1' '|@@ load' '|1 1 1' '>'
        done"#,
        folder.path().display()
      ));
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let source = crate::Source::new(Target::new("pi", address, SourceType::Ssh));
      let task = tokio::spawn(source.with_ssh(ssh.path()).run(sender));
      let answered = async {
        loop {
          match receiver.recv().await.unwrap() {
            Event::Connected(_) => {}
            // On a busy computer Mako throws the time of an answer away, and says so.
            Event::Snapshot(snapshot) => match snapshot.latency() {
              Latency::Busy | Latency::Milliseconds(_) => break,
              Latency::NoAnswer | Latency::Pending => {}
              other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
          }
        }
      };
      timeout(PATIENCE * 2, answered).await.unwrap();
      task.abort();
      assert_eq!(file("starts"), "started\n");
      let pings = file("pings");
      for (index, number) in pings.lines().enumerate() {
        assert_eq!(number, (index + 1).to_string());
      }
    }

    #[tokio::test]
    async fn it_asks_again_after_each_answer_and_never_twice() {
      let folder = tempfile::tempdir().unwrap();
      let ssh = stand_in::StandIn::new(folder.path());
      let mut heard = Pipe::new(&folder.path().join("heard")).lines();
      let mut turn = Pipe::new(&folder.path().join("turn"));
      // The third answer waits for the test, and the host hears more requests meanwhile. What hears them outlives `ssh`,
      // so it reads all that Mako wrote. An answer that nobody takes any more ends with its own shell.
      ssh.run(&format!(
        r#"
        cd '{}'
        exec 3<&0 4>heard
        trap '' PIPE
        answer() (
          printf 'all %s\n' '<' '|@@ uptime' "|$1 1" '|@@ stat' '|cpu 1 1 1 1 1 1 1 1' '|@@ load' '|1 1 1' '>'
        )
        while read -r line && [ "$line" != serve ]; do :; done
        echo Welcome.
        echo '@@ ready Linux'
        count=0
        {{
          while read -r line; do
            case "$line" in ping\ *) continue ;; esac
            echo "$line" >&4
            count=$((count + 1))
            if [ $count = 3 ]; then
              {{ read -r _ <turn; echo answers >&4; answer 3; }} &
            else
              answer $count
            fi
          done
          echo end >&4
        }} <&3 &
        exec 3<&-
        wait"#,
        folder.path().display()
      ));
      let host = Target::new("pi", "pi.lan", SourceType::Ssh);
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let mut reporter = Reporter::new(sender, None);
      let path = ssh.path();
      let mut pace = Pace::new(None);
      let run = super::super::run(&path, &host, &mut pace, &mut reporter);
      let listen = async {
        let mut lines = Vec::new();
        for _ in 0..3 {
          lines.push(heard.recv().await.unwrap());
        }
        assert!(matches!(receiver.recv().await, Some(Event::Connected(_))));
        assert!(matches!(receiver.recv().await, Some(Event::Snapshot(_))));
        tokio::time::pause();
        let stopped = clock::stop();
        tokio::time::advance(REST * 2).await;
        turn.go_on();
        lines.push(heard.recv().await.unwrap());
        assert!(matches!(receiver.recv().await, Some(Event::Snapshot(_))));
        // This clock stopped between two milliseconds.
        tokio::time::advance(REST + Duration::from_millis(1)).await;
        lines.push(heard.recv().await.unwrap());
        (lines, stopped)
      };
      let (mut lines, _stopped) = tokio::select! {
        end = run => panic!("{end:?}"),
        lines = timeout(LONG, listen) => lines.unwrap(),
      };
      while lines.last().unwrap() != "end" {
        lines.push(timeout(LONG, heard.recv()).await.unwrap().unwrap());
      }
      let request = Group::All.request().trim_end();
      assert_eq!(lines, [request, request, request, "answers", request, "end"]);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn it_changes_its_pace_without_a_new_connection() {
      let folder = tempfile::tempdir().unwrap();
      let ssh = stand_in::StandIn::new(folder.path());
      let heard = folder.path().join("heard");
      let mut lines = Pipe::new(&heard).lines();
      ssh.run(&format!("tee '{}' | sh -s", heard.display()));
      let (wish, pace) = watch::channel(None);
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let source = crate::Source::new(Target::new("pi", "pi.lan", SourceType::Ssh));
      let task = tokio::spawn(source.with_ssh(ssh.path()).with_pace(pace).run(sender));
      let mut connections = 0;
      let mut last: Option<i64> = None;
      for (pace, group) in [
        (None, Group::All),
        (Some(FAST), Group::Quick),
        (None, Group::All),
        (Some(FAST * 50), Group::Quick),
      ] {
        wish.send_replace(pace);
        // The lines come in order, so this request came after the one that the pace before led to. A reading has to follow.
        let asked = async {
          let mut is_asked = false;
          loop {
            tokio::select! {
              line = lines.recv() => is_asked |= line.unwrap() == group.request().trim_end(),
              event = receiver.recv() => match event.unwrap() {
                Event::Connected(_) => connections += 1,
                Event::Snapshot(snapshot) => {
                  assert!(!snapshot.gpus_pending() && !snapshot.tasks_pending());
                  assert!(last.is_none_or(|last| last <= snapshot.at()));
                  last = Some(snapshot.at());
                  if is_asked {
                    return;
                  }
                }
                Event::Look(_) => {}
                other => panic!("{other:?}"),
              }
            }
          }
        };
        assert!(timeout(LONG, asked).await.is_ok(), "{pace:?}");
      }
      assert_eq!(connections, 1);
      task.abort();
    }

    #[tokio::test]
    async fn it_comes_back_by_itself_once_the_key_is_right() {
      let folder = tempfile::tempdir().unwrap();
      let ssh = stand_in::StandIn::new(folder.path());
      ssh.fail(&format!("No entry.\n{REFUSED}\n"), 255);
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let source = crate::Source::new(Target::new("pi", "pi.lan", SourceType::Ssh)).with_ssh(ssh.path());
      let task = tokio::spawn(source.run(sender));
      let mut next = async || timeout(LONG, receiver.recv()).await.unwrap().unwrap();
      let Event::Disconnected {
        reason,
        stop: None,
        ..
      } = next().await
      else {
        panic!("it stopped");
      };
      assert_eq!(reason, REFUSED);
      ssh.let_in();
      while !matches!(next().await, Event::Snapshot(_)) {}
      task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn it_ends_a_connection_that_sends_a_sample_with_no_end() {
      for output in ["yes", "tr '\\0' x </dev/zero"] {
        let folder = tempfile::tempdir().unwrap();
        let ssh = stand_in::StandIn::new(folder.path());
        ssh.run(&format!("{output} 2>/dev/null"));
        let host = Target::new("pi", "pi.lan", SourceType::Ssh);
        let mut reporter = Reporter::new(mpsc::channel(MOST_EVENTS).0, None);
        // So much takes a slow computer longer than Mako waits for a reading.
        let _stopped = clock::stop();
        let end = super::super::run(&ssh.path(), &host, &mut Pace::new(None), &mut reporter).await;
        assert_eq!(end.unwrap_err().to_string(), "the host sent far more than Mako reads");
      }
    }

    #[tokio::test(start_paused = true)]
    async fn it_loses_a_host_that_sends_no_reading() {
      // Each says when it has done a turn. One that prints then prints more than a pipe holds, so Mako has read of it.
      for script in [
        "turns :",
        "turns 'yes Welcome. | head -n 20000'",
        "echo '@@ ready Linux'; turns \"yes '@@ pong 1' | head -n 20000\"",
        // It answers for the GPUs alone. Mako asks again only once it has read the answer.
        "echo '@@ ready Linux'; while read -r word group; do \
         [ \"$word $group\" != 'read gpu' ] || { printf 'gpu <\\ngpu >\\n'; echo >&4; }; done",
      ] {
        let _stopped = clock::stop();
        let folder = tempfile::tempdir().unwrap();
        let ssh = stand_in::StandIn::new(folder.path());
        let mut heard = Pipe::new(&folder.path().join("heard")).lines();
        let mut turn = Pipe::new(&folder.path().join("turn"));
        ssh.run(&format!(
          "cd '{}'; exec 4>heard; turns() {{ while read -r _; do eval \"$1\"; echo >&4; done <turn; }}\n{script}",
          folder.path().display()
        ));
        let host = Target::new("pi", "pi.lan", SourceType::Ssh);
        let mut reporter = Reporter::new(mpsc::channel(MOST_EVENTS).0, None);
        let path = ssh.path();
        let mut pace = Pace::new(Some(watch::channel(Some(FAST)).1));
        let start = Instant::now();
        let turns = async {
          for _ in 0..20 {
            turn.go_on();
            heard.recv().await.unwrap();
            tokio::time::advance(Duration::from_secs(5)).await;
          }
        };
        let end = tokio::select! {
          biased;
          end = super::super::run(&path, &host, &mut pace, &mut reporter) => end,
          () = turns => panic!("{script}: it still waits"),
        };
        assert_eq!(end.unwrap_err().to_string(), "the host stopped answering");
        let waited = start.elapsed().as_secs();
        assert!((45..=50).contains(&waited), "{script}: {waited}");
      }
    }

    #[tokio::test]
    async fn it_measures_both_ways_over_one_session_with_or_without_a_port() {
      tokio::join!(exchange("alias"), exchange("alias:2222"));
    }

    #[tokio::test]
    async fn it_takes_each_name_of_a_host_as_one_short_line() {
      let folder = tempfile::tempdir().unwrap();
      let ssh = stand_in::StandIn::new(folder.path());
      let answer = [
        "@@ stat",
        "cpu 1 1 1 1 1 1 1 1",
        "@@ load",
        "1 1 1",
        "@@ volumes",
        "Filesystem Type 1024-blocks Used Available Capacity Mounted on",
        "/dev/sda1 ext4 100 40 60 40% /media/ta\u{202e}nk",
        "/dev/sdb1 ext4 200 40 160 20% /media/my  disk",
      ];
      // The same program answers a look, which does not start with a request.
      std::fs::write(
        folder.path().join("reading"),
        answer.map(|line| format!("all |{line}\n")).concat(),
      )
      .unwrap();
      let look = "@@ on Linux\n@@ kernel\n 6.1\u{202e}\n 0\n@@ end\n";
      std::fs::write(folder.path().join("look"), look).unwrap();
      ssh.run(&format!(
        r#"
        cd '{}'
        while read -r line; do
          if [ "$line" = serve ]; then
            echo '@@ ready Linux'
            count=0
            while read -r word rest; do
              [ "$word $rest" != 'read all' ] || {{ count=$((count + 1)); printf 'all %s\n' '<' '|@@ uptime' "|$count 1"; cat reading; echo 'all >'; }}
            done
            exit
          fi
        done
        cat look"#,
        folder.path().display()
      ));
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let source = crate::Source::new(Target::new("pi", "pi.lan", SourceType::Ssh))
        .with_looks(Looks::after(None))
        .with_ssh(ssh.path());
      let task = tokio::spawn(source.run(sender));
      let (mut volumes, mut kernel) = (None, None);
      while volumes.is_none() || kernel.is_none() {
        match timeout(LONG, receiver.recv()).await.unwrap().unwrap() {
          Event::Connected(_) => {}
          Event::Look(look) => kernel = look.unwrap().inventory().facts().kernel().read().cloned(),
          Event::Snapshot(snapshot) => {
            let names = snapshot.volumes().iter().map(|volume| volume.name().clone());
            volumes = Some(names.collect::<Vec<_>>());
          }
          other => panic!("{other:?}"),
        }
      }
      task.abort();
      let (volumes, kernel) = (volumes.unwrap(), kernel.unwrap());
      assert!(
        volumes.iter().any(|name| name.starts_with("/media/tank…")),
        "{volumes:?}"
      );
      assert!(volumes.iter().any(|name| name.starts_with("/media/my ")), "{volumes:?}");
      assert!(kernel.starts_with("6.1…"), "{kernel:?}");
    }

    #[tokio::test]
    async fn it_takes_any_number_of_samples_that_are_not_too_long() {
      let folder = tempfile::tempdir().unwrap();
      let ssh = stand_in::StandIn::new(folder.path());
      // Three of these are longer than one may be.
      ssh.run(
        "echo '@@ ready Linux'; i=0; while [ $i -lt 3 ]; do i=$((i + 1)); echo 'all <'; \
         printf 'all |%s\\n' '@@ uptime' \"$i 1\" '@@ stat' 'cpu 1 1 1 1 1 1 1 1' '@@ load' '1 1 1' '@@ filler'; \
         yes 'all |12' | head -c 8000000; echo 'all >'; done",
      );
      let host = Target::new("pi", "pi.lan", SourceType::Ssh);
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let mut reporter = Reporter::new(sender, None);
      let end = super::super::run(&ssh.path(), &host, &mut Pace::new(None), &mut reporter).await;
      assert_eq!(end.unwrap_err().to_string(), "connection closed");
      drop(reporter);
      let mut snapshots = 0;
      while let Some(event) = receiver.recv().await {
        snapshots += usize::from(matches!(event, Event::Snapshot(_)));
      }
      assert_eq!(snapshots, 2);
    }
  }
}
