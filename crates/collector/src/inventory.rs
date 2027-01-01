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

/// Goes before a script on this computer. The system closes the input once Mako or its agent ends, however that comes, and
/// then this ends the script with all that it started.
#[cfg(unix)]
const WATCH: &str = "exec 4<&0 </dev/null
{ read -r _; kill -KILL -$$; } <&4 >/dev/null 2>&1 &
exec 4<&-
";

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
    self.try_part(name, |lines| Ok(read(lines)))
  }

  /// Reads one part as `part` does. It fails when `read` gives a reason.
  fn try_part<T>(&self, name: &str, read: impl FnOnce(&[&'a str]) -> Result<Option<T>, String>) -> Part<T> {
    let Some(section) = self.sections.get(name) else {
      return Part::Missing;
    };
    match section.failure().map_or_else(|| read(&section.lines), Err) {
      Err(reason) => Part::Failed(reason),
      Ok(value) => value.map_or(Part::Missing, Part::Read),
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

/// Ends a program with all that it started.
pub(crate) fn end(child: &mut Child) {
  #[cfg(unix)]
  let _ = Command::new("sh")
    .args(["-c", "kill -KILL -\"$1\"", "sh", &child.id().to_string()])
    .stderr(Stdio::null())
    .status();
  let _ = child.kill();
  let _ = child.wait();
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

/// Starts a program, or a shell with this script. Its whole output comes once it ends. On Unix, a script ends early when
/// the input of the child is closed, so keep that.
pub(crate) fn start(
  mut command: Command,
  script: &str,
) -> std::io::Result<(Child, mpsc::Receiver<std::io::Result<Vec<u8>>>)> {
  #[cfg(unix)]
  if !script.is_empty() {
    command.arg("-c").arg(format!("{WATCH}{script}"));
  }
  let mut child = command
    .stderr(Stdio::null())
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .spawn()?;
  let stdout = child.stdout.take();
  if cfg!(windows) || script.is_empty() {
    let (stdin, script) = (child.stdin.take(), script.to_owned());
    std::thread::spawn(move || {
      // A shell that ends early closes this, and then the output is cut off too.
      let _ = stdin.map(|mut stdin| stdin.write_all(script.as_bytes()));
    });
  }
  let (sender, receiver) = mpsc::channel();
  std::thread::spawn(move || {
    let mut bytes = Vec::new();
    let result = stdout.map_or(Ok(0), |stdout| stdout.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes));
    let _ = sender.send(result.map(|_| bytes));
  });
  Ok((child, receiver))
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
    command.process_group(0);
    (command, SCRIPT)
  }
}

/// Runs a script and returns what it printed.
fn output((command, script): (Command, &str), patience: Duration) -> Result<String, Error> {
  let (mut child, receiver) = start(command, script)?;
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

  #[cfg(unix)]
  mod end {
    use super::*;
    use crate::pipe::{LONG, Pipe};

    /// A look that ends with its test, also when that fails.
    struct Look(Option<Child>);

    impl Drop for Look {
      fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
          super::super::end(&mut child);
        }
      }
    }

    #[test]
    fn it_ends_a_program_with_all_that_it_started() {
      let (begun, hold) = (Pipe::new(), Pipe::new());
      // The system can miss a program that starts just as it ends the others, so both run before the sign.
      let script = format!("cat {0} & cat {0} & echo >{1}; wait", hold.path(), begun.path());
      let (child, output) = start(command().0, &script).unwrap();
      let look = Look(Some(child));
      begun.wait();
      drop(look);
      // The output ends with the last program that has it.
      assert_eq!(output.recv_timeout(LONG).unwrap().unwrap(), b"");
    }
  }

  #[cfg(unix)]
  mod start {
    use super::*;
    use crate::pipe::{LONG, Pipe};

    #[test]
    fn it_ends_a_look_when_mako_ends() {
      let (begun, hold) = (Pipe::new(), Pipe::new());
      // The system can miss a program that starts just as it ends the others, so both run before the sign.
      let script = format!("cat {0} & cat {0} & echo >{1}; wait", hold.path(), begun.path());
      let (mut child, output) = super::super::start(command().0, &script).unwrap();
      begun.wait();
      // The system closes this too, however Mako ends.
      drop(child.stdin.take());
      let result = output.recv_timeout(LONG);
      super::super::end(&mut child);
      // The output ends with the last program that has it.
      assert_eq!(result.unwrap().unwrap(), b"");
    }
  }

  #[cfg(unix)]
  mod output {
    use std::{os::unix::fs::PermissionsExt, path::Path};

    use mako_model::{Baseline, Container, Look};
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::pipe::Pipe;

    /// Asks both engines for their containers with these programs in their place. It also gives each call they got.
    fn ask_engines(docker: &str, podman: &str, variables: &[(&str, &str)]) -> (Vec<Part<Vec<Container>>>, String) {
      let folder = tempfile::tempdir().unwrap();
      std::fs::create_dir_all(folder.path().join(".local/share/containers")).unwrap();
      let calls = folder.path().join("calls");
      for (name, program) in [("docker", docker), ("podman", podman)] {
        let program = format!("echo {name} \"$@\" >> '{}'\n{program}", calls.display());
        write_program(folder.path(), name, &program);
      }
      let mut command = with_programs(folder.path());
      command.env("HOME", folder.path());
      for name in ["CONTAINER_CONNECTION", "CONTAINER_HOST"] {
        command.env_remove(name);
      }
      command.envs(variables.iter().copied());
      let inventory = look_on_linux(command, SCRIPT, "engines");
      let parts = inventory.containers().iter().map(|source| source.items().clone());
      (parts.collect(), std::fs::read_to_string(calls).unwrap())
    }

    /// An engine that lists one container and answers a question about itself as this case says.
    fn engine(answers: &str) -> String {
      format!(
        r#"case "$1 $2" in
          {answers}
          "ps -aq") echo 0a1b ;;
          "container inspect") echo '/web|nginx:1.27|sha256:aa|true|{{}}' ;;
        esac"#
      )
    }

    /// Runs only these parts of the script, as on a Linux host.
    fn look_on_linux(command: Command, script: &str, parts: &str) -> Inventory {
      let functions = script.split("\nsystem=").next().unwrap();
      let script = format!("{functions}\necho '@@ on Linux'\n{parts}\necho '@@ end'\n");
      super::super::parse(&super::super::output((command, &script), PATIENCE).unwrap()).unwrap()
    }

    /// Looks at a host that has this `docker` and a kernel.
    fn look_with_docker(script: &str, program: &str) -> Inventory {
      let folder = tempfile::tempdir().unwrap();
      write_program(folder.path(), "docker", program);
      look_on_linux(with_programs(folder.path()), script, "engines\nrun kernel uname -r")
    }

    /// The command that runs a script which finds the programs of this folder first.
    fn with_programs(folder: &Path) -> Command {
      let (mut command, _) = command();
      command.env(
        "PATH",
        format!("{}:{}", folder.display(), std::env::var("PATH").unwrap()),
      );
      command
    }

    fn write_program(folder: &Path, name: &str, program: &str) {
      let path = folder.join(name);
      std::fs::write(&path, format!("#!/bin/sh\n{program}")).unwrap();
      std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    }

    #[test]
    fn it_asks_docker_for_nothing_that_holds_secrets() {
      // It answers only when it is asked for these fields and no other.
      let inventory = look_with_docker(
        SCRIPT,
        r#"case "$1 $2" in
          "context inspect") echo unix:///var/run/docker.sock ;;
          "ps -aq") echo 0a1b ;;
          "container inspect") case "$4" in
            '{{.Name}}|{{.Config.Image}}|{{.Image}}|{{.State.Running}}|{{json .NetworkSettings.Ports}}')
              echo '/web|nginx:1.27|sha256:aa|true|{}' ;;
            *) echo hunter2 ;;
          esac ;;
          *) echo hunter2 ;;
        esac"#,
      );
      let containers = inventory.containers()[0].items().read().unwrap();
      assert_eq!(containers[0].name(), "web");
      assert!(!format!("{inventory:?}").contains("hunter2"));
    }

    #[test]
    fn it_ends_a_docker_that_hangs_and_reads_the_rest() {
      let script = SCRIPT.replace("limit 10 ", "limit 1 ");
      let hold = Pipe::new();
      let inventory = look_with_docker(&script, &format!("exec cat {}", hold.path()));
      let docker = inventory.containers()[0].items();
      assert_eq!(docker, &Part::Failed("it did not answer in time".into()));
      assert!(inventory.facts().kernel().read().is_some());
    }

    #[test]
    fn it_ends_a_look_that_hangs() {
      let (begun, hold) = (Pipe::new(), Pipe::new());
      let script = format!("exec 9>{}; cat {}", begun.path(), hold.path());
      // A slow computer can end it before it begins.
      let error = super::super::output((command().0, &script), Duration::from_millis(300)).unwrap_err();
      assert!(matches!(error, Error::Slow), "{error}");
      begun.wait_for_end();
    }

    #[test]
    fn it_ends_each_program_that_hangs_and_says_so() {
      let (folder, hold) = (tempfile::tempdir().unwrap(), Pipe::new());
      for name in ["diskutil", "flatpak", "netstat", "nvidia-smi", "system_profiler"] {
        write_program(folder.path(), name, &format!("exec cat {}", hold.path()));
      }
      let script = ["limit 50 ", "limit 25 ", "limit 15 "]
        .iter()
        .fold(SCRIPT.to_owned(), |script, limit| script.replace(limit, "limit 1 "));
      let look = |parts: &str| look_on_linux(with_programs(folder.path()), &script, parts);
      let late = || "it did not answer in time".to_owned();
      // A program that is left would hold the output, and the look would not end.
      let inventory = look(
        "run computer darwin_computer; run disks darwin_disks; run gpus darwin_gpus; run ports darwin_ports; \
         run flatpak linux_flatpak",
      );
      let facts = inventory.facts();
      assert_eq!(facts.computer(), &Part::Failed(late()));
      assert_eq!(facts.disks(), &Part::Failed(late()));
      assert_eq!(facts.gpus(), &Part::Failed(late()));
      assert_eq!(inventory.ports(), &Part::Failed(late()));
      let flatpak = inventory.software().iter().find(|source| source.name() == "Flatpak");
      assert_eq!(flatpak.unwrap().items(), &Part::Failed(late()));
      let inventory = look("has() { [ \"$1\" = nvidia-smi ]; }; run gpus linux_gpus");
      assert_eq!(inventory.facts().gpus(), &Part::Failed(late()));
      // Without `lsof`, no port has the name of its program.
      write_program(folder.path(), "netstat", "");
      write_program(folder.path(), "lsof", &format!("exec cat {}", hold.path()));
      assert_eq!(look("run ports darwin_ports").ports(), &Part::Failed(late()));
    }

    #[test]
    fn it_fails_the_software_of_a_source_when_one_of_its_queries_fails() {
      let folder = tempfile::tempdir().unwrap();
      let look = |failing: &str| {
        let fail = format!("case \"$*\" in {failing}) echo broken >&2; exit 1 ;; esac");
        let flatpak = r#"printf 'Tool of %s\t1.0\tstable\n' "$2""#;
        let pacman = r#"case "$1" in -Q) echo 'zlib 1.3'; echo 'linux 6.12' ;; -Qqe) echo linux ;; esac"#;
        write_program(folder.path(), "flatpak", &format!("{fail}\n{flatpak}"));
        write_program(folder.path(), "pacman", &format!("{fail}\n{pacman}"));
        let parts = "run flatpak linux_flatpak; run pacman linux_pacman";
        look_on_linux(with_programs(folder.path()), SCRIPT, parts)
      };
      let part = |inventory: &Inventory, name: &str| {
        let source = inventory.software().iter().find(|source| source.name() == name);
        source.unwrap().items().clone()
      };
      let whole = look("nothing");
      for name in ["Flatpak", "pacman"] {
        let packages = part(&whole, name);
        let chosen = packages.read().unwrap().iter().map(|package| package.is_chosen());
        assert_eq!(chosen.collect::<Vec<_>>(), [Some(false), Some(true)], "{packages:?}");
      }
      let (baseline, _) = Baseline::default().compare(&Look::new(1, whole));
      for (failing, name) in [
        ("'list '*", "Flatpak"),
        ("*--app*", "Flatpak"),
        ("*--runtime*", "Flatpak"),
        ("-Q", "pacman"),
        ("-Qqe", "pacman"),
      ] {
        let inventory = look(failing);
        assert_eq!(part(&inventory, name), Part::Failed("broken".into()), "{failing}");
        let (_, entries) = baseline.compare(&Look::new(2, inventory));
        assert!(entries.iter().all(|entry| entry.lines().is_empty()), "{entries:?}");
      }
    }

    #[test]
    fn it_keeps_the_list_of_dnf_while_dnf_is_locked() {
      let folder = tempfile::tempdir().unwrap();
      let known = folder.path().join("packages.toml");
      std::fs::write(&known, "\"htop.x86_64\" = {reason = \"User\"}\n").unwrap();
      let script = SCRIPT.replace("/usr/lib/sysimage/libdnf5/packages.toml", known.to_str().unwrap());
      write_program(folder.path(), "rpm", "echo 'htop|x86_64|3.4.1'");
      let look = || {
        let parts = "run dnf linux_dnf; run rpm linux_rpm";
        look_on_linux(with_programs(folder.path()), &script, parts)
      };
      let named = |inventory: &Inventory| {
        let source = inventory
          .software()
          .iter()
          .find(|source| source.items() != &Part::Missing);
        source
          .map(|source| (source.name().clone(), source.items().clone()))
          .unwrap()
      };
      let whole = look();
      let (name, packages) = named(&whole);
      assert_eq!((name.as_str(), packages.read().map(Vec::len)), ("dnf", Some(1)));
      // The kernel lists a lock on each file that the script asks about.
      write_program(folder.path(), "stat", "echo 7");
      write_program(folder.path(), "grep", "exit 0");
      let locked = look();
      let failed = Part::Failed("a package manager is at work".into());
      assert_eq!(named(&locked), ("dnf".to_owned(), failed));
      assert_eq!(locked.shown_after(&[], Some(&whole)).software(), whole.software());
    }

    #[test]
    fn it_lists_the_containers_of_an_engine_on_this_computer() {
      let docker = engine(r#""context inspect") echo unix:///run/user/1000/docker.sock ;;"#);
      let machine = r#""info --format") echo true ;;
        "system connection") echo 'lab|false|ssh://dev@192.0.2.1:22/run/podman.sock|false'
          echo 'podman-machine-default|true|ssh://core@127.0.0.1:55012/run/podman.sock|true' ;;"#;
      let by_name = [("CONTAINER_CONNECTION", "podman-machine-default")];
      let by_socket = [("CONTAINER_HOST", "unix:///run/podman/podman.sock")];
      for (answers, variables) in [
        (r#""info --format") echo false ;;"#, &[][..]),
        (r#""info --format") echo true ;;"#, &by_socket),
        (machine, &[]),
        (machine, &by_name),
      ] {
        let (engines, calls) = ask_engines(&docker, &engine(answers), variables);
        for engine in engines {
          assert_eq!(engine.read().map(Vec::len), Some(1), "{engine:?} after {calls}");
        }
      }
    }

    #[test]
    fn it_never_asks_an_engine_on_another_computer_for_its_containers() {
      let podman = |connections: &str| {
        engine(&format!(
          r#""info --format") echo true ;;
          "system connection") echo '{connections}' ;;"#
        ))
      };
      let lab = podman("lab|false|ssh://dev@192.0.2.1:22/run/podman.sock|true");
      let named =
        podman("lab|false|ssh://dev@192.0.2.1:22/run/podman.sock|false\nhere|true|ssh://core@127.0.0.1:1/|true");
      let by_name = [("CONTAINER_CONNECTION", "lab")];
      let by_address = [("CONTAINER_HOST", "tcp://192.0.2.1:8080")];
      for (host, podman, variables) in [
        ("ssh://dev@192.0.2.1", &lab, &[][..]),
        ("tcp://192.0.2.1:2375", &named, &by_name),
        ("https://192.0.2.1", &lab, &by_address),
      ] {
        let docker = engine(&format!(r#""context inspect") echo {host} ;;"#));
        let (engines, calls) = ask_engines(&docker, podman, variables);
        assert_eq!(engines, [Part::Missing, Part::Missing], "{calls}");
        assert!(!calls.contains(" ps "), "{calls}");
      }
    }

    #[test]
    fn it_never_asks_an_engine_that_does_not_say_where_it_runs_for_its_containers() {
      let silent = |name: &str| Part::Failed(format!("{name} does not say where it runs"));
      let broken = || Part::Failed("no such context".into());
      let fails = "echo 'no such context' >&2; exit 1 ;;";
      for (docker, podman, expected) in [
        (
          format!(r#""context inspect") {fails}"#),
          format!(r#""info --format") {fails}"#),
          [broken(), broken()],
        ),
        (
          String::new(),
          format!(r#""info --format") echo true ;; "system connection") {fails}"#),
          [silent("docker"), broken()],
        ),
        (
          String::new(),
          r#""info --format") echo true ;;"#.to_owned(),
          [silent("docker"), silent("podman")],
        ),
      ] {
        let (engines, calls) = ask_engines(&engine(&docker), &engine(&podman), &[]);
        assert_eq!(engines, expected);
        assert!(!calls.contains(" ps "), "{calls}");
      }
    }

    #[test]
    fn it_refuses_more_than_the_limit() {
      let send = |bytes: u64| super::super::output((command().0, &format!("head -c {bytes} /dev/zero")), PATIENCE);
      assert_eq!(send(OUTPUT_LIMIT).unwrap().len() as u64, OUTPUT_LIMIT);
      let error = send(OUTPUT_LIMIT + 1).unwrap_err();
      assert!(matches!(error, Error::TooLong), "{error}");
    }
  }

  #[cfg(windows)]
  mod output {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_each_program_on_a_line_of_its_own() {
      let (command, script) = command();
      let functions = script.split("\n'@@ on Windows'").next().unwrap();
      let script = format!(
        "{functions}\n'@@ on Windows'\nRun 'programs' {{ \"Tool`r`n@@ kernel`n!no`t1`n2\"; \"Other`t3\" }}\n\
         Run 'kernel' {{ throw \"no`nkernel\" }}\n'@@ end'\n"
      );
      let inventory = super::super::parse(&super::super::output((command, &script), PATIENCE).unwrap()).unwrap();
      let programs = inventory.software()[0].items().read().unwrap();
      let named = programs
        .iter()
        .map(|program| (program.name().as_str(), program.version().as_deref()));
      assert_eq!(
        named.collect::<Vec<_>>(),
        [("Other", Some("3")), ("Tool  @@ kernel !no", Some("1 2"))]
      );
      assert_eq!(inventory.facts().kernel(), &Part::Failed("no kernel".into()));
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
    use super::*;

    #[test]
    fn it_reads_this_computer() {
      let inventory = read().unwrap();
      let facts = inventory.facts();
      for part in [facts.kernel(), facts.system(), facts.cpu()] {
        assert!(part.read().is_some_and(|text| !text.is_empty()), "{facts:?}");
      }
      assert!(facts.memory().read().is_some_and(|bytes| *bytes > 0), "{facts:?}");
    }
  }
}
