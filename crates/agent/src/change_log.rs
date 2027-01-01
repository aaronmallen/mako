//! What this host is, and all that changed on it since the agent first looked.
//!
//! Two files hold that. `changes.jsonl` has one entry a line and only grows. `inventory.json` has the last look, what to
//! compare the next one with, and the entries that go with it. It is written first and whole. So a stop before the
//! entries are in the log leaves them there, and the next start adds those that the log lacks.

use std::{
  fs::{File, FileTimes, OpenOptions, TryLockError},
  io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom, Write},
  path::{Path, PathBuf},
  time::{Duration, SystemTime},
};

use mako_files::rights;
use mako_model::{Baseline, Entry, EntryKind, Inventory, Look};
use serde::{Deserialize, Serialize};

use crate::Error;

const LOCK: &str = "changes.lock";
const LOG: &str = "changes.jsonl";
const STATE: &str = "inventory.json";

/// The log of one agent, which holds it alone.
#[derive(Debug)]
pub struct ChangeLog {
  _lock: Option<File>,
  folder: PathBuf,
  state: State,
  /// The entries of the state that the log does not have yet.
  unwritten: Vec<Entry>,
}

impl ChangeLog {
  /// The entries after the one with this name, or all of them when the log has none with it.
  pub fn entries(folder: &Path, after: Option<&str>) -> std::io::Result<Entries> {
    let file = match File::open(folder.join(LOG)) {
      Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Entries::default()),
      file => file?,
    };
    let mut reader = BufReader::new(file);
    if let Some(after) = after {
      // A name stands in its own quotes, so this finds no other one that starts the same.
      let wanted = format!("\"id\":\"{after}\"");
      loop {
        let line = read_line(&mut reader)?;
        if line.is_empty() {
          reader.seek(SeekFrom::Start(0))?;
          break;
        }
        if line.contains(&wanted) && parse(&line).is_some_and(|entry| entry.id() == after) {
          break;
        }
      }
    }
    Ok(Entries {
      failure: None,
      reader: Some(Box::new(reader)),
    })
  }

  /// Takes back what the folder holds, and fails while another agent uses it.
  pub fn open(folder: &Path) -> Result<Self, Error> {
    let lock = lock(&folder.join(LOCK))?;
    let state = match read_state(&folder.join(STATE))? {
      Some(state) => state,
      None => State::new()?,
    };
    let last = repair(&folder.join(LOG))?;
    let mut log = Self {
      folder: folder.into(),
      _lock: lock,
      unwritten: state.unwritten_after(last.as_deref()),
      state,
    };
    log.write_entries()?;
    Ok(log)
  }

  /// Forgets the last look, so that nobody learns later what changed while this was off. The log stays.
  pub fn turn_off(folder: &Path) -> Result<(), Error> {
    let Some(state) = read_state(&folder.join(STATE))? else {
      return Ok(());
    };
    let Some(look) = &state.look else {
      return Ok(());
    };
    let mut log = Self::open(folder)?;
    let next = State {
      baseline: Baseline::default(),
      look: None,
      off_since: Some(look.at()),
      ..state
    };
    log.save(next)
  }

  /// Whether it is time for the next look.
  pub fn is_due(&self, now: i64) -> bool {
    Look::is_due(self.look().map(Look::at), now)
  }

  pub const fn look(&self) -> Option<&Look> {
    self.state.look.as_ref()
  }

  /// The name of the newest entry.
  pub fn newest(&self) -> Option<String> {
    (self.state.number > 0).then(|| self.state.name(self.state.number))
  }

  /// Compares a new look with those before it, and keeps what changed. When the save fails, the log is as if this look
  /// never was, and the next one finds the same changes. When a write after it fails, the look stays, and the next call
  /// adds the entries that the log lacks.
  pub fn push(&mut self, at: i64, inventory: Inventory) -> Result<(), Error> {
    self.write_entries()?;
    let look = Look::new(at, inventory);
    let (baseline, mut entries) = self.state.baseline.compare(&look);
    let is_same = self.look().is_some_and(|last| last.inventory() == look.inventory());
    if is_same && entries.is_empty() && self.state.baseline.is_settled() && baseline.is_settled() {
      self.state.baseline = baseline;
      self.state.look = Some(look);
      return Ok(self.keep_time(at)?);
    }
    if let (Some(since), Some(first)) = (self.state.off_since, entries.first_mut()) {
      *first = Entry::new(EntryKind::Off, since, at);
    }
    let mut next = State {
      baseline,
      look: Some(look),
      number: self.state.number,
      off_since: None,
      pending: Vec::new(),
      series: self.state.series.clone(),
    };
    for entry in entries {
      next.number += 1;
      let id = next.name(next.number);
      next.pending.push(entry.with_id(id));
    }
    self.save(next)?;
    self.unwritten = self.state.pending.clone();
    self.keep_time(at)?;
    self.write_entries()
  }

  /// Notes that a look found nothing new. The time of the file says so, and its contents stay.
  fn keep_time(&self, at: i64) -> std::io::Result<()> {
    let time = SystemTime::UNIX_EPOCH + Duration::from_millis(at.max(0) as u64);
    let file = OpenOptions::new().write(true).open(self.folder.join(STATE))?;
    file.set_times(FileTimes::new().set_modified(time))
  }

  fn save(&mut self, state: State) -> Result<(), Error> {
    mako_files::save(&self.folder.join(STATE), &serde_json::to_vec(&state)?)?;
    self.state = state;
    Ok(())
  }

  /// Adds the entries that the log lacks.
  fn write_entries(&mut self) -> Result<(), Error> {
    if self.unwritten.is_empty() {
      return Ok(());
    }
    let mut lines = Vec::new();
    for entry in &self.unwritten {
      serde_json::to_writer(&mut lines, entry)?;
      lines.push(b'\n');
    }
    let path = self.folder.join(LOG);
    match rights::create_file(&path) {
      Err(error) if error.kind() == ErrorKind::AlreadyExists => keep_private(&path)?,
      file => drop(file?),
    }
    let mut file = OpenOptions::new().append(true).open(&path)?;
    let length = file.metadata()?.len();
    if let Err(error) = file.write_all(&lines).and_then(|()| mako_files::sync(&file)) {
      // A full disk takes a part, and the next try writes all of it again.
      file.set_len(length)?;
      return Err(error.into());
    }
    self.unwritten.clear();
    Ok(())
  }
}

/// Reads the log from one place to its end.
#[derive(Default)]
pub struct Entries {
  /// Why it could not read on.
  pub failure: Option<std::io::Error>,
  reader: Option<Box<dyn BufRead + Send>>,
}

impl Entries {
  /// Those of a log that cannot be opened.
  pub fn failed(error: std::io::Error) -> Self {
    Self {
      failure: Some(error),
      reader: None,
    }
  }

  /// The next entries, about as many as one message can take. It passes over damaged lines, and gives nothing only at the
  /// end or when it cannot read on. Then `failure` says why.
  pub fn next_part(&mut self, bytes: usize) -> Vec<Entry> {
    let (mut entries, mut length) = (Vec::new(), 0);
    let Some(reader) = &mut self.reader else {
      return entries;
    };
    while length < bytes || entries.is_empty() {
      match read_line(reader) {
        // One without an end is on its way into the file.
        Ok(line) if !line.ends_with('\n') => break,
        Ok(line) => {
          length += line.len();
          entries.extend(parse(&line));
        }
        Err(error) => {
          self.failure = Some(error);
          self.reader = None;
          break;
        }
      }
    }
    entries
  }
}

/// What `inventory.json` holds.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct State {
  baseline: Baseline,
  look: Option<Look>,
  /// The number of the newest entry.
  number: u64,
  /// When the agent last looked before somebody turned that off.
  off_since: Option<i64>,
  /// The newest entries, which the log may not have yet.
  pending: Vec<Entry>,
  /// What the names of all entries from this folder start with.
  series: String,
}

impl State {
  fn new() -> Result<Self, Error> {
    Ok(Self {
      series: format!("a{}", mako_model::random_digits()?),
      ..Self::default()
    })
  }

  fn name(&self, number: u64) -> String {
    format!("{}-{number}", self.series)
  }

  /// The entries that come after the last one of the log.
  fn unwritten_after(&self, last: Option<&str>) -> Vec<Entry> {
    let written = self.pending.iter().position(|entry| Some(entry.id().as_str()) == last);
    self.pending[written.map_or(0, |at| at + 1)..].to_vec()
  }
}

/// Makes sure that this user owns the log and that nobody else can open it.
fn keep_private(path: &Path) -> std::io::Result<()> {
  let rights = rights::read(path)?;
  if !rights.is_own {
    let text = format!("{} belongs to another user", path.display());
    return Err(std::io::Error::new(ErrorKind::PermissionDenied, text));
  }
  if rights.is_read_by_others || rights.is_written_by_others {
    rights::make_private(path)?;
    eprintln!("mako-agent: others could open {}, and now they cannot", path.display());
  }
  Ok(())
}

/// Keeps other agents out of the log. A file system with no locks lets this one go on.
fn lock(path: &Path) -> Result<Option<File>, Error> {
  let file = match rights::create_file(path) {
    Err(error) if error.kind() == ErrorKind::AlreadyExists => OpenOptions::new().read(true).write(true).open(path)?,
    file => file?,
  };
  match file.try_lock() {
    Ok(()) => Ok(Some(file)),
    Err(TryLockError::WouldBlock) => {
      let text = "another agent uses the change log";
      Err(std::io::Error::new(ErrorKind::ResourceBusy, text).into())
    }
    Err(TryLockError::Error(_)) => Ok(None),
  }
}

fn parse(line: &str) -> Option<Entry> {
  serde_json::from_str(line)
    .inspect_err(|error| eprintln!("mako-agent: passing over a damaged line of the change log: {error}"))
    .ok()
}

/// The next line, or nothing at the end. A damaged one can hold bytes that are no text, and must not end the reading.
fn read_line(reader: &mut impl BufRead) -> std::io::Result<String> {
  let mut line = Vec::new();
  reader.read_until(b'\n', &mut line)?;
  Ok(String::from_utf8(line).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
}

fn read_state(path: &Path) -> Result<Option<State>, Error> {
  let mut file = match File::open(path) {
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
    file => file?,
  };
  let mut text = Vec::new();
  file.read_to_end(&mut text)?;
  let mut state: State = match serde_json::from_slice(&text) {
    Ok(state) => state,
    Err(error) => {
      eprintln!(
        "mako-agent: starting the change log anew, since {} is damaged: {error}",
        path.display()
      );
      return Ok(None);
    }
  };
  let modified = file.metadata()?.modified()?.duration_since(SystemTime::UNIX_EPOCH);
  let modified = modified.map_or(0, |time| time.as_millis() as i64);
  if let Some(look) = &state.look
    && look.at() < modified
    && modified <= mako_model::now()
    && state.baseline.is_settled()
  {
    // The same look, some hours later.
    let look = look.clone().with_at(modified);
    state.baseline = state.baseline.compare(&look).0;
    state.look = Some(look);
  }
  Ok(Some(state))
}

/// Cuts off half a line that a power cut left at the end, and gives the name of the last entry.
fn repair(path: &Path) -> Result<Option<String>, Error> {
  match keep_private(path) {
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
    result => result?,
  }
  let file = OpenOptions::new().read(true).write(true).open(path)?;
  let mut reader = BufReader::new(&file);
  let (mut whole, mut last, mut line) = (0, Vec::new(), Vec::new());
  loop {
    line.clear();
    let length = reader.read_until(b'\n', &mut line)?;
    if length == 0 {
      break;
    }
    if line.last() != Some(&b'\n') || (length > 1 && line.starts_with(&[0])) {
      file.set_len(whole)?;
      break;
    }
    whole += length as u64;
    std::mem::swap(&mut last, &mut line);
  }
  Ok(
    std::str::from_utf8(&last)
      .ok()
      .filter(|line| !line.is_empty())
      .and_then(parse)
      .map(|entry| entry.id().clone()),
  )
}

#[cfg(test)]
mod tests {
  use mako_model::{Package, Part, Port, Protocol, Reach, Sign, Source};

  use super::*;

  const HOUR: i64 = 3_600_000;

  fn all(folder: &Path) -> Vec<Entry> {
    ChangeLog::entries(folder, None).unwrap().next_part(usize::MAX)
  }

  /// A host with this version of one program.
  fn host(version: &str) -> Inventory {
    let package = Package::new("nginx", Some(version.into()), Some(true));
    Inventory::default().with_software(vec![Source::new("apt", Part::Read(vec![package]))])
  }

  fn numbers(entries: &[Entry]) -> Vec<&str> {
    entries
      .iter()
      .map(|entry| entry.id().rsplit('-').next().unwrap())
      .collect()
  }

  mod change_log {
    use super::*;

    mod open {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_other_names_in_a_new_folder_and_lets_one_agent_in() {
        let folders = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let logs = folders.each_ref().map(|folder| {
          let mut log = ChangeLog::open(folder.path()).unwrap();
          log.push(HOUR, host("1")).unwrap();
          log
        });
        assert_ne!(all(folders[0].path())[0].id(), all(folders[1].path())[0].id());
        assert!(ChangeLog::open(folders[0].path()).is_err());
        drop(logs);
        assert!(ChangeLog::open(folders[0].path()).is_ok());
      }

      #[test]
      fn it_goes_on_after_a_restart_between_two_looks() {
        let folder = tempfile::tempdir().unwrap();
        ChangeLog::open(folder.path()).unwrap().push(HOUR, host("1")).unwrap();
        let mut log = ChangeLog::open(folder.path()).unwrap();
        assert!(!log.is_due(2 * HOUR - 1) && log.is_due(2 * HOUR));
        log.push(2 * HOUR, host("2")).unwrap();
        let entries = all(folder.path());
        assert_eq!(numbers(&entries), ["1", "2"]);
        assert_eq!((entries[1].from(), entries[1].to()), (HOUR, 2 * HOUR));
        assert_eq!(entries[1].lines()[0].text(), "Updated nginx 1 → 2 (apt)");
      }

      #[test]
      fn it_keeps_the_time_of_a_look_that_found_nothing_new() {
        let folder = tempfile::tempdir().unwrap();
        let mut log = ChangeLog::open(folder.path()).unwrap();
        log.push(HOUR, host("1")).unwrap();
        let before = std::fs::read(folder.path().join(STATE)).unwrap();
        log.push(2 * HOUR, host("1")).unwrap();
        assert_eq!(std::fs::read(folder.path().join(STATE)).unwrap(), before);
        drop(log);
        let mut log = ChangeLog::open(folder.path()).unwrap();
        assert_eq!(log.look().unwrap().at(), 2 * HOUR);
        log.push(3 * HOUR, host("2")).unwrap();
        assert_eq!(all(folder.path())[1].from(), 2 * HOUR);
      }

      #[test]
      fn it_keeps_what_a_port_waits_for() {
        let folder = tempfile::tempdir().unwrap();
        let open = |ports: &[u16]| {
          let ports = ports.iter().map(|number| Port::new(*number, Protocol::Tcp, Reach::Any));
          host("1").with_ports(Part::Read(ports.collect()))
        };
        for (at, ports) in [(1, &[22][..]), (2, &[22, 80]), (3, &[22, 80]), (4, &[22, 80])] {
          let mut log = ChangeLog::open(folder.path()).unwrap();
          log.push(at * HOUR, open(ports)).unwrap();
        }
        let entries = all(folder.path());
        assert_eq!(numbers(&entries), ["1", "2"]);
        assert_eq!((entries[1].from(), entries[1].to()), (HOUR, 2 * HOUR));
        assert_eq!(entries[1].lines()[0].text(), "Port opened: 80/tcp, program not known");
      }

      #[test]
      fn it_makes_a_log_private_that_others_can_open() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(LOG);
        let is_private = || {
          let rights = rights::read(&path).unwrap();
          !rights.is_read_by_others && !rights.is_written_by_others
        };
        ChangeLog::open(folder.path()).unwrap().push(HOUR, host("1")).unwrap();
        rights::share(&path, "rw");
        assert!(!is_private());
        let mut log = ChangeLog::open(folder.path()).unwrap();
        assert!(is_private());
        // The same happens to a log that somebody opens up while the agent runs.
        rights::share(&path, "r");
        log.push(2 * HOUR, host("2")).unwrap();
        assert!(is_private());
        assert_eq!(numbers(&all(folder.path())), ["1", "2"]);
      }

      #[test]
      fn it_neither_loses_nor_doubles_an_entry_when_the_agent_stops_in_between() {
        let folder = tempfile::tempdir().unwrap();
        let mut log = ChangeLog::open(folder.path()).unwrap();
        log.push(HOUR, host("1")).unwrap();
        let before = std::fs::read(folder.path().join(LOG)).unwrap();
        log.push(2 * HOUR, host("2")).unwrap();
        drop(log);
        let after = std::fs::read(folder.path().join(LOG)).unwrap();
        // It stopped before the entry was in the log, half way through it, and right behind it.
        for half in [&before[..], &after[..before.len() + 9], &after[..]] {
          std::fs::write(folder.path().join(LOG), half).unwrap();
          let mut log = ChangeLog::open(folder.path()).unwrap();
          assert_eq!(std::fs::read(folder.path().join(LOG)).unwrap(), after);
          log.push(3 * HOUR, host("2")).unwrap();
          assert_eq!(numbers(&all(folder.path())), ["1", "2"]);
        }
      }

      #[test]
      fn it_starts_anew_when_the_last_look_is_damaged_and_keeps_the_log() {
        let folder = tempfile::tempdir().unwrap();
        ChangeLog::open(folder.path()).unwrap().push(HOUR, host("1")).unwrap();
        std::fs::write(folder.path().join(STATE), "{\"look\":").unwrap();
        let mut log = ChangeLog::open(folder.path()).unwrap();
        log.push(2 * HOUR, host("2")).unwrap();
        let entries = all(folder.path());
        assert!(entries.iter().all(|entry| *entry.kind() == EntryKind::Started));
        assert_eq!(entries.len(), 2);
      }
    }

    mod push {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_finds_the_same_change_again_when_it_could_not_save() {
        let folder = tempfile::tempdir().unwrap();
        let mut log = ChangeLog::open(folder.path()).unwrap();
        log.push(HOUR, host("1")).unwrap();
        // Nothing can take the place of a folder that is not empty.
        std::fs::rename(folder.path().join(STATE), folder.path().join("aside")).unwrap();
        std::fs::create_dir_all(folder.path().join(STATE).join("x")).unwrap();
        assert!(log.push(2 * HOUR, host("2")).is_err());
        assert_eq!(all(folder.path()).len(), 1);
        assert!(log.is_due(2 * HOUR));
        std::fs::remove_dir_all(folder.path().join(STATE)).unwrap();
        log.push(3 * HOUR, host("2")).unwrap();
        let entries = all(folder.path());
        assert_eq!((entries[1].from(), entries[1].to()), (HOUR, 3 * HOUR));
      }

      #[cfg(unix)]
      #[test]
      fn it_lets_nobody_else_read_the_files() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        ChangeLog::open(folder.path()).unwrap().push(HOUR, host("1")).unwrap();
        for name in [LOG, STATE] {
          let mode = std::fs::metadata(folder.path().join(name))
            .unwrap()
            .permissions()
            .mode();
          assert_eq!(mode & 0o777, 0o600, "{name}");
        }
      }

      #[test]
      fn it_writes_the_entries_later_when_the_log_cannot_be_written() {
        let folder = tempfile::tempdir().unwrap();
        let mut log = ChangeLog::open(folder.path()).unwrap();
        std::fs::create_dir(folder.path().join(LOG)).unwrap();
        assert!(log.push(HOUR, host("1")).is_err());
        std::fs::remove_dir(folder.path().join(LOG)).unwrap();
        log.push(2 * HOUR, host("1")).unwrap();
        assert_eq!(numbers(&all(folder.path())), ["1"]);
      }
    }

    mod turn_off {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_forgets_the_look_and_never_tells_what_changed_meanwhile() {
        let folder = tempfile::tempdir().unwrap();
        ChangeLog::turn_off(folder.path()).unwrap();
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
        ChangeLog::open(folder.path()).unwrap().push(HOUR, host("1")).unwrap();
        for _ in 0..2 {
          ChangeLog::turn_off(folder.path()).unwrap();
          assert!(
            !std::fs::read_to_string(folder.path().join(STATE))
              .unwrap()
              .contains("nginx")
          );
        }
        let mut log = ChangeLog::open(folder.path()).unwrap();
        assert!(log.is_due(HOUR));
        log.push(9 * HOUR, host("2")).unwrap();
        log.push(10 * HOUR, host("3")).unwrap();
        let entries = all(folder.path());
        assert_eq!(numbers(&entries), ["1", "2", "3"]);
        assert_eq!(entries[1].kind(), &EntryKind::Off);
        assert_eq!((entries[1].from(), entries[1].to()), (HOUR, 9 * HOUR));
        assert_eq!(entries[2].lines()[0].text(), "Updated nginx 2 → 3 (apt)");
      }
    }
  }

  mod entries {
    use super::*;

    mod next_part {
      use pretty_assertions::assert_eq;

      use super::*;

      /// A disk that breaks.
      struct Broken;

      impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
          Err(ErrorKind::PermissionDenied.into())
        }
      }

      #[test]
      fn it_gives_100_000_changes_in_parts_from_any_place() {
        let folder = tempfile::tempdir().unwrap();
        let lines: String = (1..=100_000)
          .map(|number| {
            let line = mako_model::Line::new(Sign::Changed, "Updated nginx 1.26.2 → 1.26.3 (apt)");
            let entry = Entry::new(EntryKind::Changes, number, number + 1);
            let entry = entry.with_id(format!("a1-{number}")).with_lines(vec![line]);
            serde_json::to_string(&entry).unwrap() + "\n"
          })
          .collect();
        std::fs::write(folder.path().join(LOG), lines).unwrap();
        let mut entries = ChangeLog::entries(folder.path(), None).unwrap();
        let mut count = 0;
        loop {
          let part = entries.next_part(100_000);
          assert!(part.len() < 1000);
          if part.is_empty() {
            break;
          }
          count += part.len();
        }
        assert_eq!(count, 100_000);
        let mut entries = ChangeLog::entries(folder.path(), Some("a1-9999")).unwrap();
        assert_eq!(entries.next_part(1)[0].id(), "a1-10000");
        let mut entries = ChangeLog::entries(folder.path(), Some("a1-100000")).unwrap();
        assert!(entries.next_part(1).is_empty());
        let mut entries = ChangeLog::entries(folder.path(), Some("a2-5")).unwrap();
        assert_eq!(entries.next_part(1)[0].id(), "a1-1");
        assert!(ChangeLog::open(folder.path()).is_ok());
      }

      #[test]
      fn it_gives_what_came_before_a_failure_and_says_why_it_ends() {
        let entry = Entry::new(EntryKind::Changes, 1, 2).with_id("a1-1".into());
        let text = serde_json::to_string(&entry).unwrap() + "\n";
        let reader = BufReader::new(std::io::Cursor::new(text).chain(Broken));
        let mut entries = Entries {
          failure: None,
          reader: Some(Box::new(reader)),
        };
        assert_eq!(numbers(&entries.next_part(usize::MAX)), ["1"]);
        assert_eq!(
          entries.failure.take().map(|error| error.kind()),
          Some(ErrorKind::PermissionDenied)
        );
        assert!(entries.next_part(1).is_empty() && entries.failure.is_none());
      }

      #[test]
      fn it_goes_on_behind_more_damage_than_one_part_can_hold() {
        let folder = tempfile::tempdir().unwrap();
        let line = |number| {
          let entry = Entry::new(EntryKind::Changes, 1, 2).with_id(format!("a1-{number}"));
          serde_json::to_string(&entry).unwrap() + "\n"
        };
        let damage = [b"\xff\xfe\n", &[&[b'x'; 1023][..], b"\n"].concat().repeat(300)[..]].concat();
        std::fs::write(
          folder.path().join(LOG),
          [line(1).as_bytes(), &damage, line(2).as_bytes()].concat(),
        )
        .unwrap();
        let mut entries = ChangeLog::entries(folder.path(), Some("a1-1")).unwrap();
        assert_eq!(numbers(&entries.next_part(256 * 1024)), ["2"]);
        assert!(entries.next_part(1).is_empty());
        let mut entries = ChangeLog::entries(folder.path(), Some("a1-2")).unwrap();
        assert!(entries.next_part(1).is_empty());
      }
    }
  }

  mod keep_private {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_refuses_what_another_user_owns() {
      #[cfg(unix)]
      let folder = "/".to_owned();
      #[cfg(windows)]
      let folder = std::env::var("SystemRoot").unwrap();
      #[cfg(unix)]
      if rustix::process::geteuid().is_root() {
        return;
      }
      let error = keep_private(folder.as_ref()).unwrap_err();
      assert_eq!(error.kind(), ErrorKind::PermissionDenied);
      assert!(error.to_string().contains("belongs to another user"), "{error}");
    }
  }
}
