mod linux;
mod macos;

use std::collections::{BTreeMap, HashMap};

use mako_model::{Interface, Snapshot, Volume};

use crate::{filter, gpu};

/// Asks a host that is ready for one whole reading.
pub const READ_ALL: &str = "read all\n";

#[derive(Default)]
struct Counters {
  busy: Vec<(u64, u64)>,
  /// The bytes that each disk read and wrote.
  disks: BTreeMap<String, (u64, u64)>,
  network: BTreeMap<String, (u64, u64)>,
  processes: HashMap<u32, u64>,
  seconds: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("the host sent no {0} readings")]
  Missing(&'static str),
  #[error("Mako cannot read {0} hosts over SSH; install the agent there")]
  Unsupported(String),
}

struct Frame<'a>(HashMap<&'a str, Vec<&'a str>>);

impl<'a> Frame<'a> {
  fn parse(text: &'a str) -> Self {
    let mut sections: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut current = "";
    for line in text.lines() {
      match line.strip_prefix("@@ ") {
        Some(name) => {
          current = name;
          sections.entry(name).or_default();
        }
        None => sections.entry(current).or_default().push(line),
      }
    }
    Self(sections)
  }

  fn first(&self, name: &'static str) -> Result<&'a str, Error> {
    self.lines(name).first().copied().ok_or(Error::Missing(name))
  }

  fn lines(&self, name: &str) -> &[&'a str] {
    self.0.get(name).map(Vec::as_slice).unwrap_or_default()
  }
}

/// What a line from a host is.
#[derive(Debug, PartialEq)]
pub enum Heard {
  /// The end of a reading. The first one gives no snapshot, since a rate needs two.
  End(Option<Box<Snapshot>>),
  /// No line of a reading, such as a text from the login files of the host.
  Other,
  /// A line of a reading that goes on.
  Part,
  /// The host waits for requests from here on.
  Ready,
}

#[derive(Default)]
pub struct Parser {
  is_ready: bool,
  previous: Option<Counters>,
  /// The sample so far. One text, since a string for each short line would take many times the room.
  text: String,
}

impl Parser {
  pub fn push(&mut self, line: &str) -> Result<Heard, Error> {
    if !self.is_ready {
      return match line.strip_prefix("@@ ready ") {
        None => Ok(Heard::Other),
        Some("Darwin" | "Linux") => {
          self.is_ready = true;
          Ok(Heard::Ready)
        }
        Some(system) => Err(Error::Unsupported(system.to_owned())),
      };
    }
    let Some(line) = line.strip_prefix("all ") else {
      return Ok(Heard::Other);
    };
    if let Some(text) = line.strip_prefix('|') {
      self.text.push_str(text);
      self.text.push('\n');
      return Ok(Heard::Part);
    }
    if let Some(text) = line.strip_prefix('+') {
      // It goes on with the line before it.
      self.text.pop();
      self.text.push_str(text);
      self.text.push('\n');
      return Ok(Heard::Part);
    }
    if line != ">" {
      self.text.clear();
      return Ok(Heard::Part);
    }
    let text = std::mem::take(&mut self.text);
    let frame = Frame::parse(&text);
    let previous = self.previous.as_ref();
    let (snapshot, counters) = if frame.0.contains_key("stat") {
      linux::parse(&frame, previous)?
    } else {
      macos::parse(&frame, previous)?
    };
    let first = self.previous.replace(counters).is_none();
    Ok(Heard::End((!first).then(|| {
      Box::new(
        snapshot
          .with_at(mako_model::now())
          .with_gpus(gpu::parse(frame.lines("gpu"))),
      )
    })))
  }
}

/// The script that a host runs to answer requests. It says when it is ready for the first one. Its process list costs
/// the most, so a caller that reads none can leave it out.
pub fn script(has_processes: bool) -> String {
  let processes = if has_processes { "yes" } else { "no" };
  let script = include_str!("remote.sh").replace("#GPU", gpu::SCRIPT);
  format!("processes={processes}\n{script}")
}

fn disk_rates(now: &Counters, previous: Option<&Counters>) -> (f64, f64) {
  let elapsed = elapsed(now, previous);
  let (read, written) = now
    .disks
    .iter()
    .map(|(name, bytes)| growth(*bytes, previous.and_then(|previous| previous.disks.get(name))))
    .fold((0, 0), |(read, written), grown| (read + grown.0, written + grown.1));
  (read as f64 / elapsed, written as f64 / elapsed)
}

fn elapsed(now: &Counters, previous: Option<&Counters>) -> f64 {
  previous
    .map(|previous| now.seconds - previous.seconds)
    .filter(|elapsed| *elapsed > 0.0)
    .unwrap_or(1.0)
}

/// How far two counters of a device went up. One that is new or started again counts as nothing.
fn growth(now: (u64, u64), before: Option<&(u64, u64)>) -> (u64, u64) {
  let before = before.copied().unwrap_or(now);
  (now.0.saturating_sub(before.0), now.1.saturating_sub(before.1))
}

fn interfaces(now: &Counters, previous: Option<&Counters>) -> Vec<Interface> {
  let elapsed = elapsed(now, previous);
  filter::interfaces(
    now
      .network
      .iter()
      .filter(|(_, (received, sent))| received + sent > 0)
      .map(|(name, bytes)| {
        let (received, sent) = growth(*bytes, previous.and_then(|previous| previous.network.get(name)));
        Interface::new(name, received as f64 / elapsed, sent as f64 / elapsed)
      })
      .collect(),
  )
}

/// Reads the table of `df` from the column that tells what a volume is: its type on Linux, where the caller takes the
/// device off, and its device on macOS.
fn volumes<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<Volume> {
  filter::volumes(
    lines
      .skip(1)
      .filter_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let size = |index: usize| fields.get(index)?.parse::<u64>().ok();
        let (total, available) = (size(1)?, size(3)?);
        let mount = fields.get(5..)?.join(" ");
        filter::is_storage(fields[0], &mount)
          .then(|| Volume::new(mount, total.saturating_sub(available) * 1024, total * 1024))
      })
      .collect(),
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  mod parser {
    use super::*;

    mod push {
      use pretty_assertions::assert_eq;

      use super::*;

      fn feed(parser: &mut Parser, frame: &str) -> Option<Snapshot> {
        parser.is_ready = true;
        for line in frame.lines() {
          assert_eq!(parser.push(&format!("all |{line}")).unwrap(), Heard::Part);
        }
        match parser.push("all >").unwrap() {
          Heard::End(snapshot) => snapshot.map(|snapshot| *snapshot),
          other => panic!("{other:?}"),
        }
      }

      #[test]
      fn it_joins_the_pieces_of_a_long_line() {
        let mut parser = Parser::default();
        for line in [
          "@@ ready Linux",
          "all <",
          "all |@@ upt",
          "all +ime",
          "all +",
          "all |",
          "all |+5",
        ] {
          parser.push(line).unwrap();
        }
        assert_eq!(parser.text, "@@ uptime\n\n+5\n");
      }

      #[test]
      fn it_measures_a_disk_while_another_goes_away() {
        let linux = |seconds: u64, disks: &str| {
          format!("@@ uptime\n{seconds}.00 1.00\n@@ stat\ncpu 1 0 0 1\n@@ load\n0 0 0\n@@ diskio\n{disks}")
        };
        let macos = |seconds: u64, disks: &str| {
          format!(
            "@@ uptime\n{seconds}\n@@ cpu\nCPU usage: 20.0% user, 80.0% idle\n@@ load\n{{ 1 1 1 }}\n@@ diskio\n{disks}"
          )
        };
        let driver = |id: &str, read: u64, written: u64| {
          format!(
            "+-o IOBlockStorageDriver  <class IOBlockStorageDriver, id {id}, registered>\n\
             \"Statistics\" = {{\"Bytes (Read)\"={read},\"Bytes (Write)\"={written}}}\n"
          )
        };
        for (first, second) in [
          (
            linux(10, "8 0 sda 1 0 900000 0 1 0 900000 0\n8 16 sdb 1 0 10 0 1 0 10 0"),
            linux(12, "8 16 sdb 1 0 14 0 1 0 18 0\n8 32 sdc 1 0 70 0 1 0 70 0"),
          ),
          (
            macos(
              10,
              &format!("{}{}", driver("0x1", 900_000, 900_000), driver("0x2", 5120, 5120)),
            ),
            macos(12, &format!("{}{}", driver("0x2", 7168, 9216), driver("0x3", 70, 70))),
          ),
        ] {
          let mut parser = Parser::default();
          assert!(feed(&mut parser, &first).is_none());
          let snapshot = feed(&mut parser, &second).unwrap();
          assert_eq!(
            (snapshot.disk_read(), snapshot.disk_write()),
            (Some(1024.0), Some(2048.0))
          );
        }
      }

      #[test]
      fn it_measures_rates_between_two_linux_frames() {
        let frame = |seconds: u64, busy: u64, idle: u64, bytes: u64, ticks: u64| {
          format!(
            "@@ uptime\n{seconds}.00 1.00\n@@ stat\ncpu  {busy} 0 0 {idle} 0 0 0 0\ncpu0 {busy} 0 0 {idle} 0 0 0 0\n\
             @@ memory\nMemTotal: 1000 kB\nMemFree: 200 kB\nMemAvailable: 600 kB\nSwapTotal: 100 kB\nSwapFree: 75 kB\n\
             @@ load\n0.50 0.40 0.30 1/2 3\n@@ network\n  eth0: {bytes} 0 0 0 0 0 0 0 {bytes} 0\n    lo: 9 0 0 0 0 0 0 0 9 0\n\
             @@ diskio\n 8 0 sda 1 0 {bytes} 0 1 0 0 0\n 8 1 sda1 1 0 {bytes} 0 1 0 0 0\n\
             @@ volumes\nFilesystem Type 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 ext4 100 30 60 34% /\n\
             tmpfs tmpfs 100 1 99 1% /run\n@@ temperature\nk10temp 51000\n@@ pagesize\n4096\n@@ users\n 42 dev\n\
             @@ processes\n42 (a (b) c) S 1 1 1 0 -1 0 0 0 0 0 {ticks} 0 0 0 20 0 1 0 5 0 10 0\n@@ gpu"
          )
        };
        let mut parser = Parser::default();
        assert!(feed(&mut parser, &frame(10, 100, 100, 1000, 50)).is_none());
        let snapshot = feed(&mut parser, &frame(12, 150, 250, 5000, 100)).unwrap();
        assert_eq!(snapshot.cpu(), 25.0);
        assert_eq!(snapshot.cores(), &[25.0]);
        assert_eq!(snapshot.cpu_temperature(), Some(51.0));
        assert_eq!(snapshot.memory().used(), 400 * 1024);
        assert_eq!(snapshot.memory().cached(), 400 * 1024);
        assert_eq!(snapshot.memory().swap_used(), 25 * 1024);
        assert_eq!(snapshot.interfaces(), &[Interface::new("eth0", 2000.0, 2000.0)]);
        assert_eq!(snapshot.disk_read(), Some(2000.0 * 512.0));
        assert_eq!(snapshot.volumes().len(), 1);
        assert_eq!(snapshot.load(), Some([0.5, 0.4, 0.3]));
        let mako_model::Tasks::Processes(processes) = snapshot.tasks() else {
          panic!("a host lists processes");
        };
        assert_eq!(processes[0].name(), "a (b) c");
        assert_eq!(processes[0].user(), "dev");
        assert_eq!(processes[0].cpu(), 25.0);
        assert_eq!(processes[0].memory(), 40960);
        // The card starts its count of received bytes again, and a second one comes.
        let third = frame(14, 150, 250, 5000, 100).replace(
          "  eth0: 5000 0 0 0 0 0 0 0 5000 0",
          "  eth0: 100 0 0 0 0 0 0 0 5600 0\n  eth1: 70 0 0 0 0 0 0 0 80 0",
        );
        assert_eq!(
          feed(&mut parser, &third).unwrap().interfaces(),
          &[Interface::new("eth0", 0.0, 300.0), Interface::new("eth1", 0.0, 0.0)]
        );
      }

      #[test]
      fn it_reads_macos_frames() {
        let frame = |seconds: u64, bytes: u64| {
          format!(
            "@@ uptime\n{seconds}\n{{ sec = 1000, usec = 0 }} Wed Dec 16 13:28:56 2026\n\
             @@ cpu\nCPU usage: 7.59% user, 12.41% sys, 80.0% idle\n\
             @@ memory\nhw.memsize: 16384000\nhw.ncpu: 10\nvm.swapusage: total = 2048.00M  used = 512.00M  free = 1536.00M  (encrypted)\n\
             Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 100.\nAnonymous pages: 300.\nPages inactive: 400.\n\
             Pages speculative: 50.\nPages wired down: 100.\nPages purgeable: 0.\nPages occupied by compressor: 50.\n\
             @@ load\n{{ 2.61 2.65 2.59 }}\n\
             @@ network\nName Mtu Network Address Ipkts Ierrs Ibytes Opkts Oerrs Obytes Coll\n\
             en0 1500 <Link#8> aa:bb 5 0 {bytes} 5 0 {bytes} 0\nen0 1500 10.0 10.0.0.1 5 - {bytes} 5 - {bytes} -\n\
             @@ diskio\n\"Statistics\" = {{\"Bytes (Read)\"={bytes},\"Bytes (Write)\"={bytes}}}\n\
             @@ volumes\nFilesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s1s1 1000 10 400 3% /\n\
             /dev/disk3s5 1000 590 400 51% /System/Volumes/Data\n\
             @@ processes\n  341 root 20.0 8752 Google Chrome He\n@@ gpu"
          )
        };
        let mut parser = Parser::default();
        assert!(feed(&mut parser, &frame(1100, 1000)).is_none());
        let snapshot = feed(&mut parser, &frame(1104, 5000)).unwrap();
        assert_eq!(snapshot.cpu(), 20.0);
        assert_eq!(snapshot.core_count(), 10);
        assert_eq!(snapshot.uptime(), 104);
        assert_eq!(snapshot.memory().used(), 450 * 16384);
        assert_eq!(snapshot.memory().swap_used(), 512 * 1024 * 1024);
        assert_eq!(snapshot.interfaces(), &[Interface::new("en0", 1000.0, 1000.0)]);
        assert_eq!(snapshot.disk_write(), Some(1000.0));
        assert_eq!(snapshot.volumes().len(), 1);
        assert_eq!(snapshot.volumes()[0].percent(), 60.0);
        let mako_model::Tasks::Processes(processes) = snapshot.tasks() else {
          panic!("a host lists processes");
        };
        assert_eq!(processes[0].name(), "Google Chrome He");
        assert_eq!(processes[0].cpu(), 2.0);
        let third = frame(1106, 5000).replace(
          "aa:bb 5 0 5000 5 0 5000 0",
          "aa:bb 5 0 100 5 0 5600 0\nen1 1500 <Link#9> aa:cc 5 0 70 5 0 80 0",
        );
        assert_eq!(
          feed(&mut parser, &third).unwrap().interfaces(),
          &[Interface::new("en0", 0.0, 300.0), Interface::new("en1", 0.0, 0.0)]
        );
      }

      #[test]
      fn it_reads_the_other_processes_when_one_line_is_short() {
        let frame = |ticks: u64, end: &str| {
          format!(
            "@@ uptime\n10.00 1.00\n@@ stat\ncpu {ticks} 0 0 1\n@@ load\n0 0 0\n@@ pagesize\n4096\n@@ processes\n\
             7 (cut) S 1 1 1 0 -1 0 0 0 0 0 {ticks} 0{end}\n8 (gone) S 1 1\n\
             42 (whole) S 1 1 1 0 -1 0 0 0 0 0 5 0 0 0 20 0 1 0 5 0 10 0"
          )
        };
        let mut parser = Parser::default();
        feed(&mut parser, &frame(100, ""));
        let names = |snapshot: Snapshot| match snapshot.tasks() {
          mako_model::Tasks::Processes(processes) => processes
            .iter()
            .map(|process| (process.name().clone(), process.cpu()))
            .collect::<Vec<_>>(),
          mako_model::Tasks::Apps(_) => panic!("a host lists processes"),
        };
        let whole = || ("whole".to_owned(), 0.0);
        assert_eq!(names(feed(&mut parser, &frame(100, "")).unwrap()), [whole()]);
        // The time that a cut line held still counts.
        let snapshot = feed(&mut parser, &frame(200, " 0 0 20 0 1 0 5 0 10 0")).unwrap();
        assert_eq!(names(snapshot), [("cut".to_owned(), 100.0), whole()]);
      }

      #[test]
      fn it_reads_the_same_without_a_process_list() {
        let frame = |seconds: u64, busy: u64, processes: &str| {
          format!(
            "@@ uptime\n{seconds}.00 1.00\n@@ stat\ncpu  {busy} 0 0 100 0 0 0 0\ncpu0 {busy} 0 0 100 0 0 0 0\n\
             @@ memory\nMemTotal: 1000 kB\nMemFree: 200 kB\nMemAvailable: 600 kB\n@@ load\n0.50 0.40 0.30 1/2 3\n\
             @@ network\n  eth0: {busy} 0 0 0 0 0 0 0 {busy} 0\n@@ diskio\n 8 0 sda 1 0 {busy} 0 1 0 0 0\n\
             @@ volumes\nFilesystem Type 1024-blocks Used Available Capacity Mounted on\n\
             /dev/sda1 ext4 100 30 60 34% /\n@@ temperature\nk10temp 51000\n{processes}@@ gpu"
          )
        };
        let read = |processes: &str| {
          let mut parser = Parser::default();
          feed(&mut parser, &frame(10, 100, processes));
          feed(&mut parser, &frame(12, 150, processes)).unwrap().with_at(0)
        };
        let with = read(
          "@@ pagesize\n4096\n@@ users\n 42 dev\n\
           @@ processes\n42 (a) S 1 1 1 0 -1 0 0 0 0 0 5 0 0 0 20 0 1 0 5 0 10 0\n",
        );
        let without = read("");
        let none = || mako_model::Tasks::Processes(Vec::new());
        assert_ne!(with.tasks(), &none());
        assert_eq!(without.tasks(), &none());
        assert_eq!(without, with.with_tasks(none()));
      }

      #[test]
      fn it_refuses_a_system_it_has_no_commands_for() {
        let error = Parser::default().push("@@ ready FreeBSD").unwrap_err();
        assert!(error.to_string().contains("FreeBSD"));
      }

      #[test]
      fn it_tells_the_text_of_the_host_from_the_lines_of_the_script() {
        let mut parser = Parser::default();
        for line in ["", "Welcome to @@ ready Linux", "all >", "all |@@ stat"] {
          assert_eq!(parser.push(line).unwrap(), Heard::Other, "{line}");
        }
        assert_eq!(parser.push("@@ ready Linux").unwrap(), Heard::Ready);
        for line in ["all <", "all |@@ ready FreeBSD", "all |all >", "all |"] {
          assert_eq!(parser.push(line).unwrap(), Heard::Part, "{line}");
        }
        for line in ["@@ ready FreeBSD", "@@ pong 7", "always"] {
          assert_eq!(parser.push(line).unwrap(), Heard::Other, "{line}");
        }
      }
    }
  }

  #[cfg(unix)]
  mod script {
    use std::{
      io::{BufRead, BufReader, Lines, Write},
      path::Path,
      process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    };

    use pretty_assertions::assert_eq;

    use super::*;

    /// A shell on this computer that runs the script, as a host does.
    struct Host {
      child: Child,
      input: Option<ChildStdin>,
      output: Lines<BufReader<ChildStdout>>,
    }

    impl Host {
      /// Waits until the script is ready. The folder takes the place of `PATH`.
      fn start(shell: &[&str], script: &str, path: Option<&Path>) -> Self {
        let mut command = Command::new(find(shell[0]));
        command.args(&shell[1..]).arg("-s");
        if let Some(path) = path {
          command.env("PATH", path);
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut host = Self {
          input: child.stdin.take(),
          output: BufReader::new(child.stdout.take().unwrap()).lines(),
          child,
        };
        host.send(script);
        assert!(host.line().starts_with("@@ ready "));
        host
      }

      fn line(&mut self) -> String {
        self.output.next().unwrap().unwrap()
      }

      /// Asks for this many readings, one after the other.
      fn read(&mut self, count: usize) {
        let mut parser = Parser {
          is_ready: true,
          ..Parser::default()
        };
        for index in 0..count {
          self.send(READ_ALL);
          let snapshot = loop {
            match parser.push(&self.line()).unwrap() {
              Heard::End(snapshot) => break snapshot,
              Heard::Part => {}
              other => panic!("{other:?}"),
            }
          };
          assert_eq!(snapshot.is_some(), index > 0);
          assert!(snapshot.is_none_or(|snapshot| snapshot.memory().total() > 0));
        }
      }

      fn send(&mut self, text: &str) {
        self.input.as_mut().unwrap().write_all(text.as_bytes()).unwrap();
      }
    }

    impl Drop for Host {
      fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
      }
    }

    fn find(program: &str) -> std::path::PathBuf {
      let path = std::env::var_os("PATH").unwrap();
      let mut files = std::env::split_paths(&path).map(|folder| folder.join(program));
      files.find(|file| file.exists()).unwrap_or_else(|| program.into())
    }

    /// The shells that this computer has.
    fn shells() -> Vec<Vec<&'static str>> {
      let shells = [vec!["sh"], vec!["dash"], vec!["bash"], vec!["busybox", "sh"]];
      shells.into_iter().filter(|shell| find(shell[0]).exists()).collect()
    }

    /// The script with this in place of a reading.
    fn with_reading(reading: &str) -> String {
      let script = super::super::script(true);
      let changed = script.replacen("\nall() {", &format!("\nall() {{ {reading}; }}\nunused() {{"), 1);
      assert_ne!(changed, script);
      changed
    }

    /// All programs of this computer, once with each `awk` that it has.
    fn with_each_awk() -> Vec<tempfile::TempDir> {
      let awks = ["awk", "gawk", "mawk", "original-awk", "busybox"].map(find);
      let folders = awks.iter().filter(|awk| awk.exists()).map(|awk| {
        let folder = without_awk();
        std::os::unix::fs::symlink(awk, folder.path().join("awk")).unwrap();
        folder
      });
      folders.collect()
    }

    /// All programs of this computer but `awk`.
    fn without_awk() -> tempfile::TempDir {
      let folder = tempfile::tempdir().unwrap();
      for path in std::env::split_paths(&std::env::var_os("PATH").unwrap()) {
        for file in std::fs::read_dir(path).into_iter().flatten().flatten() {
          let name = file.file_name();
          if name != "awk" {
            let _ = std::os::unix::fs::symlink(file.path(), folder.path().join(name));
          }
        }
      }
      folder
    }

    #[test]
    fn it_answers_each_request_in_each_shell() {
      // A Mac takes over a second for each.
      let count = if cfg!(target_os = "macos") { 3 } else { 50 };
      std::thread::scope(|scope| {
        for shell in shells() {
          scope.spawn(move || Host::start(&shell, &super::super::script(true), None).read(count));
        }
      });
    }

    #[test]
    fn it_cuts_a_long_line_and_loses_nothing() {
      let text = "0123456789".repeat(1000);
      let script = with_reading(&format!("echo {text}; echo; echo short"));
      let folders = with_each_awk();
      let check = |shell: &[&str], path: &Path| {
        let mut host = Host::start(shell, &script, Some(path));
        // The input stays open and no other request follows, so a part that waits for one would never come.
        host.send(READ_ALL);
        let mut parser = Parser {
          is_ready: true,
          ..Parser::default()
        };
        loop {
          let line = host.line();
          assert!(line.len() < 4096);
          if line == "all >" {
            break;
          }
          parser.push(&line).unwrap();
        }
        let awk = std::fs::read_link(path.join("awk"));
        assert!(parser.text == format!("{text}\n\nshort\n"), "{shell:?} {awk:?}");
      };
      std::thread::scope(|scope| {
        for shell in shells() {
          for folder in &folders {
            let (shell, check) = (shell.clone(), &check);
            scope.spawn(move || check(&shell, folder.path()));
          }
        }
      });
    }

    #[test]
    fn it_ends_with_its_input() {
      for shell in shells() {
        let mut host = Host::start(&shell, &super::super::script(true), None);
        host.input = None;
        assert!(host.child.wait().unwrap().success());
      }
    }

    #[test]
    fn it_goes_on_while_a_reading_hangs() {
      let folder = without_awk();
      let check = |shell: &[&str], path| {
        let mut host = Host::start(shell, &with_reading("echo; sleep 2; echo"), path);
        host.send(READ_ALL);
        while host.line() != "all <" {}
        host.send("nonsense\n\nread nothing\n");
        host.send(READ_ALL);
        let lines: Vec<String> = (0..7).map(|_| host.line()).collect();
        // The second one starts before the first one ends.
        let second = lines.iter().position(|line| line == "all <").unwrap();
        let end = lines.iter().position(|line| line == "all >").unwrap();
        assert!(second < end, "{shell:?} {lines:?}");
      };
      std::thread::scope(|scope| {
        for shell in shells() {
          for path in [None, Some(folder.path())] {
            let shell = shell.clone();
            scope.spawn(move || check(&shell, path));
          }
        }
      });
    }

    #[test]
    fn it_keeps_its_input_from_the_commands_of_a_reading() {
      for shell in shells() {
        let mut host = Host::start(&shell, &with_reading("cat"), None);
        host.send(&READ_ALL.repeat(20));
        let lines: Vec<String> = (0..40).map(|_| host.line()).collect();
        assert_eq!(lines.iter().filter(|line| *line == "all >").count(), 20);
      }
    }

    #[test]
    fn it_works_without_awk() {
      let folder = without_awk();
      for shell in shells() {
        Host::start(&shell, &super::super::script(true), Some(folder.path())).read(3);
      }
    }
  }
}
