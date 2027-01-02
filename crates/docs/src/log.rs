//! `log.md`, where Mako adds what changed and people write why. `lab-log.md` has the same form.
//!
//! Every byte that is not a new entry of Mako stays as it is. So this takes the text apart into pieces that together
//! are the whole file, and puts new ones between them.

use std::{
  cmp::Reverse,
  collections::{BTreeMap, HashMap, HashSet},
  fmt::{Display, Formatter, Write},
  io::BufRead,
  ops::Bound::{Excluded, Included},
};

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use mako_model::{Entry, EntryKind, Line};

use crate::{Problem, file::LARGEST, page};

/// How many seconds one entry can differ by from one connection to the next, where Mako corrects no clock.
const CLOCK_GAP: i64 = 3;
pub const COMMENT: &str = "<!-- mako ";
/// What a false entry has behind its series. No agent has such a series, and an older Mako takes it for one.
const FALSE: &str = "false";
/// The longest time between two looks that is still an hour, since a look can start late.
const HOUR_MS: i64 = 65 * 60 * 1000;
/// How the heading of a mark about parts ends.
pub const KNOWN: &str = " known from here";
pub const NAME: &str = "log.md";
pub const OFF: &str = "Docs were turned off";
/// How the mark of a comment starts, which names its entry.
pub const ON: &str = "<!-- mako on ";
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
  /// Whether the file surely has this entry of the agent here: both times are nearly the same, or both are off by as much
  /// and a line is the same. People can change its lines, and the clock of Mako or of the host can have been another one
  /// when it came.
  fn is_same(&self, entry: &Entry) -> bool {
    let Some(by) = self.moved(entry) else {
      return false;
    };
    if by.abs() <= CLOCK_GAP {
      return true;
    }
    let heading = self.text.lines().next().unwrap_or_default();
    if *entry.kind() != EntryKind::Changes {
      return heading == format!("### {}", self::heading(entry, true));
    }
    let lines: HashSet<&str> = self.lines().collect();
    let mut sent = entry.lines().iter().chain(entry.others());
    sent.any(|line| lines.contains(change(line).as_str()))
  }

  /// The lines about changes, with their marks. What people wrote below them does not count.
  fn lines(&self) -> impl Iterator<Item = &'a str> + use<'a> {
    let own = page::own_part(self.text);
    own.lines().filter_map(|line| line.trim_end().strip_prefix("- "))
  }

  /// How many seconds later the agent says that this entry was, or nothing when it says another length. Both times are as
  /// the file can have them.
  fn moved(&self, entry: &Entry) -> Option<i64> {
    let seconds = |at: i64| time(at).as_second();
    let from = seconds(entry.from()) - seconds(self.from);
    let to = seconds(entry.to()) - seconds(self.to);
    (from.abs_diff(to) <= 1).then_some(to)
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

  /// The name that an entry had before Mako found it to be false, and its own name for any other.
  pub fn first(&self) -> Self {
    let series = self.series.split_once(FALSE).map_or(self.series, |(series, _)| series);
    Self {
      series,
      ..*self
    }
  }

  /// Whether Mako gave this name to an entry that the agent of its series does not have.
  pub fn is_false(&self) -> bool {
    self.series.contains(FALSE)
  }
}

impl Display for Id<'_> {
  fn fmt(&self, formatter: &mut Formatter) -> std::fmt::Result {
    write!(formatter, "{}-{}", self.series, self.number)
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
    // What a false entry says hides nothing.
    for entry in log.entries().filter(|entry| !entry.id.is_false()) {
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

  /// The number of the newest entry of each series that this log has had, also when somebody deleted it. The number of a
  /// false entry does not count.
  pub fn has(&self) -> BTreeMap<String, u64> {
    let mut has = BTreeMap::new();
    let entries = self.entries().map(|entry| (entry.id.series, entry.id.number));
    let all = entries.chain(self.start.lines().filter_map(mark));
    // An older Mako writes a mark for the false ones too.
    for (series, number) in all.filter(|(series, _)| !series.contains(FALSE)) {
      let last = has.entry(series.to_owned()).or_default();
      *last = number.max(*last);
    }
    has
  }

  /// Puts entries in their places. It leaves out those that were in the log before, and each change that another Mako
  /// found at the same time. It returns the whole file.
  pub fn with(&self, entries: &[Entry]) -> String {
    self.with_free(entries, HashSet::new())
  }

  /// Gives each entry another name that the agent of its series does not have, so that its number counts no more. All
  /// that it says and that people wrote stays. `newest` is the newest entry of an agent that sent its whole log. An entry
  /// that the agent does send gets its own name back.
  ///
  /// It returns the whole file, the names that a false entry had until now and that belong to an entry of the agent, and
  /// whether an entry got its own name back.
  fn corrected(&self, sent: &[Entry], newest: Option<Id>) -> (String, HashSet<String>, bool) {
    let sent: HashMap<Id, &Entry> = sent
      .iter()
      .filter_map(|entry| Some((Id::parse(entry.id())?, entry)))
      .collect();
    let is_of = |id: &Id| newest.is_some_and(|newest| id.series == newest.series);
    let numbers = sent.keys().chain(&newest).filter(|id| is_of(id)).map(|id| id.number);
    let limit = numbers.max().unwrap_or_default();
    let same = self.same(&sent);
    let is_false =
      |at: usize, found: &Found| is_of(&found.id) && (found.id.number > limit || same.get(at) == Some(&Some(false)));
    let mut there: HashSet<Id> = self
      .entries()
      .enumerate()
      .filter(|(at, entry)| !is_false(*at, entry))
      .map(|(_, entry)| entry.id)
      .collect();
    let mut taken: HashSet<String> = there.iter().map(Id::to_string).collect();
    let (mut names, mut marks, mut free) = (HashMap::new(), HashMap::new(), HashSet::new());
    let mut is_back = false;
    for (at, entry) in self.entries().enumerate() {
      let first = entry.id.first();
      let name = if is_false(at, entry) {
        let mut names = (1..).map(|count| {
          let count = if count == 1 { String::new() } else { count.to_string() };
          format!("{}{FALSE}{count}-{}", entry.id.series, entry.id.number)
        });
        let name = names.find(|name| !taken.contains(name)).unwrap_or_default();
        // The series can be as long as one may be.
        if Id::parse(&name).is_none() {
          there.insert(entry.id);
          continue;
        }
        free.insert(entry.id);
        name
      } else if entry.id.is_false() && same.get(at) == Some(&Some(true)) && there.insert(first) {
        is_back = true;
        first.to_string()
      } else {
        continue;
      };
      taken.insert(name.clone());
      marks
        .entry((entry.id, entry.from, entry.to))
        .or_insert_with(|| name.clone());
      names.insert(at, name);
    }
    let marked_last = self.start.lines().filter_map(mark).filter_map(|(series, number)| {
      let id = Id {
        number,
        series,
      };
      (is_of(&id) && number <= limit && !free.contains(&id)).then_some(number)
    });
    // All up to here is in the file, or somebody deleted it.
    let last = there.iter().filter(|id| is_of(id)).map(|id| id.number);
    let last = last.chain(marked_last).max().unwrap_or_default();
    let mut text = String::new();
    for line in self.start.split_inclusive('\n') {
      match mark(line).filter(|(series, number)| newest.is_some_and(|id| id.series == *series) && *number > last) {
        Some((series, _)) => text.push_str(&marked(series, last)),
        None => text.push_str(line.trim_end()),
      }
      text.push_str(&line[line.trim_end().len()..]);
    }
    let mut entries = self.entries().enumerate();
    for day in &self.days {
      rename_marks(&mut text, day.text, &marks);
      for (at, entry) in entries.by_ref().take(day.entries.len()) {
        match names.get(&at).and_then(|name| renamed_entry(entry.text, name)) {
          Some(entry) => rename_marks(&mut text, &entry, &marks),
          None => rename_marks(&mut text, entry.text, &marks),
        }
      }
    }
    let free = free
      .into_iter()
      .filter(|id| !there.contains(id))
      .map(|id| id.to_string());
    (text, free.collect(), is_back)
  }

  fn entries(&self) -> impl Iterator<Item = &Found<'a>> {
    self.days.iter().flat_map(|day| &day.entries)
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

  /// Whether each entry, by the first of its names, is the one that the agent sent. There is no answer when it sent none,
  /// or when nothing tells.
  ///
  /// A person can have changed all lines of an entry that came by another clock. Then it has the length of the one that
  /// the agent sent, and is off by as much as the next sure one before or after it. One that is out of order is false.
  fn same(&self, sent: &HashMap<Id, &Entry>) -> Vec<Option<bool>> {
    let key = |entry: &Found<'a>| {
      let id = entry.id.first();
      (id.series, id.number)
    };
    let of = |entry: &Found| sent.get(&entry.id.first()).copied();
    let mut sure = BTreeMap::new();
    for found in self.entries() {
      if let Some(entry) = of(found).filter(|entry| found.is_same(entry)) {
        sure.insert(key(found), (found.moved(entry), found.to));
      }
    }
    let same = self.entries().map(|found| {
      let entry = of(found)?;
      if found.is_same(entry) {
        return Some(true);
      }
      let Some(by) = found.moved(entry) else {
        return Some(false);
      };
      let (series, number) = key(found);
      let before = sure.range((series, 0)..(series, number)).next_back();
      let after = sure
        .range((Excluded((series, number)), Included((series, u64::MAX))))
        .next();
      let mut moved = before.iter().chain(&after).filter_map(|(_, (moved, _))| *moved);
      if moved.any(|other| other.abs_diff(by) <= CLOCK_GAP.unsigned_abs()) {
        return Some(true);
      }
      let (before, after) = (before.map(|(_, (_, to))| *to), after.map(|(_, (_, to))| *to));
      // Only a sure later one, or none at all, leaves room for a clock that was wrong for this entry alone.
      let is_last = before.is_some() && after.is_none();
      let sent_at = |number: Option<u64>| {
        let entry = sent.get(&Id {
          number: number?,
          series,
        })?;
        Some(time(entry.to()).as_millisecond())
      };
      let before = before.or_else(|| sent_at(number.checked_sub(1)));
      let after = after.or_else(|| sent_at(number.checked_add(1)));
      let is_in_order = before.is_none_or(|to| to <= found.to) && after.is_none_or(|to| found.to <= to);
      (is_last || !is_in_order).then_some(false)
    });
    same.collect()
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

  /// Does what `with` does, and adds the entries in `free` whatever their number, since a false entry had their names.
  fn with_free(&self, entries: &[Entry], mut free: HashSet<String>) -> String {
    let mut has = self.has();
    let mut known = Known::of(self);
    let mut new: BTreeMap<Reverse<Date>, Vec<(Key, String)>> = BTreeMap::new();
    for entry in entries {
      let Some(id) = Id::parse(entry.id()).filter(|id| !id.is_false()) else {
        continue;
      };
      let last = has.entry(id.series.to_owned()).or_default();
      if !free.remove(entry.id()) && id.number <= *last {
        continue;
      }
      *last = id.number.max(*last);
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
    if new.is_empty() && has == self.has() {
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

/// Puts entries in their places in the text of a log, and returns all of it. `newest` is the newest entry of an agent
/// when `entries` has the whole log of that one, and the number of no later entry in this log counts.
pub fn added(text: &str, entries: &[Entry], newest: Option<Id>) -> Result<String, Problem> {
  let log = Log::parse(text)?;
  if newest.is_none() && !log.entries().any(|entry| entry.id.is_false()) {
    return Ok(log.with(entries));
  }
  let (mut text, free, is_back) = log.corrected(entries, newest);
  if is_back {
    // The marks can be lower, and then an entry that a person deletes next would come back.
    let log = Log::parse(&text)?;
    text = log.start_with(&log.has()) + &text[log.start.len()..];
  }
  Ok(Log::parse(&text)?.with_free(entries, free))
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

/// Adds a piece of the file, with the new names of entries in the marks of their comments. The times in a mark tell the
/// entry from another one that has its old name now.
fn rename_marks(out: &mut String, piece: &str, names: &HashMap<(Id, i64, i64), String>) {
  for line in piece.split_inclusive('\n') {
    let name = line.find(ON).filter(|_| line.starts_with('>')).and_then(|at| {
      let (id, from, to) = marked_entry(line[at..].trim_end(), ON)?;
      let name = names.get(&(Id::parse(id)?, from, to))?;
      Some((at, line[at..].replacen(id, name, 1)))
    });
    match name {
      Some((at, mark)) => {
        out.push_str(&line[..at]);
        out.push_str(&mark);
      }
      None => out.push_str(line),
    }
  }
}

/// The text of an entry with another name in its comment, if that is a name.
fn renamed_entry(text: &str, name: &str) -> Option<String> {
  Id::parse(name)?;
  let below = text.find('\n')?;
  let at = below + text[below..].find(COMMENT)? + COMMENT.len();
  let at = at + (text[at..].len() - text[at..].trim_start().len());
  let end = at + text[at..].find(char::is_whitespace)?;
  Some(format!("{}{name}{}", &text[..at], &text[end..]))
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

  mod added {
    use pretty_assertions::assert_eq;

    use super::*;

    const LIE: &str = "a1-1000000";

    fn add(text: &str, entries: &[Entry]) -> String {
      added(text, entries, None).unwrap()
    }

    /// Adds what the whole log of an agent has, whose newest entry is its last one.
    fn add_whole(text: &str, entries: &[Entry]) -> String {
      let newest = entries.last().and_then(|entry| Id::parse(entry.id()));
      added(text, entries, newest).unwrap()
    }

    /// Writes a comment on the entry that says this.
    fn comment(text: &str, line: &str, words: &str) -> String {
      let change = Change {
        before: None,
        place: Place::Comment(said(text, line)),
        text: Some(words.into()),
      };
      page::change(text, &change).unwrap().0
    }

    fn lie(id: &str) -> Entry {
      hour(id, 20, 12, "+ Installed a lie")
    }

    fn real(numbers: impl IntoIterator<Item = u32>) -> Vec<Entry> {
      let entry = |number| {
        hour(
          &format!("a1-{number}"),
          10,
          number,
          &format!("+ Installed tool-{number}"),
        )
      };
      numbers.into_iter().map(entry).collect()
    }

    fn said(text: &str, line: &str) -> Entry {
      let items = Page::parse(text).unwrap().items.into_iter();
      let mut entries = items.filter_map(|item| match item.kind {
        ItemKind::Found {
          entry, ..
        } => Some(entry),
        _ => None,
      });
      let is_it = |entry: &Entry| entry.lines().iter().any(|said| said.text().ends_with(line));
      entries.find(is_it).unwrap_or_else(|| panic!("no {line} in {text}"))
    }

    /// The names of all entries with their comments, the newest first.
    fn short(text: &str) -> Vec<String> {
      let items = Page::parse(text).unwrap().items.into_iter();
      let short = items.map(|item| match item.kind {
        ItemKind::Found {
          comment: Some(comment),
          entry,
        } => format!("{} > {comment}", entry.id()),
        ItemKind::Found {
          entry, ..
        } => entry.id().clone(),
        other => format!("{other:?}"),
      });
      short.collect()
    }

    /// The text after a person deleted the entry with this name.
    fn without(text: &str, name: &str) -> String {
      let log = Log::parse(text).unwrap();
      let entry = log.entries().find(|entry| entry.id.to_string() == name).unwrap();
      text.replace(entry.text, "")
    }

    #[test]
    fn it_adds_what_a_false_number_kept_out() {
      for ending in ["\n", "\r\n"] {
        let text = log(&[real(1..=2), vec![lie(LIE)]].concat()).replace('\n', ending);
        let text = comment(&text, "a lie", "What is this?");
        let text = comment(&text, "tool-2", "For the backups");
        assert_eq!(add(&text, &real(3..=5)), text);
        let text = add_whole(&text, &real(1..=5));
        let expected = [
          "a1false-1000000 > What is this?",
          "a1-5",
          "a1-4",
          "a1-3",
          "a1-2 > For the backups",
          "a1-1",
        ];
        assert_eq!(short(&text), expected);
        assert_eq!(text.matches('\n').count(), text.matches(ending).count());
        assert_eq!(Log::parse(&text).unwrap().has(), [("a1".to_owned(), 5)].into());
        // The same answer again changes nothing, and the numbers go on.
        assert_eq!(add_whole(&text, &real(1..=5)), text);
        assert_eq!(short(&add(&text, &real(6..=7)))[1..3], ["a1-7", "a1-6"]);
      }
    }

    #[test]
    fn it_brings_back_nothing_that_a_person_deleted() {
      let text = log(&[real(1..=4), vec![lie(LIE)]].concat());
      let text = without(&text, "a1-2");
      let fixed = add_whole(&text, &real(1..=6));
      assert_eq!(
        short(&fixed),
        ["a1false-1000000", "a1-6", "a1-5", "a1-4", "a1-3", "a1-1"]
      );
      // The false one can go too, before and after. Only its mark tells of it then.
      assert_eq!(
        short(&add_whole(&without(&text, LIE), &real(1..=6))),
        ["a1-6", "a1-5", "a1-4", "a1-3", "a1-1"]
      );
      let fixed = without(&fixed, "a1false-1000000");
      assert_eq!(add_whole(&fixed, &real(1..=6)), fixed);
      let last = without(&fixed, "a1-6");
      assert_eq!(add_whole(&last, &real(1..=6)), last);
    }

    #[test]
    fn it_gives_an_entry_its_name_back_once_its_agent_sends_it() {
      let text = comment(&log(&real(1..=5)), "tool-4", "Mine");
      // The agent, or a Mako that did not hear of more, says that the third is the newest.
      let short_one = add_whole(&text, &real(1..=3));
      assert_eq!(
        short(&short_one),
        ["a1false-5", "a1false-4 > Mine", "a1-3", "a1-2", "a1-1"]
      );
      let back = add(&short_one, &real(4..=6));
      assert_eq!(short(&back), ["a1-6", "a1-5", "a1-4 > Mine", "a1-3", "a1-2", "a1-1"]);
      assert_eq!(add(&back, &real(4..=6)), back);
      // With nothing new beside them, they do not come back once a person deleted them.
      let mut gone = add(&short_one, &real(4..=5));
      for number in [4, 5] {
        gone = without(&gone, &format!("a1-{number}"));
      }
      assert_eq!(add(&gone, &real(4..=5)), gone);
    }

    #[test]
    fn it_goes_on_with_times_that_no_date_has() {
      for (from, to) in [(0, i64::MAX), (i64::MIN, i64::MAX), (i64::MAX, i64::MAX)] {
        let odd = Entry::new(EntryKind::Changes, from, to).with_id("a1-2".into());
        let odd = odd.with_lines(vec![to_line("+ Installed odd")]);
        let sent = [real(1..=1), vec![odd], real(3..=3)].concat();
        let text = add_whole(&log(&[sent.clone(), vec![lie(LIE)]].concat()), &sent);
        assert_eq!(short(&text), ["a1false-1000000", "a1-3", "a1-1", "a1-2"]);
        assert_eq!(add_whole(&text, &sent), text);
      }
    }

    #[test]
    fn it_goes_on_after_an_older_mako_wrote() {
      let text = add_whole(&log(&[real(1..=2), vec![lie(LIE)]].concat()), &real(1..=3));
      // That one takes the false entries for a series of their own, and notes how far it is.
      let mark = "<!-- mako has a1 3 -->\n";
      let text = text.replace(mark, &format!("{mark}<!-- mako has a1false 1000000 -->\n"));
      assert_eq!(Log::parse(&text).unwrap().has(), [("a1".to_owned(), 3)].into());
      let after = add(&text, &real(4..=4));
      assert_eq!(short(&after), ["a1false-1000000", "a1-4", "a1-3", "a1-2", "a1-1"]);
      assert!(after.contains("<!-- mako has a1false 1000000 -->\n"));
    }

    #[test]
    fn it_keeps_a_comment_on_an_entry_that_got_another_name_meanwhile() {
      let text = log(&[real(1..=1), vec![lie("a1-2")]].concat());
      let (on_lie, on_real) = (said(&text, "a lie"), real(2..=2).remove(0));
      let mut text = add_whole(&text, &real(1..=3));
      for (entry, words) in [(on_lie, "On the lie"), (on_real, "On the tool")] {
        let change = Change {
          before: None,
          place: Place::Comment(entry),
          text: Some(words.into()),
        };
        text = page::change(&text, &change).unwrap().0;
      }
      let expected = ["a1false-2 > On the lie", "a1-3", "a1-2 > On the tool", "a1-1"];
      assert_eq!(short(&text), expected);
    }

    #[test]
    fn it_keeps_a_false_entry_beside_the_one_whose_number_it_has() {
      let text = log(&[real(1..=1), vec![lie("a1-3")]].concat());
      let text = comment(&text, "a lie", "Mine");
      let text = add_whole(&text, &real(1..=5));
      let expected = ["a1false-3 > Mine", "a1-5", "a1-4", "a1-3", "a1-2", "a1-1"];
      assert_eq!(short(&text), expected);
      // Another one can come with the same number.
      let other = hour("a1-9", 21, 12, "+ Installed another lie");
      let text = add(&text, &[other]).replace("mako a1-9 ", "mako a1-3 ");
      let text = add_whole(&text, &real(1..=5));
      assert_eq!(short(&text)[..3], ["a1false2-3", "a1false-3 > Mine", "a1-5"]);
      assert_eq!(text.matches("tool-3\n").count(), 1);
    }

    #[test]
    fn it_knows_an_entry_that_a_person_changed_or_that_came_by_another_clock() {
      let text = log(&[real(1..=3), vec![lie(LIE)]].concat());
      let text = text.replace("`+` Installed tool-2\n", "`+` My own words\n");
      let later = |by: i64| {
        let moved = |entry: Entry| {
          let (from, to) = (entry.from() + by, entry.to() + by);
          entry.with_from(from).with_to(to)
        };
        real(1..=3).into_iter().map(moved).collect::<Vec<_>>()
      };
      let expected = ["a1false-1000000", "a1-3", "a1-2", "a1-1"];
      assert_eq!(short(&add_whole(&text, &later(1500))), expected);
      for by in [4000, 7_200_000, -7_200_000] {
        let fixed = add_whole(&text, &later(by));
        assert_eq!(short(&fixed), expected, "{by}");
        assert_eq!(short(&add_whole(&fixed, &later(2 * by))), expected, "{by}");
      }
      // Nothing tells whether this is the one of the agent, so it stays as it is.
      let text = log(&[real(2..=2), vec![lie(LIE)]].concat()).replace("Installed tool-2", "My own words");
      let fixed = add_whole(&text, &later(4000));
      assert_eq!(short(&fixed), ["a1false-1000000", "a1-3", "a1-2"]);
      assert_eq!(add_whole(&fixed, &later(4000)), fixed);
      // It is false when it stands after the next one of the agent.
      let text = log(&[lie("a1-2"), lie(LIE)]);
      let expected = ["a1false-1000000", "a1false-2", "a1-3", "a1-2", "a1-1"];
      assert_eq!(short(&add_whole(&text, &real(1..=3))), expected);
    }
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
