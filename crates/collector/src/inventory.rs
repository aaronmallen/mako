mod containers;
mod facts;
mod ports;
mod software;

use std::{
  collections::HashMap,
  io::{Read, Write},
  process::{Child, Command, Stdio},
  sync::mpsc,
  time::Duration,
};

pub use facts::{addresses, computer_name, cpu_name};
use mako_model::{Inventory, Part};
pub use ports::{Listener, join};

/// How much a host may send. One with 10,000 packages sends less than a tenth of this.
pub const OUTPUT_LIMIT: u64 = 16 * 1024 * 1024;

/// How long a look may take. The script gives up on each of its commands long before that.
pub const PATIENCE: Duration = Duration::from_secs(180);

/// Prints what a Linux or macOS host is. It needs a plain `sh` and no root, and writes nothing.
pub const SCRIPT: &str = include_str!("inventory.sh");

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("the look ended half way")]
  Cut,
  #[error("{0}")]
  Io(#[from] std::io::Error),
  #[error("the look took too long")]
  Slow,
  #[error("the host sent far more than Mako reads")]
  TooLong,
  #[error("Mako cannot look at {0} hosts")]
  Unsupported(String),
}

/// What the script printed, by the name of each part.
struct Frame<'a> {
  sections: HashMap<&'a str, Section<'a>>,
  system: System,
}

impl<'a> Frame<'a> {
  /// Fails when the end is missing, so that half a list never counts as a whole one.
  fn parse(text: &'a str) -> Result<Self, Error> {
    let mut lines = text.lines();
    let system = lines
      .by_ref()
      .find_map(|line| line.strip_prefix("@@ on "))
      .ok_or(Error::Cut)?;
    let system = match system {
      "Darwin" => System::Darwin,
      "Linux" => System::Linux,
      "Windows" => System::Windows,
      other => return Err(Error::Unsupported(other.to_owned())),
    };
    let (mut current, mut has_ended) = ("", false);
    let mut sections: HashMap<&str, Section> = HashMap::new();
    for line in lines {
      if let Some(name) = line.strip_prefix("@@ ") {
        has_ended = name == "end";
        current = name;
        sections.entry(name).or_default();
      } else if let Some(section) = sections.get_mut(current) {
        match line.strip_prefix('!') {
          Some(complaint) if section.complaint.is_empty() => section.complaint = complaint.trim(),
          Some(_) => {}
          None => section.lines.push(line.strip_prefix(' ').unwrap_or(line)),
        }
      }
    }
    if !has_ended {
      return Err(Error::Cut);
    }
    for section in sections.values_mut() {
      section.code = section.lines.pop().and_then(|code| code.trim().parse().ok());
      section.lines.retain(|line| !line.trim().is_empty());
    }
    Ok(Self {
      sections,
      system,
    })
  }

  /// The lines of a part that only helps to read another one, or none when it failed.
  fn lines(&self, name: &str) -> &[&'a str] {
    self
      .sections
      .get(name)
      .filter(|section| section.failure().is_none())
      .map(|section| section.lines.as_slice())
      .unwrap_or_default()
  }

  /// Reads one part. It is missing when the host has no command for it or when the command found nothing.
  fn part<T>(&self, name: &str, read: impl FnOnce(&[&'a str]) -> Option<T>) -> Part<T> {
    let Some(section) = self.sections.get(name) else {
      return Part::Missing;
    };
    match section.failure() {
      Some(reason) => Part::Failed(reason),
      None => read(&section.lines).map_or(Part::Missing, Part::Read),
    }
  }
}

#[derive(Default)]
struct Section<'a> {
  /// What the command ended with, or nothing when the script itself was cut off there.
  code: Option<i32>,
  complaint: &'a str,
  lines: Vec<&'a str>,
}

impl Section<'_> {
  fn failure(&self) -> Option<String> {
    match self.code {
      Some(0) => None,
      // The script ends a command that hangs, which gives one of these.
      Some(137 | 143) => Some("it did not answer in time".into()),
      _ if !self.complaint.is_empty() => Some(self.complaint.to_owned()),
      Some(code) => Some(format!("the command ended with {code}")),
      None => Some("the command did not end".into()),
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum System {
  Darwin,
  Linux,
  Windows,
}

/// Reads what `SCRIPT` printed.
pub fn parse(text: &str) -> Result<Inventory, Error> {
  let frame = Frame::parse(text)?;
  Ok(
    Inventory::default()
      .with_containers(containers::parse(&frame))
      .with_facts(facts::parse(&frame))
      .with_ports(ports::parse(&frame))
      .with_software(software::parse(&frame)),
  )
}

/// Looks at the computer this runs on. It takes some seconds, so call it from a thread of its own.
pub fn read() -> Result<Inventory, Error> {
  parse(&output(command(), PATIENCE)?)
}

fn command() -> (Command, &'static str) {
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new("powershell");
    command.args([
      "-NoProfile",
      "-NonInteractive",
      "-ExecutionPolicy",
      "Bypass",
      "-Command",
    ]);
    // Windows takes no command line as long as the script.
    command
      .arg("[Console]::InputEncoding = [Text.Encoding]::UTF8; & ([scriptblock]::Create([Console]::In.ReadToEnd()))");
    command.creation_flags(0x0800_0000);
    (command, include_str!("inventory.ps1"))
  }
  #[cfg(not(windows))]
  {
    use std::os::unix::process::CommandExt;
    let mut command = Command::new("sh");
    command.arg("-s").process_group(0);
    (command, SCRIPT)
  }
}

/// Ends a look with all that it started.
fn end(child: &mut Child) {
  #[cfg(unix)]
  let _ = Command::new("sh")
    .args(["-c", "kill -KILL -\"$1\"", "sh", &child.id().to_string()])
    .stderr(Stdio::null())
    .status();
  let _ = child.kill();
  let _ = child.wait();
}

/// Runs a script and returns what it printed.
fn output((mut command, script): (Command, &str), patience: Duration) -> Result<String, Error> {
  let mut child = command
    .stderr(Stdio::null())
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .spawn()?;
  let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
  let (script, (sender, receiver)) = (script.to_owned(), mpsc::channel());
  std::thread::spawn(move || {
    // A shell that ends early closes this, and then the output is cut off too.
    let _ = stdin.map(|mut stdin| stdin.write_all(script.as_bytes()));
  });
  std::thread::spawn(move || {
    let mut bytes = Vec::new();
    let result = stdout.map_or(Ok(0), |stdout| stdout.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes));
    let _ = sender.send(result.map(|_| bytes));
  });
  let result = receiver.recv_timeout(patience);
  end(&mut child);
  let bytes = result.map_err(|_| Error::Slow)??;
  if bytes.len() as u64 > OUTPUT_LIMIT {
    return Err(Error::TooLong);
  }
  Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
  use super::*;

  mod output {
    use pretty_assertions::assert_eq;

    use super::*;

    /// Looks at this computer as if it had this `docker`.
    #[cfg(unix)]
    fn look_with_docker(program: &str) -> Inventory {
      use std::os::unix::fs::PermissionsExt;
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("docker");
      std::fs::write(&path, format!("#!/bin/sh\n{program}")).unwrap();
      std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
      let (mut command, script) = command();
      let paths = std::env::var("PATH").unwrap();
      command.env("PATH", format!("{}:{paths}", folder.path().display()));
      let text = super::super::output((command, &script.replace("limit 10 ", "limit 1 ")), PATIENCE).unwrap();
      super::super::parse(&text).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn it_asks_docker_for_nothing_that_holds_secrets() {
      // It fills in the fields that it is asked for, and puts a secret in each that Mako has no use for.
      let inventory = look_with_docker(
        r#"case "$1 $2" in
          "ps -aq") echo 0a1b ;;
          "container inspect") printf '%s\n' "$4" | sed \
            -e 's|{{.Name}}|/web|' -e 's|{{.Config.Image}}|nginx:1.27|' -e 's|{{.Image}}|sha256:aa|' \
            -e 's|{{.State.Running}}|true|' -e 's|{{json .NetworkSettings.Ports}}|{}|' -e 's|{{[^}]*}}|hunter2|g' ;;
          *) echo hunter2 ;;
        esac"#,
      );
      let containers = inventory.containers()[0].items().read().unwrap();
      assert_eq!(containers[0].name(), "web");
      assert!(!format!("{inventory:?}").contains("hunter2"));
    }

    #[cfg(unix)]
    #[test]
    fn it_ends_a_docker_that_hangs_and_reads_the_rest() {
      let inventory = look_with_docker("exec sleep 600");
      let docker = inventory.containers()[0].items();
      assert_eq!(docker, &Part::Failed("it did not answer in time".into()));
      assert!(inventory.facts().kernel().read().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn it_ends_a_look_that_hangs_with_all_that_it_started() {
      let mut command = Command::new("sh");
      std::os::unix::process::CommandExt::process_group(&mut command, 0);
      command.arg("-s");
      let started = std::time::Instant::now();
      let error = super::super::output((command, "sleep 600 & sleep 600"), Duration::from_millis(200)).unwrap_err();
      assert!(matches!(error, Error::Slow), "{error}");
      assert!(started.elapsed() < Duration::from_secs(60));
    }
  }

  mod parse {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_refuses_a_look_that_was_cut_off() {
      for text in ["", "@@ on Linux\n", "@@ on Linux\n@@ kernel\n 6.12.6\n \n 0\n"] {
        assert!(matches!(super::super::parse(text), Err(Error::Cut)), "{text}");
      }
    }

    #[test]
    fn it_refuses_a_system_it_does_not_know() {
      let error = super::super::parse("@@ on FreeBSD\n@@ end\n").unwrap_err();
      assert_eq!(error.to_string(), "Mako cannot look at FreeBSD hosts");
    }

    #[test]
    fn it_tells_a_part_that_failed_from_one_that_is_not_there() {
      let inventory = super::super::parse(
        "@@ on Linux\n@@ kernel\n \n 1\n!uname: no\n@@ cpu\n half\n \n 143\n!\n@@ memory\n \n 2\n!\n@@ gpus\n \n 0\n!\n@@ end\n",
      )
      .unwrap();
      let facts = inventory.facts();
      assert_eq!(facts.kernel(), &Part::Failed("uname: no".into()));
      assert_eq!(facts.cpu(), &Part::Failed("it did not answer in time".into()));
      assert_eq!(facts.memory(), &Part::Failed("the command ended with 2".into()));
      assert_eq!(facts.gpus(), &Part::Missing);
      assert_eq!(facts.disks(), &Part::Missing);
    }
  }

  mod read {
    use pretty_assertions::assert_eq;

    #[test]
    fn it_reads_this_computer_twice_with_one_result() {
      let first = super::super::read().unwrap();
      let facts = first.facts();
      for part in [facts.kernel(), facts.system(), facts.cpu()] {
        assert!(part.read().is_some_and(|text| !text.is_empty()), "{facts:?}");
      }
      assert!(facts.memory().read().is_some_and(|bytes| *bytes > 0), "{facts:?}");
      assert_eq!(super::super::read().unwrap().facts(), facts);
    }
  }
}
