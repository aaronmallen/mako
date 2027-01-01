//! `log.md`, where Mako adds what changed and people write why. `lab-log.md` has the same form.
//!
//! Every byte that is not a new entry of Mako stays as it is. So this takes the text apart into pieces that together
//! are the whole file, and puts new ones between them.

use std::{
  cmp::Reverse,
  collections::{BTreeMap, HashMap},
  fmt::Write,
  io::BufRead,
};

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use mako_model::{Entry, EntryKind, Line};

use crate::{Problem, file::LARGEST, page};

pub const COMMENT: &str = "<!-- mako ";
/// The longest time between two looks that is still an hour, since a look can start late.
const HOUR_MS: i64 = 65 * 60 * 1000;
/// How the heading of a mark about parts ends.
pub const KNOWN: &str = " known from here";
pub const NAME: &str = "log.md";
pub const OFF: &str = "Docs were turned off";
/// The longest time between two looks that needs no reason.
const SHORT_MS: i64 = 90 * 60 * 1000;
pub const STARTED: &str = "The log starts here";
/// The only words above the first day.
pub const TIMES: &str = "All times are in UTC.";
pub const TITLE: &str = "# Change log of ";
const VERSION: u32 = 1;

#[derive(Clone, Debug)]
struct Day<'a> {
  date: Date,
  /// Each entry that a look gave, with all that people wrote below it.
  entries: Vec<Found<'a>>,
  /// The heading, and all before the first of those entries.
  text: &'a str,
}

/// An entry of Mako as the file has it.
#[derive(Clone, Debug)]
struct Found<'a> {
  from: i64,
  id: Id<'a>,
  text: &'a str,
  to: i64,
}

impl<'a> Found<'a> {
  /// The lines about changes, with their marks. What people wrote below them does not count.
  fn lines(&self) -> impl Iterator<Item = &'a str> + use<'a> {
    let own = page::own_part(self.text);
    own.lines().filter_map(|line| line.trim_end().strip_prefix("- "))
  }
}

/// What a piece of the file starts with.
enum Head<'a> {
  Day(Date),
  Found(Found<'a>),
  Start,
}

/// The name of an entry that a look gave: a series and a number.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Id<'a> {
  pub number: u64,
  pub series: &'a str,
}

impl<'a> Id<'a> {
  /// Refuses a name that would break the comment it goes into.
  pub fn parse(text: &'a str) -> Option<Self> {
    let (series, number) = text.rsplit_once('-')?;
    let is_plain = series.len() <= 40 && series.chars().all(|character| character.is_ascii_alphanumeric());
    let starts_right = series.starts_with(['a', 'm']);
    let number = number.parse().ok()?;
    (is_plain && starts_right).then_some(Self {
      number,
      series,
    })
  }
}

/// The place of an entry in its day.
#[derive(Debug, Default)]
struct Key {
  number: u64,
  series: String,
  /// In seconds, as the file has it.
  to: i64,
}

impl Key {
  fn is_newer_than(&self, id: &Id, to: i64) -> bool {
    let to = to / 1000;
    self.to > to || (self.to == to && self.series == id.series && self.number > id.number)
  }
}

/// The changes that the log has, to find those that two Makos saw.
struct Known {
  /// Who found each line, and between which looks each time.
  lines: HashMap<String, BTreeMap<String, Vec<(i64, i64)>>>,
  /// The parts that a mark says are known, and when.
  marks: Vec<(String, String, i64)>,
  /// The time of the first entry.
  oldest: i64,
}

impl Known {
  fn of(log: &Log) -> Self {
    let mut known = Self {
      lines: HashMap::new(),
      marks: Vec::new(),
      oldest: i64::MAX,
    };
    for entry in log.days.iter().flat_map(|day| &day.entries) {
      known.oldest = known.oldest.min(entry.to);
      let heading = entry.text.lines().next().unwrap_or_default();
      if heading.ends_with(KNOWN) {
        known.marks.push((heading.into(), entry.id.series.into(), entry.to));
      }
      for line in entry.lines() {
        let places = known.lines.entry(line.to_owned()).or_default();
        let own = places.entry(entry.id.series.to_owned()).or_default();
        own.push((entry.from, entry.to));
      }
    }
    known
  }

  /// The entry with only what is new, or nothing when the log says all of it.
  fn without(&mut self, entry: &Entry, series: &str) -> Option<Entry> {
    match entry.kind() {
      EntryKind::Changes => {}
      EntryKind::Known(_) => {
        let heading = format!("### {}", heading(entry, true));
        let is_known = self
          .marks
          .iter()
          .any(|(known, by, at)| *known == heading && by != series && *at <= entry.to());
        if is_known {
          return None;
        }
        self.marks.push((heading, series.into(), entry.to()));
      }
      EntryKind::Off => {}
      // Another Mako, or the agent before this one, knows more than nothing.
      EntryKind::Started if self.oldest < entry.to() => return None,
      EntryKind::Started => {}
    }
    self.oldest = self.oldest.min(entry.to());
    let mut keep = |lines: &[Line]| {
      let mut kept = Vec::new();
      for line in lines {
        let places = self.lines.entry(change(line)).or_default();
        let mut others = places
          .iter()
          .filter(|(by, _)| *by != series)
          .flat_map(|(_, times)| times);
        if !others.any(|(from, to)| *from < entry.to() && entry.from() < *to) {
          let own = places.entry(series.to_owned()).or_default();
          own.push((entry.from(), entry.to()));
          kept.push(line.clone());
        }
      }
      kept
    };
    let (lines, others) = (keep(entry.lines()), keep(entry.others()));
    let is_empty = lines.is_empty() && others.is_empty() && entry.kind() == &EntryKind::Changes;
    (!is_empty).then(|| entry.clone().with_lines(lines).with_others(others))
  }
}

/// The whole file, taken apart.
#[derive(Clone, Debug)]
pub struct Log<'a> {
  days: Vec<Day<'a>>,
  /// Whether its lines end as on Windows.
  is_windows: bool,
  /// All before the first day.
  start: &'a str,
}

impl<'a> Log<'a> {
  pub fn parse(text: &'a str) -> Result<Self, Problem> {
    check(text.as_bytes())?;
    let mut log = Self {
      days: Vec::new(),
      is_windows: text.contains("\r\n"),
      start: "",
    };
    let (mut head, mut piece, mut offset) = (Head::Start, 0, 0);
    for line in text.split_inclusive('\n') {
      let next = offset + line.len();
      let new = if line.starts_with("## ") {
        date(line).map(Head::Day)
      } else if line.starts_with("### ") {
        // The comment is the first line under the heading that says anything.
        let below = text[next..].lines().find(|line| !line.trim().is_empty());
        below.and_then(found).map(Head::Found)
      } else {
        None
      };
      if let Some(new) = new {
        log.push(std::mem::replace(&mut head, new), &text[piece..offset]);
        piece = offset;
      }
      offset = next;
    }
    log.push(head, &text[piece..]);
    Ok(log)
  }

  /// The number of the newest entry of each series that this log has had, also when somebody deleted it.
  pub fn has(&self) -> BTreeMap<String, u64> {
    let mut has = BTreeMap::new();
    let entries = self.days.iter().flat_map(|day| &day.entries);
    let entries = entries.map(|entry| (entry.id.series, entry.id.number));
    for (series, number) in entries.chain(self.start.lines().filter_map(mark)) {
      let last = has.entry(series.to_owned()).or_default();
      *last = number.max(*last);
    }
    has
  }

  /// Puts entries in their places. It leaves out those that were in the log before, and each change that another Mako
  /// found at the same time. It returns the whole file.
  pub fn with(&self, entries: &[Entry]) -> String {
    let mut has = self.has();
    let mut known = Known::of(self);
    let mut new: BTreeMap<Reverse<Date>, Vec<(Key, String)>> = BTreeMap::new();
    for entry in entries {
      let Some(id) = Id::parse(entry.id()) else {
        continue;
      };
      let last = has.entry(id.series.to_owned()).or_default();
      if id.number <= *last {
        continue;
      }
      *last = id.number;
      let Some(entry) = known.without(entry, id.series) else {
        continue;
      };
      let key = Key {
        number: id.number,
        series: id.series.to_owned(),
        to: entry.to() / 1000,
      };
      new
        .entry(Reverse(day(entry.to())))
        .or_default()
        .push((key, text(&entry, id)));
    }
    if has == self.has() {
      return self.text();
    }
    let mut out = Out::new(self.is_windows);
    out.keep(&self.start_with(&has));
    let mut days = new.into_iter().peekable();
    for (at, day) in self.days.iter().enumerate() {
      while let Some((date, entries)) = days.next_if(|(date, _)| date.0 > day.date && !self.has_day(at, date.0)) {
        out.day(date.0, entries);
      }
      out.keep(day.text);
      let is_first = || self.days[..at].iter().all(|before| before.date != day.date);
      let mut entries = days
        .next_if(|(date, _)| date.0 == day.date && is_first())
        .map(|(_, entries)| sorted(entries));
      for entry in &day.entries {
        if let Some(entries) = &mut entries {
          while entries
            .last()
            .is_some_and(|(key, _)| key.is_newer_than(&entry.id, entry.to))
          {
            out.add(&entries.pop().unwrap_or_default().1);
          }
        }
        out.keep(entry.text);
      }
      for (_, text) in entries.into_iter().flatten().rev() {
        out.add(&text);
      }
    }
    for (date, entries) in days {
      out.day(date.0, entries);
    }
    out.finish()
  }

  /// Whether a later part of the file has this day, for a file that is not in order.
  fn has_day(&self, from: usize, date: Date) -> bool {
    self.days[from..].iter().any(|day| day.date == date)
  }

  fn push(&mut self, head: Head<'a>, text: &'a str) {
    match head {
      Head::Day(date) => self.days.push(Day {
        date,
        entries: Vec::new(),
        text,
      }),
      Head::Found(mut entry) => {
        entry.text = text;
        match self.days.last_mut() {
          Some(day) => day.entries.push(entry),
          // Somebody took the heading of its day away.
          None => self.days.push(Day {
            date: day(entry.to),
            entries: vec![entry],
            text: "",
          }),
        }
      }
      Head::Start => self.start = text,
    }
  }

  /// The start of the file with these marks.
  fn start_with(&self, has: &BTreeMap<String, u64>) -> String {
    let mut left = has.clone();
    let mut lines: Vec<String> = Vec::new();
    let mut last = 0;
    for line in self.start.split_inclusive('\n') {
      let mut line = line.to_owned();
      if let Some((series, _)) = mark(&line) {
        if let Some(number) = left.remove(series) {
          let ending = line.len() - line.trim_end().len();
          line = format!("{}{}", marked(series, number), &line[line.len() - ending..]);
        }
        last = lines.len() + 1;
      } else if line.trim_start().starts_with("<!-- mako log ") {
        last = lines.len() + 1;
      }
      lines.push(line);
    }
    let ending = if self.is_windows { "\r\n" } else { "\n" };
    let new = left
      .iter()
      .map(|(series, number)| format!("{}{ending}", marked(series, *number)));
    if let Some(before) = last.checked_sub(1).and_then(|at| lines.get_mut(at))
      && !before.ends_with('\n')
    {
      before.push_str(ending);
    }
    lines.splice(last..last, new);
    lines.concat()
  }

  /// The file as it is.
  fn text(&self) -> String {
    let days = self.days.iter().flat_map(|day| {
      let entries = day.entries.iter().map(|entry| entry.text);
      std::iter::once(day.text).chain(entries)
    });
    std::iter::once(self.start).chain(days).collect()
  }
}

/// The file that is written, piece by piece.
struct Out {
  /// Whether the last piece is a new one.
  is_new: bool,
  is_windows: bool,
  text: String,
}

impl Out {
  const fn new(is_windows: bool) -> Self {
    Self {
      is_new: false,
      is_windows,
      text: String::new(),
    }
  }

  /// Adds a piece of Mako, after an empty line.
  fn add(&mut self, text: &str) {
    let ending = if self.is_windows { "\r\n" } else { "\n" };
    if !self.text.is_empty() && !self.text.ends_with('\n') {
      self.text.push_str(ending);
    }
    if !self.text.is_empty() && !self.text.ends_with("\n\n") && !self.text.ends_with("\n\r\n") {
      self.text.push_str(ending);
    }
    self.text.push_str(&if self.is_windows {
      text.replace('\n', "\r\n")
    } else {
      text.to_owned()
    });
    self.is_new = true;
  }

  fn day(&mut self, date: Date, entries: Vec<(Key, String)>) {
    self.add(&format!("## {date}\n\n"));
    for (_, text) in sorted(entries).into_iter().rev() {
      self.add(&text);
    }
  }

  fn finish(mut self) -> String {
    if self.is_new {
      let ending = if self.is_windows { "\r\n" } else { "\n" };
      let length = self.text.trim_end().len();
      self.text.truncate(length);
      self.text.push_str(ending);
    }
    self.text
  }

  fn keep(&mut self, text: &str) {
    if !text.is_empty() {
      self.text.push_str(text);
      self.is_new = false;
    }
  }
}

/// Refuses what is no log, and the log of a newer Mako. This reads no further than the comment that tells, which stands
/// above the first day and the first entry.
pub fn check(log: impl BufRead) -> Result<(), Problem> {
  let mut is_below_heading = false;
  for line in log.take(LARGEST).lines() {
    let line = line?;
    let words = line.trim();
    if words.is_empty() {
      continue;
    }
    if date(&line).is_some() || (is_below_heading && found(words).is_some()) {
      break;
    }
    if let Some(version) = version(words) {
      return if version > VERSION { Err(Problem::Newer) } else { Ok(()) };
    }
    is_below_heading = line.starts_with("### ");
  }
  Err(Problem::Broken(NAME.into()))
}

/// The day that a line is the heading of.
pub fn date(line: &str) -> Option<Date> {
  Date::strptime("%Y-%m-%d", line.strip_prefix("## ")?.trim()).ok()
}

pub fn day(at: i64) -> Date {
  TimeZone::UTC.to_datetime(time(at)).date()
}

/// A log with nothing in it, of a host or of the lab.
pub fn empty(name: &str) -> String {
  format!("{TITLE}{name}\n\n<!-- mako log {VERSION} -->\n\n{TIMES}\n")
}

/// The name of an entry and its two times, in a mark that starts with these words.
pub fn marked_entry<'a>(line: &'a str, start: &str) -> Option<(&'a str, i64, i64)> {
  let mut words = line.strip_prefix(start)?.strip_suffix("-->")?.split_whitespace();
  let id = words.next()?;
  Id::parse(id)?;
  let mut time = || Some(words.next()?.parse::<Timestamp>().ok()?.as_millisecond());
  Some((id, time()?, time()?))
}

/// The file with another name of the host at its top, unless a person changed that line.
pub fn renamed(text: &str, host: &str) -> String {
  match text.split_once('\n') {
    Some((first, rest)) if first.trim_start_matches('\u{feff}').starts_with(TITLE) => {
      let ending = if first.ends_with('\r') { "\r\n" } else { "\n" };
      format!("{TITLE}{host}{ending}{rest}")
    }
    _ => text.into(),
  }
}

/// A time in a mark.
pub fn stamp(at: i64) -> String {
  time(at).strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// A log with these entries, as Mako would write it.
pub fn written(entries: &[Entry]) -> String {
  let start = empty("an agent");
  let log = Log {
    days: Vec::new(),
    is_windows: false,
    start: &start,
  };
  log.with(entries)
}

/// One change as it stands in the file, after the dash.
fn change(line: &Line) -> String {
  format!("`{}` {}", line.sign(), line.text().replace(char::is_control, " "))
}

/// The comment that names an entry.
fn found(line: &str) -> Option<Found<'_>> {
  let (id, from, to) = marked_entry(line.trim(), COMMENT)?;
  Some(Found {
    from,
    id: Id::parse(id)?,
    text: "",
    to,
  })
}

fn heading(entry: &Entry, is_agent: bool) -> String {
  let (from, to) = (time(entry.from()), time(entry.to()));
  match entry.kind() {
    EntryKind::Changes if is_agent && entry.to().saturating_sub(entry.from()) <= HOUR_MS => {
      format!("In the hour before {}", to.strftime("%H:%M"))
    }
    EntryKind::Changes if day(entry.from()) == day(entry.to()) => {
      format!("Between {} and {}", from.strftime("%H:%M"), to.strftime("%H:%M"))
    }
    EntryKind::Changes => format!(
      "Between {} and {}",
      from.strftime("%Y-%m-%d %H:%M"),
      to.strftime("%Y-%m-%d %H:%M")
    ),
    EntryKind::Known(parts) => format!("{} are{KNOWN}", list(parts)),
    EntryKind::Off => OFF.into(),
    EntryKind::Started => STARTED.into(),
  }
}

fn list(parts: &[String]) -> String {
  let parts: Vec<String> = parts.iter().map(|part| part.replace(char::is_control, " ")).collect();
  match parts.split_last() {
    Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
    Some((last, _)) => last.clone(),
    None => "More parts".into(),
  }
}

/// The series and the number in a mark that says how far a series was written.
fn mark(line: &str) -> Option<(&str, u64)> {
  let mut words = line
    .trim()
    .strip_prefix("<!-- mako has ")?
    .strip_suffix("-->")?
    .split_whitespace();
  Some((words.next()?, words.next()?.parse().ok()?))
}

fn marked(series: &str, number: u64) -> String {
  format!("<!-- mako has {series} {number} -->")
}

/// Sorts entries with the oldest first, so that the newest is the next to pop.
fn sorted(mut entries: Vec<(Key, String)>) -> Vec<(Key, String)> {
  entries.sort_by(|(left, _), (right, _)| {
    (left.to, &left.series, left.number).cmp(&(right.to, &right.series, right.number))
  });
  entries
}

/// An entry as the file has it, with an empty line at its end.
fn text(entry: &Entry, id: Id) -> String {
  let is_agent = id.series.starts_with('a');
  let (from, to) = (time(entry.from()), time(entry.to()));
  let mut text = format!(
    "### {}\n\n{COMMENT}{}-{} {} {} -->\n\n",
    heading(entry, is_agent),
    id.series,
    id.number,
    stamp(entry.from()),
    stamp(entry.to())
  );
  let paragraph = match entry.kind() {
    EntryKind::Changes if entry.to().saturating_sub(entry.from()) <= SHORT_MS => String::new(),
    EntryKind::Changes => {
      let who = if is_agent {
        "The agent was off"
      } else {
        "Mako was closed"
      };
      format!("{who}, so the time is not known closer.\n\n")
    }
    EntryKind::Known(parts) => format!(
      "{} are known from {}. Those that were there then are not listed as new.\n\n",
      list(parts),
      to.strftime("%Y-%m-%d at %H:%M")
    ),
    EntryKind::Off => format!(
      "Docs were turned off on this host from {} to {}. The log starts anew on {}. What changed\nmeanwhile is not listed.\n\n",
      from.strftime("%Y-%m-%d"),
      to.strftime("%Y-%m-%d"),
      to.strftime("%Y-%m-%d at %H:%M")
    ),
    EntryKind::Started => format!(
      "The log starts here, on {}. Nothing before it is known.\n\n",
      to.strftime("%Y-%m-%d at %H:%M")
    ),
  };
  text.push_str(&paragraph);
  let mut add = |lines: &[Line]| {
    for line in lines {
      let _ = writeln!(text, "- {}", change(line));
    }
    if !lines.is_empty() {
      text.push('\n');
    }
  };
  add(entry.lines());
  if !entry.others().is_empty() {
    let count = entry.others().len();
    let packages = if count == 1 { "package" } else { "packages" };
    let intro = if entry.lines().is_empty() {
      format!("{count} {packages} that nobody chose:")
    } else {
      format!("And {count} other {packages}:")
    };
    let _ = write!(text, "{intro}\n\n");
    for line in entry.others() {
      let _ = writeln!(text, "- {}", change(line));
    }
    text.push('\n');
  }
  text
}

/// A time of a host can be any number. One that no date fits is the start of 1970.
fn time(at: i64) -> Timestamp {
  Timestamp::from_millisecond(at).unwrap_or_default()
}

/// The version in the first comment of a log.
fn version(line: &str) -> Option<u32> {
  let words = line.strip_prefix("<!-- mako log ")?.strip_suffix("-->")?;
  words.trim().parse().ok()
}

#[cfg(test)]
pub mod tests {
  use mako_model::Sign;

  use super::*;
  use crate::{Change, ItemKind, Page, Place, page::change};

  const AGENT: &str = "a5e0c41d29ab7";
  const MAKO: &str = "m7b20f6c8d1e4";

  /// The log on the page about the docs folder.
  pub fn sample() -> &'static str {
    let page = include_str!("../../../docs/docs-folder.md");
    let start = page.find("### `media-box/log.md`").unwrap();
    let sample = page[start..].split("```").nth(1).unwrap();
    sample.strip_prefix("markdown\n").unwrap()
  }

  fn at(text: &str) -> i64 {
    text.parse::<Timestamp>().unwrap().as_millisecond()
  }

  /// Changes that one look found.
  fn changes(id: &str, from: &str, to: &str, lines: &[&str]) -> Entry {
    Entry::new(EntryKind::Changes, at(from), at(to))
      .with_id(id.into())
      .with_lines(lines.iter().map(|line| to_line(line)).collect())
  }

  /// The headings of a log, without their marks.
  fn headings(text: &str) -> Vec<&str> {
    let headings = text.lines().filter(|line| line.starts_with("##"));
    headings.map(|line| line.trim_start_matches('#').trim()).collect()
  }

  /// A change an hour long that ends at this hour of a day.
  fn hour(id: &str, day: u32, hour: u32, line: &str) -> Entry {
    let time = |hour| format!("2026-12-{day:02}T{hour:02}:00:00Z");
    changes(id, &time(hour - 1), &time(hour), &[line])
  }

  fn log(entries: &[Entry]) -> String {
    with(&empty("pi"), entries)
  }

  fn mark_of(id: &str, kind: EntryKind, time: &str) -> Entry {
    Entry::new(kind, at(time), at(time)).with_id(id.into())
  }

  fn to_line(line: &str) -> Line {
    let (sign, text) = line.split_once(' ').unwrap();
    let sign = match sign {
      "+" => Sign::Came,
      "~" => Sign::Changed,
      _ => Sign::Went,
    };
    Line::new(sign, text)
  }

  fn with(text: &str, entries: &[Entry]) -> String {
    Log::parse(text).unwrap().with(entries)
  }

  mod check {
    use std::io::{BufReader, Read};

    use pretty_assertions::assert_eq;

    use super::*;
    use crate::facts::tests::Rest;

    #[test]
    fn it_finds_the_version_only_above_the_first_day_and_entry() {
      let broken = Err(Problem::Broken("log.md".into()));
      let entry = "### Mine\n\n<!-- mako a1-1 2026-12-27T21:00:04Z 2026-12-27T22:00:04Z -->\n";
      for (above, expected) in [
        ("", Ok(())),
        ("\u{feff}# Mine\r\n## Plans\r\n### Loose\r\n\r\n", Ok(())),
        ("<!-- mako log x -->\n", Ok(())),
        ("## 2026-12-27\n", broken.clone()),
        (entry, broken.clone()),
      ] {
        let text = format!("{above}<!-- mako log 1 -->\n");
        assert_eq!(check(text.as_bytes()), expected, "{above}");
        assert_eq!(Log::parse(&text).map(|_| ()), expected, "{above}");
      }
      assert_eq!(check(&[][..]), broken);
    }

    #[test]
    fn it_reads_no_further_than_the_comment() {
      let log = empty("pi");
      for (text, expected) in [(log.replace("log 1", "log 2"), Err(Problem::Newer)), (log, Ok(()))] {
        let head: String = text.split_inclusive('\n').take(3).collect();
        assert_eq!(check(BufReader::new(head.as_bytes().chain(Rest))), expected);
      }
    }
  }

  mod log {
    use super::*;

    mod parse {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_refuses_what_is_no_log_or_a_newer_one() {
        let broken = Problem::Broken("log.md".into());
        assert_eq!(Log::parse("Mine").err(), Some(broken.clone()));
        assert_eq!(Log::parse("").err(), Some(broken));
        let newer = empty("pi").replace("mako log 1", "mako log 2");
        assert_eq!(Log::parse(&newer).err(), Some(Problem::Newer));
      }
    }

    mod with {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_nothing_that_a_person_deleted() {
        let entries: Vec<Entry> = (1..=3)
          .map(|number| hour(&format!("a1-{number}"), 5, number + 3, "+ x"))
          .collect();
        let full = log(&entries);
        let start = full.find("### In the hour before 05:00").unwrap();
        let end = full.find("### In the hour before 04:00").unwrap();
        let deleted = format!("{}{}", &full[..start], &full[end..]);
        assert_eq!(with(&deleted, &entries), deleted);
        // Without its mark, the highest number that is left counts.
        let unmarked = deleted.replace("<!-- mako has a1 3 -->\n", "");
        assert_eq!(with(&unmarked, &entries), unmarked);
        let more = with(&unmarked, &[hour("a1-4", 5, 7, "+ y")]);
        assert_eq!(more.matches("### ").count(), 3);
        assert!(more.contains("<!-- mako log 1 -->\n<!-- mako has a1 4 -->\n"), "{more}");
      }

      #[test]
      fn it_adds_nothing_twice_when_a_mark_is_behind() {
        let entries: Vec<Entry> = (11..=12)
          .map(|number| hour(&format!("a1-{number}"), 5, number, "+ x"))
          .collect();
        let merged = log(&entries).replace("mako has a1 12", "mako has a1 11");
        assert_eq!(Log::parse(&merged).unwrap().has(), [("a1".to_owned(), 12)].into());
        assert_eq!(with(&merged, &entries), merged);
        let more = with(&merged, &[hour("a1-13", 5, 13, "+ y")]);
        assert_eq!(more.matches("### ").count(), 3);
        assert!(more.contains("<!-- mako has a1 13 -->"), "{more}");
      }

      #[test]
      fn it_keeps_a_change_that_a_person_copied_below_an_entry() {
        let first = log(&[hour("m1-1", 5, 5, "+ y")]);
        for words in [
          "### You wrote\n\n<!-- mako you-8c1f03 -->\n\n- `+` x\n",
          "Mine\n\n- `+` x\n",
        ] {
          let text = format!("{first}\n{words}");
          let after = with(&text, &[hour("m2-1", 5, 5, "+ x")]);
          assert!(after.contains(words), "{after}");
          assert_eq!(after.matches("- `+` x\n").count(), 2, "{after}");
          // What Mako itself wrote still counts.
          let again = with(&after, &[hour("m3-1", 5, 5, "+ x")]);
          assert_eq!(again.matches("- `+` x\n").count(), 2, "{again}");
        }
      }

      #[test]
      fn it_keeps_every_byte_that_people_wrote() {
        for ending in ["\n", "\r\n"] {
          let words =
            "Mine\t \n# Big\n\n## Plans\n\n### You wrote\n\n<!-- mako you-1 -->\n\n* a  \n> <!-- mako a1-9 x -->";
          let text = format!(
            "\u{feff}{}{words}\n\n## 2026-12-05\nMorning\n\n{words}\n## 2026-12-03 \n\n### Loose\nNo end",
            log(&[hour("a1-1", 5, 5, "+ x"), hour("a1-2", 5, 6, "+ y")]).replace("05:00\n", "05:00 (mine)\n")
          )
          .replace('\n', ending);
          assert_eq!(with(&text, &[]), text);
          let new = [
            hour("a1-3", 4, 5, "+ on a new day"),
            hour("a1-4", 5, 7, "+ on top"),
            hour("a1-5", 3, 5, "+ below"),
            hour("a1-6", 1, 5, "+ at the end"),
          ];
          let after = with(&text, &new);
          let mut left = after.as_str();
          for line in text.split_inclusive('\n').filter(|line| !line.contains("mako has")) {
            let found = left
              .find(line)
              .unwrap_or_else(|| panic!("{line:?} is gone from {after}"));
            left = &left[found + line.len()..];
          }
          assert!(!after.replace(ending, "").contains(['\r', '\n']), "{after:?}");
          assert_eq!(with(&after, &new), after);
          assert_eq!(
            headings(&after),
            [
              "2026-12-05",
              "In the hour before 07:00",
              "In the hour before 06:00",
              "In the hour before 05:00 (mine)",
              "Plans",
              "You wrote",
              "2026-12-05",
              "Plans",
              "You wrote",
              "2026-12-04",
              "In the hour before 05:00",
              "2026-12-03",
              "Loose",
              "In the hour before 05:00",
              "2026-12-01",
              "In the hour before 05:00",
            ]
          );
        }
      }

      #[test]
      fn it_keeps_marks_and_text_of_a_host_on_their_line() {
        let line = "+ Installed x\n## 2026-12-24\n<!-- mako has a1 99 -->";
        let text = log(&[
          hour("a1-1", 5, 5, line),
          hour("evil -->-7", 5, 6, "+ y"),
          hour("you-8", 5, 6, "+ y"),
        ]);
        assert_eq!(headings(&text), ["2026-12-05", "In the hour before 05:00"]);
        assert_eq!(Log::parse(&text).unwrap().has(), [("a1".to_owned(), 1)].into());
      }

      #[test]
      fn it_leaves_out_what_another_mako_saw_at_the_same_time() {
        let first = log(&[
          mark_of("m1-1", EntryKind::Started, "2026-12-05T01:00:00Z"),
          changes("m1-2", "2026-12-05T04:00:00Z", "2026-12-05T05:00:00Z", &["+ x", "~ y"]),
        ]);
        let second = with(
          &first,
          &[
            mark_of("m2-1", EntryKind::Started, "2026-12-05T04:10:00Z"),
            changes("m2-2", "2026-12-05T04:30:00Z", "2026-12-05T05:30:00Z", &["+ x", "+ z"]),
            changes("m2-3", "2026-12-05T04:40:00Z", "2026-12-05T05:20:00Z", &["~ y"]),
            changes("m2-4", "2026-12-05T06:00:00Z", "2026-12-05T07:00:00Z", &["+ x"]),
          ],
        );
        assert_eq!(second.matches("- `+` x").count(), 2);
        assert_eq!(second.matches("- `~` y").count(), 1);
        assert_eq!(second.matches("The log starts here,").count(), 1);
        assert_eq!(
          headings(&second),
          [
            "2026-12-05",
            "Between 06:00 and 07:00",
            "Between 04:30 and 05:30",
            "Between 04:00 and 05:00",
            "The log starts here"
          ]
        );
        assert!(second.contains("<!-- mako has m1 2 -->\n<!-- mako has m2 4 -->\n"));
        // The host gets an agent, which goes on in the same log.
        let agent = [
          mark_of("a1-1", EntryKind::Started, "2026-12-05T06:30:00Z"),
          changes(
            "a1-2",
            "2026-12-05T06:30:00Z",
            "2026-12-05T07:30:00Z",
            &["+ x", "+ new"],
          ),
        ];
        let third = with(&second, &agent);
        assert_eq!(third.matches("- `+` ").count(), second.matches("- `+` ").count() + 1);
      }

      #[test]
      fn it_puts_the_same_entries_in_the_same_order_however_they_come() {
        let entries: Vec<Entry> = (1..=30)
          .map(|number| hour(&format!("a1-{number}"), 1 + number / 7, 1 + number % 7, "+ x"))
          .collect();
        let whole = log(&entries);
        let mut parts = empty("pi");
        for part in entries.chunks(4) {
          parts = with(&parts, part);
        }
        assert_eq!(parts, whole);
        let headings = headings(&whole);
        assert_eq!(
          headings[..3],
          ["2026-12-05", "In the hour before 03:00", "In the hour before 02:00"]
        );
      }

      #[test]
      fn it_takes_a_change_that_comes_back_a_hundred_thousand_times() {
        let entry = |id: String, number: i64| {
          let entry = Entry::new(EntryKind::Changes, (number - 1) * 3_600_000, number * 3_600_000);
          entry.with_id(id).with_lines(vec![to_line("~ x")])
        };
        let entries: Vec<Entry> = (1..=100_000)
          .map(|number| entry(format!("a1-{number}"), number))
          .collect();
        let text = log(&entries);
        assert_eq!(text.matches("- `~` x\n").count(), 100_000);
        // Another Mako saw the last one too, and then a new one.
        let more = with(&text, &[entry("m1-1".into(), 100_000), entry("m1-2".into(), 100_001)]);
        assert_eq!(more.matches("- `~` x\n").count(), 100_001);
      }

      #[test]
      fn it_takes_a_hundred_thousand_changes() {
        let start = at("2010-01-01T00:00:00Z");
        let entries: Vec<Entry> = (1..=100_000)
          .map(|number| {
            let to = start + number * 3_600_000;
            let line = Line::new(Sign::Changed, format!("Updated package-{number} 1.0 → 1.1 (apt)"));
            Entry::new(EntryKind::Changes, to - 3_600_000, to)
              .with_id(format!("a1-{number}"))
              .with_lines(vec![line])
          })
          .collect();
        let time = std::time::Instant::now();
        let text = log(&entries);
        let all = time.elapsed();
        let time = std::time::Instant::now();
        let more = with(&text, &[hour("a1-100001", 5, 5, "+ x")]);
        println!(
          "{all:?} for all, {:?} for one more in {} bytes",
          time.elapsed(),
          text.len()
        );
        assert_eq!(more.matches("### ").count(), 100_001);
      }

      #[test]
      fn it_writes_a_change_between_the_most_distant_times() {
        let entry = Entry::new(EntryKind::Changes, -1, i64::MAX).with_id("a1-1".into());
        let text = log(&[entry.with_lines(vec![to_line("+ x")])]);
        assert!(
          text.contains("The agent was off, so the time is not known closer.\n"),
          "{text}"
        );
        assert!(!text.contains("In the hour before"), "{text}");
        assert_eq!(Page::parse(&text).unwrap().items.len(), 1);
      }

      #[test]
      fn it_writes_the_same_bytes_as_an_older_version() {
        let kept = include_str!("../tests-data/log");
        let entries = [
          mark_of("a1-1", EntryKind::Started, "1970-01-01T00:00:00Z"),
          changes(
            "a1-2",
            "1969-12-31T22:30:00Z",
            "1969-12-31T23:59:59.999Z",
            &["+ before 1970"],
          ),
          changes(
            "a1-3",
            "2024-02-29T23:30:00Z",
            "2024-03-01T00:30:00.250Z",
            &["~ leap day"],
          ),
          changes(
            "m1-1",
            "2026-03-08T07:59:59Z",
            "2026-03-08T09:05:07Z",
            &["− Port closed: 80/tcp"],
          ),
          changes("m1-2", "2026-12-31T00:00:00Z", "2026-12-31T23:59:59Z", &["+ a", "~ b"])
            .with_others(vec![to_line("+ c"), to_line("~ d")]),
          changes(
            "a1-4",
            "2026-12-31T21:00:00Z",
            "2027-01-01T09:00:00Z",
            &["+ over the year"],
          ),
          mark_of(
            "a1-5",
            EntryKind::Known(vec!["Disks".into(), "Ports".into()]),
            "2027-01-01T12:00:00Z",
          ),
          Entry::new(EntryKind::Off, at("2027-01-02T01:02:03Z"), at("2027-10-09T10:11:12Z")).with_id("a1-6".into()),
          changes("a1-7", "9999-12-29T23:00:00Z", "9999-12-30T00:00:00Z", &["+ far away"]),
          // No date fits this time, so it is the start of 1970.
          Entry::new(EntryKind::Changes, i64::MAX - 1, i64::MAX)
            .with_id("a1-8".into())
            .with_lines(vec![to_line("+ no time")]),
        ];
        assert_eq!(log(&entries), kept);
        assert_eq!(with(kept, &entries), kept);
        let comment = Change {
          before: None,
          place: Place::Comment(entries[2].clone()),
          text: Some("Mine".into()),
        };
        let mark = "> <!-- mako on a1-3 2024-02-29T23:30:00Z 2024-03-01T00:30:00Z -->\n";
        assert!(change(kept, &comment).unwrap().0.contains(mark));
        let read = Page::parse(kept).unwrap().items;
        let found = read.iter().filter(|item| matches!(item.kind, ItemKind::Found { .. }));
        assert_eq!((found.count(), read.len()), (entries.len(), entries.len()));
      }

      #[test]
      fn it_writes_the_sample_of_the_page() {
        let id = |number| format!("{AGENT}-{number}");
        let (from, to) = ("2026-12-27T21:00:04Z", "2026-12-27T22:00:04Z");
        let others = [
          "~ Updated libssl3 3.0.14 → 3.0.15 (apt)",
          "~ Updated tzdata 2026a → 2026b (apt)",
        ];
        let off = Entry::new(EntryKind::Off, at("2026-11-24T08:30:00Z"), at("2026-12-01T09:00:00Z"));
        let entries = [
          mark_of(&id(1), EntryKind::Started, "2024-02-02T14:02:00Z"),
          changes(
            &format!("{MAKO}-1"),
            "2026-12-01T07:40:00Z",
            "2026-12-01T07:52:10Z",
            &[
              "+ App came: immich 1.123.0",
              "− App went: nextcloud 30.0.2",
              "~ App plex: 1.41.2 → 1.41.3",
              "~ App vault: revision 1.0.14 → 1.0.15",
            ],
          ),
          off.with_id(id(3)),
          mark_of(
            &id(4),
            EntryKind::Known(vec!["Containers".into()]),
            "2026-12-20T10:00:00Z",
          ),
          changes(
            &id(5),
            "2026-12-18T21:40:00Z",
            "2026-12-27T09:12:31Z",
            &["~ Address: 192.0.2.30 → 192.0.2.31"],
          ),
          changes(
            &id(6),
            from,
            to,
            &[
              "+ Installed tailscale 1.78.1 (apt)",
              "− Removed htop 3.3.0 (apt)",
              "~ Updated docker-ce 27.3.1 → 27.4.0 (apt)",
              "~ Set back nginx 1.27.3 → 1.26.2 (apt)",
              "+ Container came: uptime-kuma, image louislam/uptime-kuma:1.23.16",
              "− Container went: portainer, image portainer/portainer-ce:2.21.4",
              "~ Container jellyfin runs another image: jellyfin/jellyfin:10.10.2 → jellyfin/jellyfin:10.10.3",
              "+ Port opened: 41641/udp, by tailscaled",
              "+ Port opened: 3001/tcp, program not known",
              "− Port closed: 9443/tcp, was portainer",
              "~ Port 8080/tcp now belongs to caddy, was nginx",
              "~ Kernel: 6.12.5-amd64 → 6.12.6-amd64",
              "+ Disk came: Samsung SSD 980",
            ],
          )
          .with_others(others.map(to_line).into()),
        ];
        let yours = "### You wrote\n\n<!-- mako you-8c1f03 -->\n\nMoved the backups to the new disk.\n";
        let before = format!("{}\n## 2026-12-27\n\n{yours}", empty("media-box"));
        let (start, rest) = sample().split_once("> Comment: ").unwrap();
        let comment_end = rest.find("### Between").unwrap();
        assert_eq!(with(&before, &entries), format!("{start}{}", &rest[comment_end..]));
        // The comment stays below its entry when an older one comes late.
        let late = changes(&id(7), "2026-12-27T08:00:00Z", "2026-12-27T09:00:00Z", &["+ late"]);
        let after = with(sample(), &[late]);
        assert!(after.contains("- `~` Updated tzdata 2026a → 2026b (apt)\n\n> Comment: Needed for the new tunnel.\n"));
      }

      #[test]
      fn it_writes_the_words_for_packages_that_nobody_chose() {
        let mut entry = hour("a1-1", 5, 5, "+ x");
        entry = entry.with_lines(Vec::new()).with_others(vec![to_line("~ a")]);
        assert!(log(&[entry.clone()]).contains("\n1 package that nobody chose:\n\n- `~` a\n"));
        let entry = entry.with_lines(vec![to_line("~ b")]);
        assert!(log(&[entry]).contains("\nAnd 1 other package:\n\n- `~` a\n"));
        let parts = ["Containers", "Disks", "Packages of apt"].map(Into::into).into();
        let text = log(&[mark_of("a1-1", EntryKind::Known(parts), "2026-12-05T05:00:00Z")]);
        assert!(text.contains("### Containers, Disks and Packages of apt are known from here\n"));
      }
    }
  }

  mod renamed {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_changes_the_title_of_mako_alone() {
      let text = empty("pi");
      assert_eq!(renamed(&text, "berry"), empty("berry"));
      let mine = text.replace("# Change log of pi", "# Mine");
      assert_eq!(renamed(&mine, "berry"), mine);
    }
  }
}
