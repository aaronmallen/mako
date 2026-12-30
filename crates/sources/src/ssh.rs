use std::{path::Path, process::Stdio, time::Duration};

use mako_collector::{Heard, Parser, READ_ALL, inventory};
use mako_model::{Inventory, Target};
use tokio::{
  io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
  pin,
  process::{Child, Command},
  time::{Instant, sleep_until, timeout, timeout_at},
};

use crate::{
  Error, Event,
  source::{Looks, Reporter},
};

/// How long a host may send no line of a reading before it counts as lost.
const PATIENCE: Duration = Duration::from_secs(45);
/// How long a host rests between two readings.
const REST: Duration = Duration::from_secs(2);
/// How `ssh` ends when something of its own failed. Any other number comes from the host.
const SSH_FAILED: i32 = 255;

pub async fn run(program: &Path, host: &Target, reporter: &mut Reporter) -> Result<(), Error> {
  let mut child = shell(program, host)?;
  let (Some(mut stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
  else {
    return Err(Error::Closed);
  };
  let complaint = tokio::spawn(complaint(stderr));
  // No alert reads a process.
  let script = mako_collector::script(!reporter.is_watcher());
  // A host that ends early closes this. Its output ends then too, and `ssh` says why.
  let _ = stdin.write_all(script.as_bytes()).await;
  let mut lines = BufReader::new(stdout).take(inventory::OUTPUT_LIMIT).lines();
  let mut parser = Parser::default();
  let mut connected = false;
  let mut lost_at = Instant::now() + PATIENCE;
  // When to ask for the next reading. It is absent while the host works on one, so that no two ever wait.
  let mut ask_at = None;
  let next = look(program, host, reporter.looks());
  pin!(next);
  loop {
    tokio::select! {
      line = timeout_at(lost_at, lines.next_line()) => {
        let line = line??;
        // The end of a line may be missing here, so what came of it does not count.
        if lines.get_ref().limit() == 0 {
          return Err(Error::Ssh(inventory::Error::TooLong.to_string()));
        }
        let Some(line) = line else {
          break;
        };
        match parser.push(&line)? {
          Heard::End(snapshot) => {
            // Each reading may be that long.
            lines.get_mut().set_limit(inventory::OUTPUT_LIMIT);
            lost_at = Instant::now() + PATIENCE;
            ask_at = Some(Instant::now() + REST);
            if let Some(snapshot) = snapshot {
              if !connected {
                reporter.send(Event::Connected("key login · polls every 2s".into()));
                connected = true;
              }
              reporter.send(Event::Snapshot(snapshot));
            }
          }
          Heard::Other => {}
          Heard::Part => lost_at = Instant::now() + PATIENCE,
          Heard::Ready => ask_at = Some(Instant::now()),
        }
      }
      () = sleep_until(ask_at.unwrap_or(lost_at)), if ask_at.is_some() => {
        ask_at = None;
        let _ = stdin.write_all(READ_ALL.as_bytes()).await;
      }
      result = &mut next, if connected => {
        reporter.look(result);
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

/// What `ssh` or the host complained about.
async fn complaint(stderr: impl AsyncReadExt + Unpin) -> String {
  let mut text = String::new();
  let _ = stderr.take(64 * 1024).read_to_string(&mut text).await;
  text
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
    use std::{os::unix::fs::PermissionsExt, path::PathBuf};

    use mako_model::SourceType;
    use pretty_assertions::assert_eq;

    use super::*;

    /// Another test that starts a program would hold the new one open for a moment, and then it cannot start.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Looks through a program that takes the place of `ssh`. `$last` is the command for the host.
    async fn look_with(name: &str, script: &str) -> Result<Inventory, String> {
      let _turn = ONE_AT_A_TIME.lock().await;
      let path: PathBuf = std::env::temp_dir().join(format!("mako-ssh-{}-{name}", std::process::id()));
      let text = format!("#!/bin/sh\nfor last; do :; done\n{script}\n");
      std::fs::write(&path, text).unwrap();
      std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
      let host = Target::new("pi", "pi@192.0.2.7", SourceType::Ssh);
      let result = super::super::look(&path, &host, Looks::after(None)).await;
      std::fs::remove_file(&path).unwrap();
      result
    }

    #[tokio::test]
    async fn it_fails_when_the_connection_breaks_half_way() {
      let half = "cat > /dev/null; printf '@@ on Linux\\n@@ kernel\\n 6.1\\n 0\\n'";
      assert_eq!(look_with("half", half).await, Err("the look ended half way".into()));
      let broken = format!("{half}; echo 'client_loop: send disconnect: Broken pipe' >&2; exit 255");
      let error = look_with("broken", &broken).await.unwrap_err();
      assert_eq!(error, "client_loop: send disconnect: Broken pipe");
    }

    #[tokio::test]
    async fn it_reads_the_same_as_an_agent_would() {
      let over_ssh = look_with("same", "exec sh -c \"$last\"").await.unwrap();
      let direct = inventory::read().unwrap();
      assert_eq!(over_ssh.facts(), direct.facts());
      assert_eq!(over_ssh.software(), direct.software());
      let names = |inventory: &Inventory| {
        let sources = inventory.containers().iter();
        sources
          .map(|source| (source.name().clone(), source.items().read().is_some()))
          .collect::<Vec<_>>()
      };
      assert_eq!(names(&over_ssh), names(&direct));
      assert!(over_ssh.ports().failure().is_none(), "{:?}", over_ssh.ports());
    }

    #[tokio::test]
    async fn it_refuses_far_too_much() {
      let error = look_with("much", "echo '@@ on Linux'; echo '@@ kernel'; yes 2>/dev/null").await;
      assert_eq!(error, Err(inventory::Error::TooLong.to_string()));
    }
  }

  #[cfg(unix)]
  mod run {
    use mako_model::SourceType;
    use pretty_assertions::assert_eq;
    use tokio::sync::mpsc;

    use super::*;

    const REFUSED: &str = "me@pi.lan: Permission denied (publickey).";

    #[tokio::test]
    async fn it_asks_again_after_each_answer_and_never_twice() {
      let folder = tempfile::tempdir().unwrap();
      let ssh = stand_in::StandIn::new(folder.path());
      let asked = folder.path().join("asked");
      ssh.run(&format!(
        "while read -r line && [ \"$line\" != serve ]; do :; done; echo Welcome.; echo '@@ ready Linux'; \
         while read -r line; do echo \"$line\" >> '{}'; [ \"$(wc -l < '{}')\" -lt 3 ] || continue; \
         printf 'all %s\\n' '<' '|@@ uptime' '|1 1' '|@@ stat' '|cpu 1 1 1 1 1 1 1 1' '|@@ load' '|1 1 1' '>'; done",
        asked.display(),
        asked.display()
      ));
      let host = Target::new("pi", "pi.lan", SourceType::Ssh);
      let (sender, mut receiver) = mpsc::unbounded_channel();
      let mut reporter = Reporter::new(sender, None);
      let path = ssh.path();
      let run = super::super::run(&path, &host, &mut reporter);
      // The third request gets no answer, so no other one follows.
      assert!(timeout(REST * 5, run).await.is_err());
      assert_eq!(std::fs::read_to_string(&asked).unwrap(), READ_ALL.repeat(3));
      assert!(matches!(receiver.recv().await, Some(Event::Connected(_))));
      assert!(matches!(receiver.recv().await, Some(Event::Snapshot(_))));
      drop(reporter);
      assert!(receiver.recv().await.is_none());
    }

    #[tokio::test]
    async fn it_comes_back_by_itself_once_the_key_is_right() {
      let folder = tempfile::tempdir().unwrap();
      let ssh = stand_in::StandIn::new(folder.path());
      ssh.fail(&format!("No entry.\n{REFUSED}\n"), 255);
      let (sender, mut receiver) = mpsc::unbounded_channel();
      let source = crate::Source::new(Target::new("pi", "pi.lan", SourceType::Ssh)).with_ssh(ssh.path());
      let task = tokio::spawn(source.run(sender));
      let mut next = async || {
        timeout(Duration::from_secs(60), receiver.recv())
          .await
          .unwrap()
          .unwrap()
      };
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

    #[tokio::test]
    async fn it_ends_a_connection_that_sends_a_sample_with_no_end() {
      for output in ["yes", "tr '\\0' x </dev/zero"] {
        let folder = tempfile::tempdir().unwrap();
        let ssh = stand_in::StandIn::new(folder.path());
        ssh.run(&format!("{output} 2>/dev/null"));
        let host = Target::new("pi", "pi.lan", SourceType::Ssh);
        let mut reporter = Reporter::new(mpsc::unbounded_channel().0, None);
        let path = ssh.path();
        let end = timeout(Duration::from_secs(20), super::super::run(&path, &host, &mut reporter)).await;
        assert_eq!(
          end.unwrap().unwrap_err().to_string(),
          "the host sent far more than Mako reads"
        );
      }
    }

    #[tokio::test]
    async fn it_loses_a_host_that_sends_no_reading() {
      for script in [
        "while echo Welcome.; do sleep 0.01; done",
        "echo '@@ ready Linux'; while echo '@@ pong 1'; do sleep 0.01; done",
      ] {
        let folder = tempfile::tempdir().unwrap();
        let ssh = stand_in::StandIn::new(folder.path());
        ssh.run(script);
        let host = Target::new("pi", "pi.lan", SourceType::Ssh);
        let mut reporter = Reporter::new(mpsc::unbounded_channel().0, None);
        let path = ssh.path();
        let run = super::super::run(&path, &host, &mut reporter);
        pin!(run);
        // Lets real lines come between the steps of the clock.
        tokio::time::pause();
        let mut waited = 0;
        let end = loop {
          tokio::select! {
            biased;
            end = &mut run => break end,
            _ = tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(50))) => {
              tokio::time::advance(Duration::from_secs(5)).await;
              waited += 5;
            }
          }
        };
        tokio::time::resume();
        assert_eq!(end.unwrap_err().to_string(), "the host stopped answering");
        assert!((45..=50).contains(&waited), "{waited}");
      }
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
      let (sender, mut receiver) = mpsc::unbounded_channel();
      let mut reporter = Reporter::new(sender, None);
      let end = super::super::run(&ssh.path(), &host, &mut reporter).await;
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
