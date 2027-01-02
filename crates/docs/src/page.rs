//! The change log as a person reads it, with the words that people wrote in it.

use std::{cmp::Reverse, collections::HashMap, ops::Range};

use jiff::civil::Date;
use mako_model::{Entry, EntryKind, Line, Sign};

use crate::{Problem, log};

const COMMENT: &str = "Comment:";
const YOURS: &str = "### You wrote";

/// A part of the file, without the empty lines after it.
#[derive(Debug)]
struct Block {
  day: Option<Date>,
  kind: BlockKind,
  range: Range<usize>,
}

impl Block {
  fn into_item(self) -> Option<Item> {
    let kind = match self.kind {
      BlockKind::Day => return None,
      BlockKind::Found {
        comment,
        entry,
      } => ItemKind::Found {
        comment: comment.map(|(_, text)| text),
        entry,
      },
      BlockKind::Lost {
        entry,
        text,
      } => ItemKind::Lost {
        comment: text,
        entry,
      },
      BlockKind::Typed(text) => ItemKind::Typed(text),
      BlockKind::Yours {
        id,
        text,
      } => ItemKind::Yours {
        id,
        text,
      },
    };
    Some(Item {
      day: self.day,
      kind,
    })
  }
}

#[derive(Debug)]
enum BlockKind {
  Day,
  Found {
    comment: Option<(Range<usize>, String)>,
    entry: Entry,
  },
  Lost {
    entry: Entry,
    text: String,
  },
  Typed(String),
  Yours {
    id: String,
    text: String,
  },
}

/// Something that a person writes in the log.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
  /// What it said when the person began, or nothing for a new one.
  pub before: Option<String>,
  pub place: Place,
  /// What it says now, or nothing to delete it.
  pub text: Option<String>,
}

/// The file while words go into it.
struct File {
  is_windows: bool,
  text: String,
}

impl File {
  const fn ending(&self) -> &'static str {
    if self.is_windows { "\r\n" } else { "\n" }
  }

  /// Puts a block here, with an empty line before it and one after it.
  fn insert(&mut self, at: usize, block: &str) {
    let ending = self.ending();
    let (head, tail) = self.text.split_at(at);
    let mut text = head.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
      text.push_str(ending);
    }
    if !text.is_empty() && !text.ends_with("\n\n") && !text.ends_with("\n\r\n") {
      text.push_str(ending);
    }
    text.push_str(&block.replace('\n', ending));
    let tail_start = tail.trim_start_matches('\r');
    if tail.is_empty() {
      text.push_str(ending);
    } else if !tail_start.starts_with('\n') {
      text.push_str(ending);
      text.push_str(ending);
    }
    text.push_str(tail);
    self.text = text;
  }

  /// Puts a block at the top of a day, and makes that day when it is not there.
  fn insert_in(&mut self, day: Date, block: &str) {
    let found = days(&self.text).find(|(date, _)| *date == day);
    if let Some((_, found)) = found {
      return self.insert(found.end, block);
    }
    let older = days(&self.text)
      .find(|(date, _)| *date < day)
      .map(|(_, range)| range.start);
    self.insert(older.unwrap_or(self.text.len()), &format!("## {day}\n\n{block}"));
  }

  /// Takes a block out, and the heading of its day when nothing is left below it.
  fn remove(&mut self, range: Range<usize>) {
    let rest = &self.text[range.end..];
    let end = self.text.len() - rest.trim_start_matches(['\n', '\r']).len();
    let day = days(&self.text[..range.start]).last();
    let start = day
      .filter(|(_, day)| self.text[day.end..range.start].trim().is_empty())
      .filter(|_| {
        let line = self.text[end..].lines().next();
        line.is_none_or(|line| log::date(line).is_some())
      })
      .map_or(range.start, |(_, day)| day.start);
    self.text.replace_range(start..end, "");
    if end >= self.text.len() + (end - start) {
      let length = self.text.trim_end().len();
      self.text.truncate(length);
      let ending = self.ending();
      self.text.push_str(ending);
    }
  }

  fn replace(&mut self, range: Range<usize>, block: &str) {
    let block = block.replace('\n', self.ending());
    self.text.replace_range(range, &block);
  }
}

/// One thing in the log.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Item {
  /// The day whose heading it is under, if there is one above it.
  pub day: Option<Date>,
  pub kind: ItemKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ItemKind {
  Found {
    comment: Option<String>,
    entry: Entry,
  },
  /// A comment on an entry that is no longer in the file. The entry has only its name and its times.
  Lost {
    comment: String,
    entry: Entry,
  },
  /// What somebody typed into the file and Mako does not know.
  Typed(String),
  Yours {
    id: String,
    text: String,
  },
}

/// A walk over the lines of the file.
struct Lines<'a> {
  at: usize,
  text: &'a str,
}

impl<'a> Lines<'a> {
  /// The next line, without its end.
  fn peek(&self) -> Option<&'a str> {
    let line = self.text[self.at..].split_inclusive('\n').next()?;
    Some(line.trim_end_matches(['\n', '\r']))
  }

  /// Passes over one line.
  fn skip(&mut self) {
    let line = self.text[self.at..].split_inclusive('\n').next();
    self.at += line.map_or(0, str::len);
  }

  fn skip_empty(&mut self) {
    while self.peek().is_some_and(|line| line.trim().is_empty()) {
      self.skip();
    }
  }

  /// Takes lines as long as this holds, and returns where they are, without the empty ones at the end.
  fn take_while(&mut self, holds: impl Fn(&str) -> bool) -> Range<usize> {
    let start = self.at;
    while self.peek().is_some_and(&holds) {
      self.skip();
    }
    start..start + self.text[start..self.at].trim_end().len()
  }
}

/// How a change to the log went.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Noted {
  /// Somebody else changed the same words, moved them or deleted them, so nothing was written. This is how they are now.
  Changed(Option<Theirs>),
  /// It is in the file. An entry of the person has this ID.
  Done(String),
  /// Two entries of that day have the same words and nothing else tells them apart, so nothing was written.
  Twins,
}

/// All that is in a log, with the newest day first.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Page {
  pub items: Vec<Item>,
}

impl Page {
  /// The page of a log that would get these entries, the oldest first.
  pub fn of(entries: &[Entry]) -> Self {
    Self::read(&log::written(entries))
  }

  pub fn parse(text: &str) -> Result<Self, Problem> {
    log::check(text.as_bytes())?;
    Ok(Self::read(text))
  }

  fn read(text: &str) -> Self {
    let blocks = blocks(text);
    let mut items: Vec<Item> = blocks.into_iter().filter_map(Block::into_item).collect();
    // The sort keeps the order inside a day, and puts what has no day at the end.
    items.sort_by_key(|item| Reverse(item.day));
    Self {
      items,
    }
  }
}

/// Where a person writes in the log.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Place {
  /// On this entry of Mako.
  Comment(Entry),
  /// An entry of their own. It goes to `day`. The ID is empty for a new one, and for one that somebody typed into the
  /// file.
  Yours {
    day: Date,
    /// The day that it was under when the person began, if there was one above it.
    from: Option<Date>,
    id: String,
  },
}

/// Words of a person in the file.
struct Spot {
  day: Option<Date>,
  range: Range<usize>,
  text: String,
}

/// The words of a person as somebody else left them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Theirs {
  /// The day whose heading they are under, if there is one above them.
  pub day: Option<Date>,
  pub text: String,
}

/// Puts the words of a person in the file, or says that they changed meanwhile. All else keeps its place.
pub fn change(text: &str, change: &Change) -> Result<(String, Noted), Problem> {
  log::check(text.as_bytes())?;
  let blocks = blocks(text);
  let change = &Change {
    place: match &change.place {
      Place::Comment(entry) => Place::Comment(named_now(&blocks, entry)),
      place => place.clone(),
    },
    ..change.clone()
  };
  let words = change.text.as_deref().map(clean);
  let (spot, id) = match &change.place {
    Place::Comment(entry) => (comment_on(&blocks, entry.id()), entry.id().clone()),
    Place::Yours {
      from,
      id,
      ..
    } => {
      let spot = match yours(&blocks, *from, id, change.before.as_deref()) {
        Ok(spot) => spot,
        Err(noted) => return Ok((text.into(), noted)),
      };
      let id = if id.is_empty() { new_id(text)? } else { id.clone() };
      (spot, id)
    }
  };
  let now = spot.as_ref().map(|spot| spot.text.as_str());
  let is_on = |day: Option<Date>| spot.as_ref().is_none_or(|spot| spot.day == day);
  let (is_at_end, is_at_start) = match &change.place {
    Place::Comment(_) => (true, true),
    Place::Yours {
      day,
      from,
      ..
    } => (is_on(Some(*day)), is_on(*from)),
  };
  if now == words.as_deref() && is_at_end {
    // Somebody did the same, or it says that already.
    return Ok((text.into(), Noted::Done(id)));
  }
  if now != change.before.as_deref() || !is_at_start {
    let theirs = spot.map(|spot| Theirs {
      day: spot.day,
      text: spot.text,
    });
    return Ok((text.into(), Noted::Changed(theirs)));
  }
  let mut file = File {
    is_windows: text.contains("\r\n"),
    text: text.into(),
  };
  let block = words.map(|words| match &change.place {
    Place::Comment(entry) => comment(entry, &words),
    Place::Yours {
      ..
    } => format!("{YOURS}\n\n<!-- mako {id} -->\n\n{}", guarded(&words)),
  });
  match (&change.place, spot, block) {
    (_, None, None) => {}
    (_, Some(spot), None) => file.remove(spot.range),
    (Place::Comment(_), Some(spot), Some(block)) => file.replace(spot.range, &block),
    (Place::Comment(entry), None, Some(block)) => {
      let found = blocks
        .iter()
        .find(|block| matches!(&block.kind, BlockKind::Found { entry: found, .. } if found.id() == entry.id()));
      match found {
        Some(found) => file.insert(found.range.end, &block),
        None => file.insert_in(log::day(entry.to()), &block),
      }
    }
    (
      Place::Yours {
        day, ..
      },
      Some(spot),
      Some(block),
    ) => {
      if spot.day == Some(*day) {
        file.replace(spot.range, &block);
      } else {
        file.remove(spot.range);
        file.insert_in(*day, &block);
      }
    }
    (
      Place::Yours {
        day, ..
      },
      None,
      Some(block),
    ) => file.insert_in(*day, &block),
  }
  Ok((file.text, Noted::Done(id)))
}

/// The part of an entry that Mako wrote, without what people put below it.
pub fn own_part(entry: &str) -> &str {
  let mut lines = Lines {
    at: 0,
    text: entry,
  };
  take_entry(&mut lines).map_or("", |(_, range)| &entry[range])
}

/// Takes the file apart.
fn blocks(text: &str) -> Vec<Block> {
  let mut lines = Lines {
    at: 0,
    text,
  };
  let mut blocks: Vec<Block> = Vec::new();
  let (mut day, mut entry) = (None, None);
  while let Some(line) = lines.peek() {
    let start = lines.at;
    if line.trim().is_empty() || (day.is_none() && is_start(line)) {
      lines.skip();
      continue;
    }
    let is_heading = line.starts_with("## ") || line.starts_with("### ");
    if is_heading {
      entry = None;
    }
    let (kind, range) = if let Some(date) = log::date(line) {
      lines.skip();
      day = Some(date);
      (BlockKind::Day, start..start + line.trim_end().len())
    } else if let Some((found, range)) = take_entry(&mut lines) {
      entry = Some((blocks.len(), found.id().clone()));
      let kind = BlockKind::Found {
        comment: None,
        entry: found,
      };
      (kind, range)
    } else if line.trim_end() == YOURS {
      take_yours(&mut lines)
    } else if let Some((on, words, range)) = take_comment(&mut lines) {
      let own = entry
        .as_ref()
        .filter(|(_, id)| on.as_ref().is_none_or(|on| on.id() == id));
      if let Some((at, _)) = own
        && let Some(Block {
          kind: BlockKind::Found {
            comment: comment @ None,
            ..
          },
          ..
        }) = blocks.get_mut(*at)
      {
        *comment = Some((range, words));
        continue;
      }
      let kind = match on {
        Some(entry) => BlockKind::Lost {
          entry,
          text: words,
        },
        None => BlockKind::Typed(String::new()),
      };
      (kind, range)
    } else {
      lines.skip();
      let range = start..start + line.trim_end().len();
      // One text, also with empty lines in it.
      let last = blocks
        .last_mut()
        .filter(|last| !is_heading && last.day == day && text[last.range.end..start].trim().is_empty());
      if let Some(last) = last
        && matches!(last.kind, BlockKind::Typed(_))
      {
        last.range.end = range.end;
        continue;
      }
      (BlockKind::Typed(String::new()), range)
    };
    blocks.push(Block {
      day,
      kind,
      range,
    });
  }
  // Only now is the end of each text known.
  for block in &mut blocks {
    if let BlockKind::Typed(words) = &mut block.kind {
      *words = plain(&text[block.range.clone()]);
    }
  }
  join_comments(&mut blocks);
  blocks
}

/// The text without empty lines around it, and with one kind of line end.
fn clean(text: &str) -> String {
  let text = text.replace("\r\n", "\n").replace('\r', "\n");
  let lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
  lines.join("\n").trim_matches('\n').to_owned()
}

fn comment(entry: &Entry, words: &str) -> String {
  let words = format!("{COMMENT} {}", guarded(words));
  let mark = format!(
    "{}{} {} {} -->",
    log::ON,
    entry.id(),
    log::stamp(entry.from()),
    log::stamp(entry.to())
  );
  let lines = words.lines().chain(["", &mark]);
  let lines: Vec<String> = lines.map(|line| format!("> {line}").trim_end().to_owned()).collect();
  lines.join("\n")
}

fn comment_on(blocks: &[Block], id: &str) -> Option<Spot> {
  blocks.iter().find_map(|block| {
    let (range, text) = match &block.kind {
      BlockKind::Found {
        comment: Some((range, text)),
        entry,
      } if entry.id() == id => (range, text),
      BlockKind::Lost {
        entry,
        text,
      } if entry.id() == id => (&block.range, text),
      _ => return None,
    };
    Some(Spot {
      day: block.day,
      range: range.clone(),
      text: text.clone(),
    })
  })
}

/// Each heading of a day, without the end of its line.
fn days(text: &str) -> impl Iterator<Item = (Date, Range<usize>)> {
  let mut at = 0;
  text.split_inclusive('\n').filter_map(move |line| {
    let start = at;
    at += line.len();
    Some((log::date(line)?, start..start + line.trim_end().len()))
  })
}

/// Puts a `\` before each line that this file would take for something else.
fn guarded(text: &str) -> String {
  let guard = |line: &str| {
    let words = line.trim_start();
    if is_special(words) {
      format!("{}\\{words}", &line[..line.len() - words.len()])
    } else {
      line.to_owned()
    }
  };
  text.split('\n').map(guard).collect::<Vec<_>>().join("\n")
}

/// Whether this line stands above the changes that nobody chose.
fn is_intro(line: &str) -> bool {
  let line = line.trim_end();
  let count = |text: &str| !text.is_empty() && text.chars().all(|character| character.is_ascii_digit());
  let other = line.strip_prefix("And ").and_then(|line| {
    line
      .strip_suffix(" other packages:")
      .or_else(|| line.strip_suffix(" other package:"))
  });
  let all = line
    .strip_suffix(" packages that nobody chose:")
    .or_else(|| line.strip_suffix(" package that nobody chose:"));
  other.or(all).is_some_and(count)
}

/// Whether this is the sentence that Mako puts above the changes of an entry.
fn is_reason(line: &str) -> bool {
  let starts = [
    "The agent was off, so",
    "Mako was closed, so",
    "Docs were turned off on",
    "The log starts here,",
  ];
  starts.iter().any(|start| line.starts_with(start)) || line.contains(" are known from ")
}

/// Whether a line that a `\` is before, or could be, starts as a heading, a quote or a mark does.
fn is_special(words: &str) -> bool {
  let words = words.trim_start_matches('\\');
  words.starts_with(['#', '>']) || words.starts_with("<!--")
}

/// Whether Mako puts this line above the first day.
fn is_start(line: &str) -> bool {
  let line = line.trim_start_matches('\u{feff}').trim();
  line.starts_with(log::TITLE)
    || line.starts_with("<!-- mako log ")
    || line.starts_with("<!-- mako has ")
    || line == log::TIMES
}

/// Gives each comment that somebody moved to its entry, if that is still there.
fn join_comments(blocks: &mut Vec<Block>) {
  let is_lost = |block: &Block| matches!(block.kind, BlockKind::Lost { .. });
  if !blocks.iter().any(is_lost) {
    return;
  }
  let mut places = HashMap::new();
  for (at, block) in blocks.iter().enumerate() {
    if let BlockKind::Found {
      comment: None,
      entry,
    } = &block.kind
    {
      places.insert(entry.id().clone(), at);
    }
  }
  let mut joined = Vec::new();
  for (at, block) in blocks.iter().enumerate() {
    if let BlockKind::Lost {
      entry,
      text,
    } = &block.kind
      && let Some(place) = places.remove(entry.id())
    {
      joined.push((at, place, block.range.clone(), text.clone()));
    }
  }
  for (at, place, range, text) in joined.into_iter().rev() {
    if let BlockKind::Found {
      comment, ..
    } = &mut blocks[place].kind
    {
      *comment = Some((range, text));
    }
    // This keeps the places of the others as they are.
    blocks[at].kind = BlockKind::Typed(String::new());
  }
  blocks.retain(|block| !matches!(&block.kind, BlockKind::Typed(text) if text.is_empty()));
}

/// The entry with the name that it has now. Mako can find it to be false while a person writes on it, and then another one
/// can have its name.
fn named_now(blocks: &[Block], entry: &Entry) -> Entry {
  let first = log::Id::parse(entry.id()).map(|id| id.first());
  let is_it = |found: &&Entry| {
    let is_named = first.is_some() && log::Id::parse(found.id()).map(|id| id.first()) == first;
    is_named && (found.from(), found.to()) == (entry.from(), entry.to())
  };
  let found = blocks.iter().filter_map(|block| match &block.kind {
    BlockKind::Found {
      entry, ..
    } => Some(entry),
    _ => None,
  });
  let mut found = found.filter(is_it);
  let name = found
    .next()
    .filter(|first| first.id() != entry.id() && found.all(|other| other.id() != entry.id()));
  name.map_or_else(|| entry.clone(), |name| entry.clone().with_id(name.id().clone()))
}

/// The name of a new entry of a person, which the file does not have.
fn new_id(text: &str) -> Result<String, Problem> {
  loop {
    let id = format!("you-{}", &mako_model::random_digits()?[..6]);
    if !text.contains(&id) {
      return Ok(id);
    }
  }
}

/// A part of the file with one kind of line end.
fn plain(text: &str) -> String {
  text.replace("\r\n", "\n")
}

/// Reads a comment, and the entry that it names.
fn take_comment(lines: &mut Lines) -> Option<(Option<Entry>, String, Range<usize>)> {
  lines.peek()?.strip_prefix('>')?.trim_start().strip_prefix(COMMENT)?;
  let range = lines.take_while(|line| line.starts_with('>'));
  let mut on = None;
  let mut words = Vec::new();
  for line in lines.text[range.clone()].lines() {
    let line = &line[1..];
    let line = line.strip_prefix(' ').unwrap_or(line);
    match log::marked_entry(line.trim(), log::ON) {
      Some((id, from, to)) => on = Some(Entry::new(EntryKind::Changes, from, to).with_id(id.into())),
      None => words.push(line),
    }
  }
  let words = words.join("\n");
  let words = words.trim_start().trim_start_matches(COMMENT);
  let words = words.strip_prefix(' ').unwrap_or(words);
  Some((on, unguarded(words), range))
}

/// Reads an entry of Mako up to the first line that Mako does not write there.
fn take_entry(lines: &mut Lines) -> Option<(Entry, Range<usize>)> {
  let start = lines.at;
  let heading = lines.peek()?.strip_prefix("### ")?.trim();
  lines.skip();
  lines.skip_empty();
  let found = lines
    .peek()
    .and_then(|line| log::marked_entry(line.trim(), log::COMMENT));
  let Some((id, from, to)) = found else {
    lines.at = start;
    return None;
  };
  let kind = match heading {
    _ if heading.ends_with(log::KNOWN) => {
      let parts = heading.trim_end_matches(log::KNOWN).trim_end_matches(" are");
      EntryKind::Known(parts.replace(" and ", ", ").split(", ").map(Into::into).collect())
    }
    log::OFF => EntryKind::Off,
    log::STARTED => EntryKind::Started,
    _ => EntryKind::Changes,
  };
  lines.skip();
  let mut end = lines.at;
  lines.skip_empty();
  if lines.peek().is_some_and(is_reason) {
    lines.take_while(|line| !line.trim().is_empty() && !line.starts_with(['-', '>', '#']));
    end = lines.at;
  }
  let (mut changes, mut others) = (Vec::new(), Vec::new());
  let mut is_others = false;
  loop {
    lines.skip_empty();
    let Some(line) = lines.peek() else {
      break;
    };
    if let Some(change) = to_line(line) {
      if is_others {
        others.push(change)
      } else {
        changes.push(change)
      }
    } else if !is_others && is_intro(line) {
      is_others = true;
    } else {
      break;
    }
    lines.skip();
    end = lines.at;
  }
  lines.at = end;
  let entry = Entry::new(kind, from, to)
    .with_id(id.into())
    .with_lines(changes)
    .with_others(others);
  Some((entry, start..start + lines.text[start..end].trim_end().len()))
}

/// Reads an entry of a person, up to the next heading of the log.
fn take_yours(lines: &mut Lines) -> (BlockKind, Range<usize>) {
  let start = lines.at;
  lines.skip();
  let mut words = lines.at;
  lines.skip_empty();
  let mut id = String::new();
  let mark = lines
    .peek()
    .and_then(|line| line.trim().strip_prefix("<!-- mako ")?.strip_suffix("-->"));
  if let Some(mark) = mark.map(str::trim).filter(|mark| mark.starts_with("you-")) {
    mark.clone_into(&mut id);
    lines.skip();
    words = lines.at;
  }
  lines.take_while(|line| !line.starts_with("## ") && !line.starts_with("### "));
  let text = unguarded(&clean(&lines.text[words..lines.at]));
  let kind = BlockKind::Yours {
    id,
    text,
  };
  (kind, start..start + lines.text[start..lines.at].trim_end().len())
}

fn to_line(line: &str) -> Option<Line> {
  let (sign, text) = line.strip_prefix("- `")?.split_once("` ")?;
  let sign = match sign {
    "+" => Sign::Came,
    "~" => Sign::Changed,
    "−" => Sign::Went,
    _ => return None,
  };
  Some(Line::new(sign, text.trim_end()))
}

fn unguarded(text: &str) -> String {
  let unguard = |line: &str| {
    let words = line.trim_start();
    match words.strip_prefix('\\').filter(|words| is_special(words)) {
      Some(rest) => format!("{}{rest}", &line[..line.len() - words.len()]),
      None => line.to_owned(),
    }
  };
  let text = clean(text);
  text.split('\n').map(unguard).collect::<Vec<_>>().join("\n")
}

/// Finds an entry of a person by its ID, or by its day and its words when somebody typed it into the file. It fails when
/// it finds two that are the same.
fn yours(blocks: &[Block], from: Option<Date>, id: &str, before: Option<&str>) -> Result<Option<Spot>, Noted> {
  let mut found: Vec<Spot> = blocks
    .iter()
    .filter_map(|block| match &block.kind {
      BlockKind::Yours {
        id: known,
        text,
      } if known == id => Some(Spot {
        day: block.day,
        range: block.range.clone(),
        text: text.clone(),
      }),
      _ => None,
    })
    .collect();
  let is_same = |spot: &Spot| spot.day == from && Some(spot.text.as_str()) == before;
  if found.iter().filter(|spot| is_same(spot)).count() > 1 {
    return Err(Noted::Twins);
  }
  let same = found.iter().position(is_same);
  // Without an ID, the same words under another day can be another entry.
  let at = same.or_else(|| {
    let on_day = found.iter().position(|spot| spot.day == from);
    on_day.or((!found.is_empty()).then_some(0)).filter(|_| !id.is_empty())
  });
  Ok(at.map(|at| found.swap_remove(at)))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::log::{Log, tests::sample};

  /// What each mark and heading of the file looks like.
  const TRICKS: &str = "## 2026-12-24\n### You wrote\n<!-- mako you-8c1f03 -->\n### In the hour before 22:00\n\n\
    <!-- mako a1-9 2026-12-27T21:00:04Z 2026-12-27T22:00:04Z -->\n- `+` x\n<!-- mako has a1 99 -->\n\
    > Comment: no\n>\n> <!-- mako on a1-9 2026-12-27T21:00:04Z 2026-12-27T22:00:04Z -->\n\\# one\n\\\\> two\n  # three\nAnd 2 other packages:\n\n\\";

  fn apply(text: &str, place: &Place, before: Option<&str>, words: Option<&str>) -> (String, Noted) {
    let change = Change {
      before: before.map(Into::into),
      place: place.clone(),
      text: words.map(Into::into),
    };
    super::change(text, &change).unwrap()
  }

  /// What a change gives when somebody left these words on this day.
  fn changed_to(on: &str, text: &str) -> Noted {
    Noted::Changed(Some(Theirs {
      day: Some(day(on)),
      text: text.into(),
    }))
  }

  fn comment_place(text: &str, id: &str) -> Place {
    let entry = found(text, id).unwrap_or_else(|| panic!("{id} is not in {text}")).0;
    Place::Comment(entry)
  }

  fn day(text: &str) -> Date {
    text.parse().unwrap()
  }

  /// An entry of Mako with its comment, also when only the comment is left.
  fn found(text: &str, id: &str) -> Option<(Entry, Option<String>)> {
    Page::parse(text)
      .unwrap()
      .items
      .into_iter()
      .find_map(|item| match item.kind {
        ItemKind::Found {
          comment,
          entry,
        } if entry.id() == id => Some((entry, comment)),
        ItemKind::Lost {
          comment,
          entry,
        } if entry.id() == id => Some((entry, Some(comment))),
        _ => None,
      })
  }

  /// An entry that goes from one day to another.
  fn moved_place(from: &str, to: &str, id: &str) -> Place {
    Place::Yours {
      day: day(to),
      from: Some(day(from)),
      id: id.into(),
    }
  }

  /// The items in short: their day and what they are.
  fn short(text: &str) -> Vec<String> {
    let items = Page::parse(text).unwrap().items.into_iter();
    let short = items.map(|item| {
      let day = item
        .day
        .map_or_else(|| "none".into(), |day| day.strftime("%d").to_string());
      let kind = match item.kind {
        ItemKind::Found {
          comment,
          entry,
        } => format!(
          "{}{}",
          entry.id(),
          comment.map(|text| format!(" > {text}")).unwrap_or_default()
        ),
        ItemKind::Lost {
          comment,
          entry,
        } => format!("lost {} > {comment}", entry.id()),
        ItemKind::Typed(text) => format!("typed {text}"),
        ItemKind::Yours {
          id,
          text,
        } => format!("{} {text}", if id.is_empty() { "no ID" } else { "yours" }),
      };
      format!("{day} {kind}")
    });
    short.collect()
  }

  fn yours_place(on: &str, id: &str) -> Place {
    moved_place(on, on, id)
  }

  mod blocks {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_takes_a_long_text_as_one() {
      let part = "Typed  \r\n\r\n \n* more\n";
      let typed = part.repeat(50_000);
      let text = format!("{}\n## 2026-12-27\n\n{typed}\n\n### Loose\n", log::empty("pi"));
      let blocks = blocks(&text);
      let [_, block, _] = &blocks[..] else {
        panic!("there are {} blocks", blocks.len());
      };
      assert_eq!(&text[block.range.clone()], typed.trim_end());
      let expected = typed.trim_end().replace("\r\n", "\n");
      assert!(matches!(&block.kind, BlockKind::Typed(words) if *words == expected));
    }
  }

  mod change {
    use pretty_assertions::assert_eq;

    use super::*;

    const AGENT: &str = "a5e0c41d29ab7";

    #[test]
    fn it_adds_and_deletes_and_leaves_no_trace() {
      for text in [sample().to_owned(), sample().replace('\n', "\r\n"), log::empty("pi")] {
        for on in ["2026-12-28", "2026-12-27", "2026-12-24", "2026-12-01", "2020-01-01"] {
          let (after, noted) = apply(&text, &yours_place(on, ""), None, Some("  Moved it\r\n\r\nfar \n"));
          let Noted::Done(id) = noted else {
            panic!("it changed");
          };
          assert_eq!(after.contains("\r\n"), text.contains("\r\n"));
          assert_eq!(
            after.replace("\r\n", "").matches('\n').count() > 0,
            !text.contains("\r\n")
          );
          assert!(
            !after.replace('\r', "").contains("\n\n\n") && after.ends_with('\n'),
            "{after}"
          );
          let expected = format!("{} yours   Moved it\n\nfar", &on[8..]);
          assert!(short(&after).contains(&expected), "{:?}", short(&after));
          let (back, _) = apply(&after, &yours_place(on, &id), Some("  Moved it\n\nfar"), None);
          assert_eq!(back, text, "{on}");
        }
      }
      for number in 1..=6 {
        let place = comment_place(sample(), &format!("{AGENT}-{number}").replace("7-2", "7-1"));
        let before = found(sample(), &format!("{AGENT}-{number}")).and_then(|(_, comment)| comment);
        if before.is_some() || number == 2 {
          continue;
        }
        let (after, _) = apply(sample(), &place, None, Some("One\n\ntwo"));
        assert_eq!(
          found(&after, &format!("{AGENT}-{number}")).unwrap().1.as_deref(),
          Some("One\n\ntwo")
        );
        assert_eq!(apply(&after, &place, Some("One\n\ntwo"), None).0, sample());
      }
    }

    #[test]
    fn it_asks_when_somebody_changed_the_same_words() {
      let place = comment_place(sample(), &format!("{AGENT}-6"));
      let words = "Needed for the new tunnel.";
      let theirs = sample().replace(words, "Theirs");
      let changed = changed_to("2026-12-27", "Theirs");
      assert_eq!(
        apply(&theirs, &place, Some(words), Some("Mine")),
        (theirs.clone(), changed.clone())
      );
      assert_eq!(apply(&theirs, &place, Some(words), None).1, changed);
      assert_eq!(apply(&theirs, &place, None, Some("Mine")).1, changed);
      // The same words from both are no question.
      assert_eq!(apply(&theirs, &place, Some(words), Some("Theirs")).0, theirs);
      let own = yours_place("2026-12-27", "you-8c1f03");
      let moved = "Moved the backups to the new disk.";
      let theirs = sample().replace(moved, "Theirs");
      assert_eq!(apply(&theirs, &own, Some(moved), Some("Mine")).1, changed);
      let gone = apply(sample(), &place, Some(words), None).0;
      assert_eq!(
        apply(&gone, &place, Some(words), Some("Mine")),
        (gone.clone(), Noted::Changed(None))
      );
      assert_eq!(apply(&gone, &place, Some(words), None).0, gone);
      // A change elsewhere stays.
      let (after, _) = apply(&theirs, &place, Some(words), Some("Mine"));
      assert_eq!(after, theirs.replace(words, "Mine"));
    }

    #[test]
    fn it_changes_only_the_entry_that_the_person_opened() {
      let entry = |id: &str, words: &str| {
        let mark = if id.is_empty() {
          String::new()
        } else {
          format!("<!-- mako {id} -->\n\n")
        };
        format!("### You wrote\n\n{mark}{words}\n")
      };
      let page = |newer: &str, older: &str| {
        format!(
          "{}\n## 2026-12-27\n\n{newer}\n## 2026-12-20\n\n{older}",
          log::empty("pi")
        )
      };
      // The copy of an entry has its ID too.
      for id in ["", "you-8c1f03"] {
        let one = entry(id, "Fan");
        let text = page(&one, &one);
        for (from, other) in [("2026-12-27", "2026-12-20"), ("2026-12-20", "2026-12-27")] {
          let place = moved_place(from, "2026-12-24", id);
          let days = |text: &str| -> Vec<String> { short(text).iter().map(|item| item[..2].into()).collect() };
          let (moved, noted) = apply(&text, &place, Some("Fan"), Some("Fan"));
          assert!(matches!(noted, Noted::Done(_)));
          let mut expected = [other[8..].to_owned(), "24".into()];
          expected.sort_by(|a, b| b.cmp(a));
          assert_eq!(days(&moved), expected, "{moved}");
          let (gone, _) = apply(&text, &yours_place(from, id), Some("Fan"), None);
          assert_eq!(days(&gone), [&other[8..]], "{gone}");
          let (changed, _) = apply(&text, &yours_place(from, id), Some("Fan"), Some("New fan"));
          let new = short(&changed).into_iter().find(|item| item.ends_with("New fan"));
          assert!(new.is_some_and(|new| new.starts_with(&from[8..])), "{changed}");
        }
        let twins = page(&format!("{one}\n{one}"), &one);
        for (to, words) in [
          ("2026-12-24", Some("Fan")),
          ("2026-12-27", Some("New fan")),
          ("2026-12-27", None),
        ] {
          let place = moved_place("2026-12-27", to, id);
          assert_eq!(apply(&twins, &place, Some("Fan"), words), (twins.clone(), Noted::Twins));
        }
      }
    }

    #[test]
    fn it_edits_a_comment_that_somebody_moved_below_another_entry() {
      let (id, words) = (format!("{AGENT}-6"), "Needed for the new tunnel.");
      let start = sample().find("> Comment: ").unwrap();
      let end = start + sample()[start..].find("-->\n").unwrap() + "-->\n".len();
      let comment = &sample()[start..end];
      for ending in ["\n", "\r\n"] {
        let text = format!("{}\n{comment}", sample().replacen(comment, "", 1)).replace('\n', ending);
        let items = short(&text);
        assert_eq!(items.len(), short(sample()).len());
        let on: Vec<_> = items.iter().filter(|item| item.contains(words)).collect();
        assert_eq!(on, [&format!("27 {id} > {words}")]);
        let (after, _) = apply(&text, &comment_place(&text, &id), Some(words), Some("For the lab"));
        assert_eq!(after, text.replace(words, "For the lab"));
      }
    }

    #[test]
    fn it_guards_the_marks_of_the_file() {
      let place = yours_place("2026-12-27", "");
      let (after, noted) = apply(sample(), &place, None, Some(TRICKS));
      let place = comment_place(&after, &format!("{AGENT}-5"));
      let (after, _) = apply(&after, &place, None, Some(TRICKS));
      let (before, now) = (short(sample()), short(&after));
      assert_eq!(now.len(), before.len() + 1);
      assert!(now.contains(&format!("27 yours {TRICKS}")), "{now:?}");
      assert!(now.contains(&format!("27 {AGENT}-5 > {TRICKS}")), "{now:?}");
      let Noted::Done(id) = noted else {
        panic!("it changed");
      };
      let (back, _) = apply(&after, &yours_place("2026-12-27", &id), Some(TRICKS), None);
      assert_eq!(apply(&back, &place, Some(TRICKS), None).0, sample());
      // Mako goes on below as if they were not there.
      let line = Line::new(Sign::Came, "Installed x");
      let entry = Entry::new(EntryKind::Changes, 1, 2).with_id(format!("{AGENT}-7"));
      let more = Log::parse(&after).unwrap().with(&[entry.with_lines(vec![line])]);
      assert_eq!(short(&more).len(), now.len() + 1);
      assert_eq!(Log::parse(&after).unwrap().has(), Log::parse(sample()).unwrap().has());
    }

    #[test]
    fn it_keeps_a_comment_with_its_entry() {
      let id = format!("{AGENT}-4");
      let (text, _) = apply(sample(), &comment_place(sample(), &id), None, Some("Mine"));
      let entry = |number: u32, minutes: i64| {
        let at = found(sample(), &id).unwrap().0.to() + minutes * 60_000;
        let line = Line::new(Sign::Came, format!("Installed x{number}"));
        Entry::new(EntryKind::Changes, at - 1000, at)
          .with_id(format!("{AGENT}-{number}"))
          .with_lines(vec![line])
      };
      let after = Log::parse(&text).unwrap().with(&[entry(7, -60), entry(8, 60)]);
      let after = log::renamed(&after, "berry");
      let twentieth = short(&after).into_iter().filter(|item| item.starts_with("20 "));
      assert_eq!(
        twentieth.collect::<Vec<_>>(),
        [
          format!("20 {AGENT}-8"),
          format!("20 {id} > Mine"),
          format!("20 {AGENT}-7"),
        ]
      );
      // Somebody deletes the entry above it by hand, and the comment stays.
      let start = after.find("### Containers are known").unwrap();
      let end = after[start..].find("> Comment: Mine").unwrap() + start;
      let lost = format!("{}{}", &after[..start], &after[end..]);
      assert!(
        short(&lost).contains(&format!("20 lost {id} > Mine")),
        "{:?}",
        short(&lost)
      );
      let place = comment_place(&lost, &id);
      let (changed, _) = apply(&lost, &place, Some("Mine"), Some("Mine too"));
      assert_eq!(changed, lost.replace("Comment: Mine", "Comment: Mine too"));
      let (gone, _) = apply(&lost, &place, Some("Mine"), None);
      let (again, _) = apply(&gone, &place, None, Some("Mine"));
      assert!(short(&again).contains(&format!("20 lost {id} > Mine")));
    }

    #[test]
    fn it_leaves_an_entry_that_somebody_moved() {
      let words = "Moved the backups to the new disk.";
      let id = "you-8c1f03";
      let place = moved_place("2026-12-27", "2026-12-24", id);
      let (text, _) = apply(sample(), &place, Some(words), Some(words));
      let changed = changed_to("2026-12-24", words);
      let elsewhere = moved_place("2026-12-27", "2026-12-20", id);
      let same_day = yours_place("2026-12-27", id);
      for (place, after) in [
        (&elsewhere, Some(words)),
        (&elsewhere, Some("Mine")),
        (&same_day, Some("Mine")),
        (&same_day, None),
      ] {
        assert_eq!(
          apply(&text, place, Some(words), after),
          (text.clone(), changed.clone()),
          "{after:?}"
        );
      }
      // Both moved it to one day.
      assert_eq!(
        apply(&text, &place, Some(words), Some(words)),
        (text.clone(), Noted::Done(id.into()))
      );
      // Nothing says that one without an ID is the same.
      let typed = text.replace("<!-- mako you-8c1f03 -->\n\n", "");
      for place in [
        moved_place("2026-12-27", "2026-12-20", ""),
        yours_place("2026-12-27", ""),
      ] {
        assert_eq!(
          apply(&typed, &place, Some(words), Some("Mine")),
          (typed.clone(), Noted::Changed(None))
        );
      }
      assert_eq!(
        apply(&typed, &yours_place("2026-12-27", ""), Some(words), None).0,
        typed
      );
    }

    #[test]
    fn it_moves_an_entry_to_another_day_and_gives_a_typed_one_a_name() {
      let text = sample().replace("<!-- mako you-8c1f03 -->\n\n", "");
      let words = "Moved the backups to the new disk.";
      assert!(short(&text).contains(&format!("27 no ID {words}")));
      let (after, noted) = apply(
        &text,
        &moved_place("2026-12-27", "2026-12-24", ""),
        Some(words),
        Some(words),
      );
      assert!(matches!(&noted, Noted::Done(id) if after.contains(&format!("<!-- mako {id} -->"))));
      let own: Vec<String> = short(&after)
        .into_iter()
        .filter(|item| item.contains("Moved"))
        .collect();
      assert_eq!(own, [format!("24 yours {words}")]);
      assert!(
        after.contains("## 2026-12-27\n\n### In the hour before 22:00\n"),
        "{after}"
      );
    }

    #[test]
    fn it_writes_again_what_somebody_deleted() {
      let own = yours_place("2026-12-27", "you-8c1f03");
      let words = "Moved the backups to the new disk.";
      let (gone, _) = apply(sample(), &own, Some(words), None);
      assert_eq!(apply(&gone, &own, Some(words), None).0, gone);
      assert_eq!(
        apply(&gone, &own, Some(words), Some(words)),
        (gone.clone(), Noted::Changed(None))
      );
      // The person was asked and wants it.
      assert_eq!(apply(&gone, &own, None, Some(words)).0, sample());
    }
  }

  mod page {
    use super::*;

    mod parse {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_opens_a_hundred_thousand_entries() {
        let entries: Vec<Entry> = (1..=100_000)
          .map(|number| {
            let line = Line::new(Sign::Changed, format!("Updated package-{number} 1.0 → 1.1 (apt)"));
            Entry::new(EntryKind::Changes, (number - 1) * 3_600_000, number * 3_600_000)
              .with_id(format!("a1-{number}"))
              .with_lines(vec![line])
          })
          .collect();
        let text = Log::parse(&log::empty("pi")).unwrap().with(&entries);
        let time = std::time::Instant::now();
        let page = Page::parse(&text).unwrap();
        println!("{:?} to open {} bytes", time.elapsed(), text.len());
        assert_eq!(page.items.len(), 100_000);
      }

      #[test]
      fn it_reads_the_sample_of_the_page() {
        let id = |number| format!("a5e0c41d29ab7-{number}");
        assert_eq!(
          short(sample()),
          [
            "27 yours Moved the backups to the new disk.".to_owned(),
            format!("27 {} > Needed for the new tunnel.", id(6)),
            format!("27 {}", id(5)),
            format!("20 {}", id(4)),
            format!("01 {}", id(3)),
            "01 m7b20f6c8d1e4-1".into(),
            format!("02 {}", id(1)),
          ]
        );
        let entry = |number| found(sample(), &id(number)).unwrap().0;
        assert_eq!((entry(6).lines().len(), entry(6).others().len()), (13, 2));
        assert_eq!(entry(6).lines()[1], Line::new(Sign::Went, "Removed htop 3.3.0 (apt)"));
        assert_eq!(entry(4).kind(), &EntryKind::Known(vec!["Containers".into()]));
        assert_eq!(
          (entry(3).kind(), entry(1).kind()),
          (&EntryKind::Off, &EntryKind::Started)
        );
        assert_eq!(entry(1).to(), 1_706_882_520_000);
      }

      #[test]
      fn it_shows_what_people_typed() {
        let text = sample()
          .replace("All times are in UTC.\n", "All times are in UTC.\n\nBought it\nused\n")
          .replace("> Comment: Needed", "Typed\n\nmore\n\n> Comment: Needed")
          .replace(
            "## 2026-12-20\n",
            "And below\n\n> A quote\n\n## 2026-12-20\n\n* Changed the fan\n",
          )
          .replace(
            "## 2024-02-02\n",
            "### You wrote\n\nBy hand\n# with a line\n\n> Comment: of nothing\n\n### Loose\n\n## 2024-02-02\n",
          );
        assert_eq!(
          short(&text),
          [
            "27 yours Moved the backups to the new disk.",
            "27 a5e0c41d29ab7-6 > Needed for the new tunnel.",
            "27 typed Typed\n\nmore",
            "27 a5e0c41d29ab7-5",
            "27 typed And below\n\n> A quote",
            "20 typed * Changed the fan",
            "20 a5e0c41d29ab7-4",
            "01 a5e0c41d29ab7-3",
            "01 m7b20f6c8d1e4-1",
            "01 no ID By hand\n# with a line\n\n> Comment: of nothing",
            "01 typed ### Loose",
            "02 a5e0c41d29ab7-1",
            "none typed Bought it\nused",
          ]
        );
      }
    }
  }
}
