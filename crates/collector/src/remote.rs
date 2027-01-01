mod linux;
mod macos;

use std::collections::{BTreeMap, HashMap, VecDeque};

use mako_model::{Gpu, Interface, Snapshot, Volume};

use crate::{filter, gpu, inventory::OUTPUT_LIMIT, with_slow};

/// The least time that a rate covers, in seconds. Linux counts CPU time in steps of 10 ms. It is a little less than
/// 200 ms, since the difference of two times is not exact.
const SPAN: f64 = 0.199;

#[derive(Default)]
struct Counters {
  busy: Vec<(u64, u64)>,
  cpu: f64,
  /// The bytes that each disk read and wrote.
  disks: BTreeMap<String, (u64, u64)>,
  network: BTreeMap<String, (u64, u64)>,
  processes: HashMap<u32, u64>,
  seconds: f64,
  ticks: Option<[u32; 4]>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("the host sent no {0} readings")]
  Missing(&'static str),
  #[error("the host sent far more than Mako reads")]
  TooLong,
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

/// What Mako can ask a host for. A host answers each by itself, so that a slow one holds no other up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Group {
  /// A whole reading.
  All,
  Gpu,
  /// All that the system has at hand.
  Quick,
  /// The processes, the temperatures and the disk space.
  Slow,
}

impl Group {
  /// The group that a line belongs to, and the rest of the line.
  fn split(line: &str) -> Option<(Self, &str)> {
    let (name, rest) = line.split_once(' ')?;
    let group = match name {
      "all" => Self::All,
      "gpu" => Self::Gpu,
      "quick" => Self::Quick,
      "slow" => Self::Slow,
      _ => return None,
    };
    Some((group, rest))
  }

  /// The line that asks a host that is ready for it.
  pub fn request(self) -> &'static str {
    match self {
      Self::All => "read all\n",
      Self::Gpu => "read gpu\n",
      Self::Quick => "read quick\n",
      Self::Slow => "read slow\n",
    }
  }
}

/// What a line from a host is.
#[derive(Debug, PartialEq)]
pub enum Heard {
  /// The end of an answer. Only a whole reading and the quick numbers give a snapshot, and not the first of them, since
  /// a rate needs two.
  End(Group, Option<Box<Snapshot>>),
  /// No line of a reading, such as a text from the login files of the host.
  Other,
  /// A line of an answer that goes on.
  Part(Group),
  /// The host waits for requests from here on.
  Ready,
}

/// The last readings of the counters, the oldest first.
#[derive(Default)]
struct History(VecDeque<Counters>);

impl History {
  /// The newest reading that lies far enough back to measure from.
  fn base(&mut self, seconds: f64) -> Option<&Counters> {
    if self.0.back().is_some_and(|last| seconds < last.seconds) {
      // The host started again, and its counters too.
      self.0.clear();
    }
    // Bound the history even when a host sends a clock that stands still.
    if self.0.len() == 4 {
      self.0.remove(1);
    }
    while self.0.get(1).is_some_and(|next| seconds - next.seconds >= SPAN) {
      self.0.pop_front();
    }
    self.0.front().filter(|first| seconds - first.seconds >= SPAN)
  }
}

#[derive(Default)]
pub struct Parser {
  /// The newest GPUs, or nothing before the first answer.
  gpus: Option<Vec<Gpu>>,
  has_groups: bool,
  is_mac: bool,
  is_ready: bool,
  quick: History,
  slow: History,
  /// The newest tasks, temperatures and volumes.
  slow_values: Option<Snapshot>,
  /// The answer of each group so far. One text, since a string for each short line would take many times the room.
  texts: [String; 4],
}

impl Parser {
  /// Whether the host answers for each group by itself.
  pub fn has_groups(&self, fast: bool) -> bool {
    self.has_groups && (!self.is_mac || fast)
  }

  pub fn push(&mut self, line: &str) -> Result<Heard, Error> {
    if !self.is_ready {
      return match line.strip_prefix("@@ ready ") {
        None => Ok(Heard::Other),
        Some(system @ ("Darwin" | "Darwin-fast" | "Linux")) => {
          self.has_groups = system != "Darwin";
          self.is_mac = system != "Linux";
          self.is_ready = true;
          Ok(Heard::Ready)
        }
        Some(system) => Err(Error::Unsupported(system.to_owned())),
      };
    }
    let Some((group, line)) = Group::split(line) else {
      return Ok(Heard::Other);
    };
    let text = &mut self.texts[group as usize];
    if let Some(piece) = line.strip_prefix('|') {
      text.push_str(piece);
      text.push('\n');
    } else if let Some(piece) = line.strip_prefix('+') {
      // It goes on with the line before it.
      text.pop();
      text.push_str(piece);
      text.push('\n');
    } else if line == ">" {
      let text = std::mem::take(text);
      return Ok(Heard::End(group, self.end(group, &Frame::parse(&text))?.map(Box::new)));
    } else {
      text.clear();
    }
    if text.len() as u64 > OUTPUT_LIMIT {
      return Err(Error::TooLong);
    }
    Ok(Heard::Part(group))
  }

  /// Puts the newest of the other groups into the quick numbers.
  fn complete(&self, snapshot: Snapshot) -> Snapshot {
    let snapshot = snapshot
      .with_at(mako_model::now())
      .with_gpus(self.gpus.clone().unwrap_or_default())
      .with_gpus_pending(self.gpus.is_none());
    with_slow(snapshot, self.slow_values.as_ref())
  }

  /// Takes what a whole answer says.
  fn end(&mut self, group: Group, frame: &Frame) -> Result<Option<Snapshot>, Error> {
    if matches!(group, Group::All | Group::Gpu) && !gpu::is_late(frame.lines("gpu")) {
      self.gpus = Some(gpu::parse(frame.lines("gpu")));
    }
    if self.is_mac || (group == Group::All && !frame.0.contains_key("stat")) {
      if frame.0.contains_key("fallback") {
        self.has_groups = false;
        return Ok(None);
      }
      if frame.0.contains_key("late") || group == Group::Gpu {
        return Ok(None);
      }
      if matches!(group, Group::All | Group::Slow) {
        self.slow_values = Some(macos::slow(frame));
        if group == Group::Slow {
          return Ok(None);
        }
      }
      let base = self.quick.base(macos::seconds(frame)?);
      let is_first = base.is_none();
      let (snapshot, counters) = macos::parse(frame, base)?;
      self.quick.0.push_back(counters);
      return Ok((!is_first).then(|| self.complete(snapshot)));
    }
    if matches!(group, Group::All | Group::Slow) && !frame.0.contains_key("late") {
      let base = self.slow.base(linux::seconds(frame)?);
      let is_first = base.is_none();
      let (values, counters) = linux::slow(frame, base)?;
      self.slow.0.push_back(counters);
      if !is_first {
        self.slow_values = Some(values);
      }
    }
    if !matches!(group, Group::All | Group::Quick) {
      return Ok(None);
    }
    let base = self.quick.base(linux::seconds(frame)?);
    let is_first = base.is_none();
    let (snapshot, counters) = linux::quick(frame, base)?;
    self.quick.0.push_back(counters);
    Ok((!is_first).then(|| self.complete(snapshot)))
  }
}

/// The script that a host runs to answer requests. It says when it is ready for the first one. Its process list costs
/// the most, so a caller that reads none can leave it out.
pub fn script(has_processes: bool) -> String {
  let processes = if has_processes { "yes" } else { "no" };
  let script = include_str!("remote.sh").replace("#GPU", gpu::SCRIPT);
  format!("processes={processes}\n{script}")
}

/// The time that starts a line, in seconds. A bad one must not pass for a host that started again.
fn clock(line: &str) -> Result<f64, Error> {
  let seconds = line.split_whitespace().next().and_then(|at| at.parse::<f64>().ok());
  seconds
    .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
    .ok_or(Error::Missing("clock"))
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
/// device off, and its device on macOS. Each line comes with its `filter::space`.
fn volumes<'a>(lines: impl Iterator<Item = (&'a str, Option<String>)>) -> Vec<Volume> {
  filter::volumes(
    lines
      .skip(1)
      .filter_map(|(line, space)| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let size = |index: usize| fields.get(index)?.parse::<u64>().ok();
        let (total, available) = (size(1)?, size(3)?);
        let mount = fields.get(5..)?.join(" ");
        filter::is_storage(fields[0], &mount).then(|| {
          let volume = Volume::new(mount, total.saturating_sub(available) * 1024, total * 1024);
          (volume, space)
        })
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

      const GPU: &str = "@@ gpu\nnvidia RTX, 40, 50, 100, 1000, 30, 90, 200\n";

      /// Takes the whole answer of one group.
      fn answer(parser: &mut Parser, group: Group, text: &str) -> Option<Snapshot> {
        parser.is_ready = true;
        let name = group.request().trim().strip_prefix("read ").unwrap();
        for line in text.lines() {
          assert_eq!(parser.push(&format!("{name} |{line}")).unwrap(), Heard::Part(group));
        }
        match parser.push(&format!("{name} >")).unwrap() {
          Heard::End(ended, snapshot) if ended == group => snapshot.map(|snapshot| *snapshot),
          other => panic!("{other:?}"),
        }
      }

      fn feed(parser: &mut Parser, frame: &str) -> Option<Snapshot> {
        answer(parser, Group::All, frame)
      }

      /// The names of the newest volumes.
      fn names(parser: &Parser) -> Vec<&str> {
        let volumes = parser.slow_values.as_ref().unwrap().volumes();
        volumes.iter().map(|volume| volume.name().as_str()).collect()
      }

      /// The quick numbers after this many hundredths of a second, on a host that is busy half of the time and gets 1000
      /// bytes a second.
      fn quick(at: u64) -> String {
        let (seconds, rest, half, bytes) = (at / 100, at % 100, at / 2, at * 10);
        format!(
          "@@ uptime\n{seconds}.{rest:02} 1.00\n@@ stat\ncpu  {half} 0 0 {half} 0 0 0 0\ncpu0 {half} 0 0 {half} 0 0 0 0\n\
           @@ memory\nMemTotal: 1000 kB\nMemFree: 200 kB\n@@ load\n0.50 0.40 0.30 1/2 3\n\
           @@ network\n  eth0: {bytes} 0 0 0 0 0 0 0 {bytes} 0\n@@ diskio\n"
        )
      }

      /// The slow values at that time, with a process that takes a quarter of the host.
      fn slow(at: u64) -> String {
        let (seconds, rest, half, ticks) = (at / 100, at % 100, at / 2, at / 4);
        format!(
          "@@ uptime\n{seconds}.{rest:02} 1.00\n@@ stat\ncpu  {half} 0 0 {half} 0 0 0 0\n{}",
          slow_part(ticks)
        )
      }

      fn slow_part(ticks: u64) -> String {
        format!(
          "@@ volumes\nFilesystem Type 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 ext4 100 30 60 34% /\n\
           @@ temperature\nk10temp 51000\n@@ pagesize\n4096\n@@ users\n 42 dev\n\
           @@ processes\n42 (a) S 1 1 1 0 -1 0 0 0 0 0 {ticks} 0 0 0 20 0 1 0 5 0 10 0\n"
        )
      }

      #[test]
      fn it_covers_200_ms_with_the_quick_numbers() {
        let mut parser = Parser::default();
        for at in [1000, 1010] {
          assert!(answer(&mut parser, Group::Quick, &quick(at)).is_none());
        }
        for at in (1020..1100).step_by(10) {
          let snapshot = answer(&mut parser, Group::Quick, &quick(at)).unwrap();
          assert_eq!((snapshot.cpu(), snapshot.cores().as_slice()), (50.0, [50.0].as_slice()));
          assert!((snapshot.interfaces()[0].download() - 1000.0).abs() < 1e-6);
          assert!(snapshot.gpus_pending() && snapshot.tasks_pending());
          assert!(parser.quick.0.len() <= 3);
        }
      }

      #[test]
      fn it_gives_no_spike_when_the_host_starts_again() {
        let mut parser = Parser::default();
        for at in [900_000, 900_100] {
          answer(&mut parser, Group::Quick, &quick(at));
        }
        assert!(answer(&mut parser, Group::Quick, &quick(500)).is_none());
        let snapshot = answer(&mut parser, Group::Quick, &quick(600)).unwrap();
        assert_eq!(snapshot.cpu(), 50.0);
        assert_eq!(snapshot.interfaces(), &[Interface::new("eth0", 1000.0, 1000.0)]);
      }

      #[test]
      fn it_gives_the_same_from_groups_as_from_whole_readings() {
        let whole = |at: u64| format!("{}{}{GPU}", quick(at), slow_part(at / 4));
        let mut one = Parser::default();
        answer(&mut one, Group::All, &whole(1000));
        let expected = answer(&mut one, Group::All, &whole(1200)).unwrap().with_at(0);
        assert_eq!((expected.gpus().len(), expected.volumes().len()), (1, 1));
        let mut other = Parser::default();
        for at in [1000, 1200] {
          answer(&mut other, Group::Slow, &slow(at));
          answer(&mut other, Group::Gpu, GPU);
          let snapshot = answer(&mut other, Group::Quick, &quick(at));
          assert_eq!(
            snapshot.map(|snapshot| snapshot.with_at(0)),
            (at == 1200).then(|| expected.clone())
          );
        }
        // It goes from the one to the other and back with nothing empty.
        for (group, text) in [
          (Group::Quick, quick(1300)),
          (Group::All, whole(1500)),
          (Group::Quick, quick(1550)),
        ] {
          let snapshot = answer(&mut one, group, &text).unwrap().with_at(0);
          assert_eq!(snapshot.with_uptime(12), expected);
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
        assert_eq!(parser.texts[0], "@@ uptime\n\n+5\n");
      }

      #[test]
      fn it_keeps_its_values_when_an_answer_is_late() {
        let mut parser = Parser::default();
        for at in [1000, 1100] {
          answer(&mut parser, Group::Slow, &slow(at));
          answer(&mut parser, Group::Gpu, GPU);
          answer(&mut parser, Group::Quick, &quick(at));
        }
        let before = answer(&mut parser, Group::Quick, &quick(1200)).unwrap();
        answer(
          &mut parser,
          Group::Slow,
          "@@ uptime\n13.00 1\n@@ stat\ncpu 1 1\n@@ volumes\n@@ late\n",
        );
        answer(&mut parser, Group::Gpu, "@@ gpu\nnvidia @@ late\n");
        let after = answer(&mut parser, Group::Quick, &quick(1300)).unwrap();
        let whole = format!("{}@@ volumes\n@@ late\n@@ gpu\nnvidia @@ late\n", quick(1500));
        for after in [after, answer(&mut parser, Group::All, &whole).unwrap()] {
          assert_eq!(
            after.with_at(0).with_uptime(0),
            before.clone().with_at(0).with_uptime(0)
          );
        }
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
        assert!(parser.slow.0.iter().all(|counters| counters.busy.len() == 1));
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
      fn it_reads_a_mac_at_a_short_pace_and_returns_to_whole_readings() {
        let mut parser = Parser::default();
        assert_eq!(parser.push("@@ ready Darwin-fast").unwrap(), Heard::Ready);
        assert!(parser.has_groups(true));
        assert!(!parser.has_groups(false));
        let quick = |clock: &str, user: u32, idle: u32, bytes: u64| {
          format!(
            "@@ uptime\n41242\n{{ sec = 1000 }}\n@@ memory\nhw.memsize: 34359738368\nhw.ncpu: 12\n\
             Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free: 122553.\nAnonymous pages: 1099298.\n\
             @@ load\n{{ 1.79 2.65 3.41 }}\n@@ network\nen0 1500 <Link#7> 02:00:00:00:00:01 38849436 0 {bytes} 8919270 0 3386439566 0\n\
             @@ diskio\n+-o IOBlockStorageDriver  <class IOBlockStorageDriver, id 0x100000611, registered>\n\
             \"Statistics\" = {{\"Bytes (Read)\"={bytes},\"Bytes (Write)\"=1506989228032}}\n\
             @@ ticks\n{clock} {user} 1745921 {idle} 0"
          )
        };
        assert!(answer(&mut parser, Group::Quick, &quick("41242.282", u32::MAX - 9, 100, 1000)).is_none());
        answer(
          &mut parser,
          Group::Slow,
          "@@ memory\nhw.ncpu: 12\n@@ processes\n341 root 24.0 8752 Browser",
        );
        answer(&mut parser, Group::Gpu, GPU);
        let snapshot = answer(&mut parser, Group::Quick, &quick("41243.382", 10, 180, 2100)).unwrap();
        assert_eq!(snapshot.cpu(), 20.0);
        assert_eq!(snapshot.disk_read().unwrap().round(), 1000.0);
        assert_eq!(snapshot.gpus().len(), 1);
        let mako_model::Tasks::Processes(tasks) = snapshot.tasks() else {
          panic!("missing tasks")
        };
        assert_eq!(tasks[0].cpu(), 2.0);
        answer(&mut parser, Group::Quick, "@@ fallback");
        assert!(!parser.has_groups(true));
        let whole = "@@ uptime\n41245\n@@ cpu\nCPU usage: 25.0% user, 75.0% idle\n@@ load\n{ 1 2 3 }";
        assert_eq!(feed(&mut parser, whole).unwrap().cpu(), 25.0);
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
             /dev/disk3s5 1000 590 399 51% /System/Volumes/Data\n\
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
        // A write between the two lines changes what is left, and "/" has the space of the whole pool.
        assert_eq!(snapshot.volumes(), &[Volume::new("/", 600 * 1024, 1000 * 1024)]);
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
        let frame = |seconds: u64, ticks: u64, end: &str| {
          format!(
            "@@ uptime\n{seconds}.00 1.00\n@@ stat\ncpu {ticks} 0 0 1\n@@ load\n0 0 0\n@@ pagesize\n4096\n@@ processes\n\
             7 (cut) S 1 1 1 0 -1 0 0 0 0 0 {ticks} 0{end}\n8 (gone) S 1 1\n\
             42 (whole) S 1 1 1 0 -1 0 0 0 0 0 5 0 0 0 20 0 1 0 5 0 10 0"
          )
        };
        let mut parser = Parser::default();
        feed(&mut parser, &frame(10, 100, ""));
        let names = |snapshot: Snapshot| match snapshot.tasks() {
          mako_model::Tasks::Processes(processes) => processes
            .iter()
            .map(|process| (process.name().clone(), process.cpu()))
            .collect::<Vec<_>>(),
          mako_model::Tasks::Apps(_) => panic!("a host lists processes"),
        };
        let whole = || ("whole".to_owned(), 0.0);
        assert_eq!(names(feed(&mut parser, &frame(12, 100, "")).unwrap()), [whole()]);
        // The time that a cut line held still counts.
        let snapshot = feed(&mut parser, &frame(14, 200, " 0 0 20 0 1 0 5 0 10 0")).unwrap();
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
      fn it_refuses_a_bad_clock_and_keeps_its_history() {
        let mac =
          |clock: &str| format!("@@ uptime\n{clock}\n@@ cpu\nCPU usage: 20.0% user, 80.0% idle\n@@ load\n{{ 1 1 1 }}");
        let ticks = |clock: &str| format!("@@ uptime\n9\n@@ load\n{{ 1 1 1 }}\n@@ ticks\n{clock} 1 1 1 1");
        let linux = |clock: &str| quick(1000).replace("10.00 1.00", &format!("{clock} 1.00"));
        let slow = |clock: &str| slow(1000).replace("10.00 1.00", &format!("{clock} 1.00"));
        type Case<'a> = (Group, bool, &'a dyn Fn(&str) -> String);
        let cases: [Case; 4] = [
          (Group::Quick, false, &linux),
          (Group::Slow, false, &slow),
          (Group::Quick, true, &mac),
          (Group::Quick, true, &ticks),
        ];
        for (group, is_mac, frame) in cases {
          let mut parser = Parser {
            is_mac,
            ..Parser::default()
          };
          answer(&mut parser, group, &frame("10"));
          for clock in ["", "ten", "-1", "NaN", "inf"] {
            // A mark takes the place of a missing clock, or the next field would.
            let text = frame(if clock.is_empty() { "|" } else { clock });
            let name = group.request().trim().strip_prefix("read ").unwrap();
            for line in text.lines() {
              parser.push(&format!("{name} |{line}")).unwrap();
            }
            let result = parser.push(&format!("{name} >"));
            assert!(matches!(result, Err(Error::Missing("clock"))), "{clock} {result:?}");
          }
          answer(&mut parser, group, &frame("12"));
          let history = if group == Group::Slow {
            &parser.slow
          } else {
            &parser.quick
          };
          assert_eq!(
            history.0.iter().map(|counters| counters.seconds).collect::<Vec<_>>(),
            [10.0, 12.0]
          );
        }
      }

      #[test]
      fn it_refuses_a_group_that_never_ends() {
        let mut parser = Parser {
          is_ready: true,
          ..Parser::default()
        };
        let line = format!("slow |{}", "x".repeat(1024 * 1024));
        let refused = (0..20).position(|_| {
          answer(&mut parser, Group::Gpu, GPU);
          matches!(parser.push(&line), Err(Error::TooLong))
        });
        assert_eq!(refused, Some(15));
      }

      #[test]
      fn it_refuses_a_system_it_has_no_commands_for() {
        let error = Parser::default().push("@@ ready FreeBSD").unwrap_err();
        assert!(error.to_string().contains("FreeBSD"));
      }

      #[test]
      fn it_shows_each_disk_of_a_linux_host_once() {
        // Each of these is text in the form of `df`, not from a host with such disks.
        let table = "/dev/sda2 btrfs 1000 590 400 60% /home\n/dev/sda2 btrfs 1000 590 401 60% /\n\
                     /dev/sdb1 ext4 500 100 400 20% /srv\n/dev/sdb1 ext4 500 101 399 21% /srv/files\n\
                     /dev/sdc1 ext4 900 1 899 1% /new/a\n/dev/sdd1 ext4 900 1 899 1% /new/b\n\
                     tank zfs 800 1 700 1% /tank\ntank/media zfs 750 50 700 7% /tank/media\n\
                     share virtiofs 300 100 200 34% /mnt/one\nother virtiofs 300 100 200 34% /mnt/other\n";
        let mut parser = Parser::default();
        for at in [1000, 1200] {
          let text = slow(at).replace("/dev/sda1 ext4 100 30 60 34% /\n", table);
          answer(&mut parser, Group::Slow, &text);
        }
        assert_eq!(
          names(&parser),
          ["/", "/srv", "/tank", "/new/a", "/new/b", "/mnt/one", "/tank/media"]
        );
      }

      #[test]
      fn it_shows_each_disk_of_a_mac_once() {
        let table = "@@ volumes\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
                     /dev/disk3s1s1 1000 10 400 3% /\n/dev/disk3s7 1000 590 399 51% /Volumes/my work\n\
                     /dev/disk4s1 900 1 899 1% /Volumes/a\n/dev/disk4s2 900 1 899 1% /Volumes/b\n";
        let mounts = "@@ mounts\n/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n\
                      /dev/disk3s7 on /Volumes/my work (apfs, local, journaled)\n\
                      /dev/disk4s1 on /Volumes/a (exfat, local)\n/dev/disk4s2 on /Volumes/b (exfat, local)\n";
        let mut parser = Parser {
          is_mac: true,
          ..Parser::default()
        };
        answer(&mut parser, Group::Slow, &format!("{table}{mounts}"));
        assert_eq!(names(&parser), ["/", "/Volumes/a", "/Volumes/b"]);
        // Without the types, nothing tells a container from a drive, and equal numbers decide.
        answer(&mut parser, Group::Slow, table);
        assert_eq!(names(&parser), ["/", "/Volumes/a", "/Volumes/my work"]);
      }

      #[test]
      fn it_takes_no_line_of_a_process_name_for_a_section() {
        let name = " 43 (a\n @@ late\n @@ volumes\n b) S 1 1\n";
        let whole = |at: u64| format!("{}{GPU}{}", quick(at), slow_part(at / 4));
        let read = |name: &str| {
          let (mut one, mut other) = (Parser::default(), Parser::default());
          answer(&mut one, Group::All, &format!("{}{name}", whole(1000)));
          answer(&mut other, Group::Quick, &quick(1000));
          for at in [1000, 1200] {
            answer(&mut other, Group::Slow, &format!("{}{name}", slow(at)));
          }
          [
            answer(&mut one, Group::All, &format!("{}{name}", whole(1200))),
            answer(&mut other, Group::Quick, &quick(1200)),
          ]
          .map(|snapshot| snapshot.unwrap().with_at(0))
        };
        let expected = read("");
        assert!(expected.iter().all(|snapshot| snapshot.volumes().len() == 1));
        assert_eq!(read(name), expected);
      }

      #[test]
      fn it_tells_the_text_of_the_host_from_the_lines_of_the_script() {
        let mut parser = Parser::default();
        for line in ["", "Welcome to @@ ready Linux", "all >", "all |@@ stat"] {
          assert_eq!(parser.push(line).unwrap(), Heard::Other, "{line}");
        }
        assert_eq!(parser.push("@@ ready Linux").unwrap(), Heard::Ready);
        for line in ["all <", "all |@@ ready FreeBSD", "all |all >", "all |"] {
          assert_eq!(parser.push(line).unwrap(), Heard::Part(Group::All), "{line}");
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
      io::{BufRead, BufReader, Write},
      path::Path,
      process::{Child, ChildStdin, Command, Stdio},
      sync::mpsc,
    };

    use pretty_assertions::assert_eq;

    use super::*;
    use crate::pipe::{LONG, Pipe};

    /// A shell on this computer that runs the script, as a host does.
    struct Host {
      child: Child,
      input: Option<ChildStdin>,
      output: mpsc::Receiver<String>,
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
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let (sender, output) = mpsc::channel();
        std::thread::spawn(move || lines.map_while(Result::ok).try_for_each(|line| sender.send(line)));
        let mut host = Self {
          input: child.stdin.take(),
          output,
          child,
        };
        host.send(script);
        assert!(host.line().starts_with("@@ ready "));
        host
      }

      fn line(&self) -> String {
        self.output.recv_timeout(LONG).unwrap()
      }

      /// Asks for this many readings, one after the other, and for more until one lies far enough from the first.
      fn read(&mut self, count: usize) {
        let mut parser = Parser {
          is_ready: true,
          ..Parser::default()
        };
        let (mut index, mut has_snapshot) = (0, false);
        while index < count || !has_snapshot {
          self.send(&format!("ping {index}\n{}", Group::All.request()));
          assert_eq!(self.line(), format!("@@ pong {index}"));
          let snapshot = loop {
            match parser.push(&self.line()).unwrap() {
              Heard::End(_, snapshot) => break snapshot,
              Heard::Part(_) => {}
              other => panic!("{other:?}"),
            }
          };
          assert!(!has_snapshot || snapshot.is_some());
          has_snapshot = snapshot.is_some();
          assert!(index > 0 || !has_snapshot);
          assert!(snapshot.is_none_or(|snapshot| snapshot.memory().total() > 0));
          index += 1;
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

    /// The script with other functions in place of its own.
    fn with_functions(functions: &str) -> String {
      let script = super::super::script(true);
      let start = script.strip_suffix("\nserve\n").unwrap();
      format!("{start}\n{functions}\nserve\n")
    }

    /// The script with this in place of a reading.
    fn with_reading(reading: &str) -> String {
      let script = super::super::script(true);
      let changed = script.replacen("\nall() {", &format!("\nall() {{ {reading}; }}\nunused() {{"), 1);
      assert_ne!(changed, script);
      changed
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
    fn it_answers_pings_before_each_long_process_list() {
      let script =
        with_reading("section processes; awk 'BEGIN {for (i=1;i<=2000;i++) print i, \"user 1.0 20000 job\"}'");
      for shell in shells() {
        let mut host = Host::start(&shell, &script, None);
        for number in 1..=3 {
          host.send(&format!("ping {number}\nread all\n"));
          assert_eq!(host.line(), format!("@@ pong {number}"));
          assert_eq!(host.line(), "all <");
          let mut parser = Parser {
            is_ready: true,
            ..Parser::default()
          };
          loop {
            let line = host.line();
            if line == "all >" {
              break;
            }
            parser.push(&line).unwrap();
          }
          assert_eq!(parser.texts[0].lines().count(), 2001);
          assert!(parser.texts[0].ends_with("2000 user 1.0 20000 job\n"));
        }
      }
    }

    #[test]
    fn it_answers_two_groups_while_the_third_takes_long() {
      let folder = without_awk();
      let check = |shell: &[&str], path, slow: &str| {
        // The slow group ends when this goes, so no slow computer lets it end before the others.
        let hold = Pipe::new();
        let functions: Vec<String> = ["gpu", "quick", "slow"]
          .iter()
          .map(|name| {
            format!(
              "{name}() {{ {}echo; }}",
              if *name == slow { "read -r _ <&8; " } else { "" }
            )
          })
          .collect();
        let functions = format!("exec 8<{}\n{}", hold.path(), functions.join("\n"));
        let mut host = Host::start(shell, &with_functions(&functions), path);
        host.send(&format!("read {slow}\n"));
        let others: Vec<&str> = ["gpu", "quick", "slow"]
          .into_iter()
          .filter(|name| *name != slow)
          .collect();
        for _ in 0..5 {
          for other in &others {
            host.send(&format!("read {other}\n"));
            loop {
              let line = host.line();
              assert_ne!(line, format!("{slow} >"), "{shell:?}");
              if line == format!("{other} >") {
                break;
              }
            }
          }
        }
        drop(hold);
        while host.line() != format!("{slow} >") {}
      };
      std::thread::scope(|scope| {
        for shell in shells() {
          for path in [None, Some(folder.path())] {
            for slow in ["gpu", "quick", "slow"] {
              let (shell, check) = (shell.clone(), &check);
              scope.spawn(move || check(&shell, path, slow));
            }
          }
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
        host.send(Group::All.request());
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
        assert!(parser.texts[0] == format!("{text}\n\nshort\n"), "{shell:?} {awk:?}");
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

    #[cfg(target_os = "linux")]
    #[test]
    fn it_ends_a_program_that_hangs_and_says_so() {
      use std::os::unix::fs::PermissionsExt;

      let folder = without_awk();
      let hold = Pipe::new();
      // BusyBox can run its own df and ps before looking in PATH.
      for name in ["test-df", "test-ps", "nvidia-smi"] {
        let path = folder.path().join(name);
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, format!("#!/bin/sh\nexec cat {}\n", hold.path())).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
      }
      let script = super::super::script(true)
        .replace("timeout 30 \"$@\"", "timeout 1 \"$@\"")
        .replace("within df", "within test-df")
        .replace("within ps", "within test-ps");
      for shell in shells() {
        let mut host = Host::start(&shell, &script, Some(folder.path()));
        for (name, late) in [("slow", "slow |@@ late"), ("gpu", "gpu |nvidia @@ late")] {
          // The second request starts the program again.
          for _ in 0..2 {
            host.send(&format!("read {name}\n"));
            let end = format!("{name} >");
            let lines: Vec<String> = std::iter::repeat_with(|| host.line())
              .take_while(|line| *line != end)
              .collect();
            assert_eq!(
              lines.iter().filter(|line| *line == late).count(),
              if name == "slow" { 2 } else { 1 },
              "{shell:?} {name}"
            );
          }
        }
      }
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
        // Each reading waits for a line, so none ends by itself before the second one starts.
        let hold = Pipe::new();
        let script = format!("exec 8<{}\n{}", hold.path(), with_reading("echo; read -r _ <&8; echo"));
        let mut host = Host::start(shell, &script, path);
        host.send(Group::All.request());
        while host.line() != "all <" {}
        host.send("nonsense\n\nread nothing\n");
        host.send(Group::All.request());
        loop {
          let line = host.line();
          assert_ne!(line, "all >", "{shell:?}");
          if line == "all <" {
            break;
          }
        }
        for _ in 0..2 {
          hold.go_on();
          while host.line() != "all >" {}
        }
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

    #[cfg(target_os = "linux")]
    #[test]
    fn it_keeps_a_process_name_apart_from_its_sections() {
      let folder = tempfile::tempdir().unwrap();
      let program = folder.path().join("a\n@@ late\nb");
      std::fs::copy(find("sh"), &program).unwrap();
      let mut child = Command::new(&program)
        .args(["-c", "read line"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
      let mut host = Host::start(&["sh"], &super::super::script(true), None);
      host.send(Group::Slow.request());
      let lines: Vec<String> = std::iter::repeat_with(|| host.line())
        .take_while(|line| line != "slow >")
        .collect();
      let _ = child.kill();
      let _ = child.wait();
      assert!(lines.iter().any(|line| line == "slow | @@ late"));
      assert!(lines.iter().all(|line| line != "slow |@@ late"));
    }

    #[test]
    fn it_keeps_its_input_from_the_commands_of_a_reading() {
      for shell in shells() {
        let mut host = Host::start(&shell, &with_reading("cat"), None);
        host.send(&Group::All.request().repeat(20));
        let lines: Vec<String> = (0..40).map(|_| host.line()).collect();
        assert_eq!(lines.iter().filter(|line| *line == "all >").count(), 20);
      }
    }

    #[test]
    fn it_reads_the_temperature_of_each_core() {
      let sys = crate::cores::write_sys(&crate::cores::two_packages());
      let script = with_functions("slow() { linux_heat; }").replace("/sys/", &format!("{}/", sys.path().display()));
      for shell in shells() {
        let mut host = Host::start(&shell, &script, None);
        host.send("read slow\n");
        let lines: Vec<String> = std::iter::repeat_with(|| host.line())
          .take_while(|line| line != "slow >")
          .filter_map(|line| Some(line.strip_prefix("slow |")?.to_owned()))
          .collect();
        let text = format!("@@ uptime\n10.00 1\n@@ stat\ncpu 1 1\n{}", lines.join("\n"));
        let (snapshot, _) = linux::slow(&Frame::parse(&text), None).unwrap();
        assert_eq!(snapshot.core_temperatures(), &crate::cores::TWO_PACKAGES, "{shell:?}");
        assert_eq!(snapshot.cpu_temperature(), Some(62.0));
      }
    }

    #[test]
    fn it_says_when_a_gpu_program_is_late() {
      // Each program is there and takes too long.
      let script = with_functions("command() { :; }\nuname() { echo Darwin; }\nwithin() { section late; }");
      for shell in shells() {
        let mut host = Host::start(&shell, &script, None);
        host.send(Group::Gpu.request());
        let lines: Vec<_> = (0..5).map(|_| host.line()).collect();
        let expected = [
          "gpu <",
          "gpu |@@ gpu",
          "gpu |nvidia @@ late",
          "gpu |apple @@ late",
          "gpu >",
        ];
        assert_eq!(lines, expected, "{shell:?}");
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
