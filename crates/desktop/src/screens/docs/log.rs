//! What changed on a host and when, newest first.

mod changes;
mod picker;

use std::{
  collections::{HashMap, HashSet},
  fmt::{self, Display, Formatter},
  sync::Arc,
  time::{Duration, Instant},
};

use gpui_kit::{
  AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement,
  IntoElement, ListOffset, ParentElement, Rgba, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Task,
  TestSupportExt, Window,
  base::input::InputEvent,
  component::input::{Input, InputState},
  div,
  prelude::FluentBuilder,
  px, relative,
};
use jiff::civil::Date;
use mako_config::{Clock, DocsTab, SourceType};
use mako_docs::{Item, ItemKind, Page, Problem, Stamp};
use mako_model::{Entry, EntryKind, Line, Sign};
use mako_monitor::{Fetched, HostState, LogOf};

use super::{
  DocsState, LogPlace,
  entries::{Undo, Writing},
  notes::reason,
};
use crate::{
  app::Mako,
  format::{self, local_day},
  long_page::{self, LongPage},
  palette::Palette,
  screens::Screen,
  widget::{arrows, button, heading, panel_header},
};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// How often Mako looks for a change to the file while the log shows.
const EVERY: Duration = Duration::from_secs(2);
/// How many folded changes show at first, and how many more with each press.
const FOLD: usize = 50;
/// The longest time between two looks that is still an hour, since a look can start late.
const HOUR_MS: i64 = 65 * 60 * 1000;
/// How many entries an agent sends before Mako says how that goes.
const MANY: usize = 100;
/// How many of the packages that nobody chose have their name in the sentence about them.
const NAMED: usize = 4;
/// The longest time between two looks that needs no reason.
const SHORT_MS: i64 = 90 * 60 * 1000;
/// How many entries show at first, and how many more with each press.
const STEP: usize = 100;

/// What the user looks for in the log.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Find {
  kind: Kind,
  of: Option<LogOf>,
  /// In small letters.
  words: String,
}

impl Find {
  fn fits(&self, line: &Line) -> bool {
    (self.kind == Kind::All || self.kind == Kind::of(line.text())) && self.has(line.text())
  }

  fn has(&self, text: &str) -> bool {
    self.words.is_empty() || text.to_lowercase().contains(&self.words)
  }

  /// How many changes of this it finds.
  fn hits(&self, thing: &Thing) -> usize {
    let takes_yours = matches!(self.kind, Kind::All | Kind::Yours);
    match &thing.item.kind {
      ItemKind::Found {
        entry, ..
      } => {
        if self.is_whole(thing) {
          return 1;
        }
        let lines = entry.lines().iter().chain(entry.others());
        lines.filter(|line| self.fits(line)).count()
      }
      ItemKind::Lost {
        comment, ..
      } => usize::from(takes_yours && self.has(comment)),
      ItemKind::Typed(text) => usize::from(self.kind == Kind::All && self.has(text)),
      ItemKind::Yours {
        text, ..
      } => usize::from(takes_yours && self.has(text)),
    }
  }

  /// Whether this finds the comment on an entry. Then all of the entry shows.
  fn is_whole(&self, thing: &Thing) -> bool {
    let ItemKind::Found {
      comment: Some(comment),
      ..
    } = &thing.item.kind
    else {
      return false;
    };
    match self.kind {
      Kind::All => !self.words.is_empty() && self.has(comment),
      Kind::Yours => self.has(comment),
      _ => false,
    }
  }

  /// Whether this lets the entry through.
  fn lets_in(&self, thing: &Thing) -> bool {
    self.of.as_ref().is_none_or(|of| *of == *thing.key.log) && (!self.narrows() || self.hits(thing) > 0)
  }

  fn narrows(&self) -> bool {
    self.kind != Kind::All || !self.words.is_empty()
  }
}

/// What tells an entry from all others, also after its file changed. Two logs can have entries of the same name.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Key {
  pub(super) log: Arc<LogOf>,
  pub(super) name: SharedString,
}

impl Display for Key {
  fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
    self.name.fmt(formatter)
  }
}

/// What the log can be narrowed to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Kind {
  #[default]
  All,
  Apps,
  Containers,
  Facts,
  Ports,
  Software,
  Yours,
}

impl Kind {
  /// What a change is about, by the words that Mako starts it with.
  fn of(change: &str) -> Self {
    let starts = |words: &[&str]| words.iter().any(|word| change.starts_with(word));
    if starts(&["Installed ", "Removed ", "Set back ", "Updated "]) {
      Self::Software
    } else if starts(&["Container "]) {
      Self::Containers
    } else if starts(&["Port "]) {
      Self::Ports
    } else if starts(&["App "]) {
      Self::Apps
    } else {
      Self::Facts
    }
  }

  /// The kinds that a source can give.
  const fn of_source(source: SourceType) -> &'static [Self] {
    match source {
      SourceType::TrueNas => &[Self::All, Self::Apps, Self::Facts, Self::Yours],
      _ => &[
        Self::All,
        Self::Software,
        Self::Containers,
        Self::Ports,
        Self::Facts,
        Self::Yours,
      ],
    }
  }

  const fn label(self) -> &'static str {
    match self {
      Self::All => "All",
      Self::Apps => "Apps",
      Self::Containers => "Containers",
      Self::Facts => "Facts",
      Self::Ports => "Ports",
      Self::Software => "Software",
      Self::Yours => "Yours",
    }
  }
}

pub struct LogScreen {
  pub(super) about: picker::Picker,
  pub(super) add_focus: FocusHandle,
  /// When Mako last asked for the log, and whether the answer is on its way.
  asked: Option<(Instant, bool)>,
  /// The page that it stands on.
  at: LogPlace,
  /// How many entries show.
  count: usize,
  /// The entry that the keyboard is on.
  current: Option<Key>,
  find: Entity<InputState>,
  /// The entry that the user went to by its date.
  found: Option<Key>,
  gap: Option<String>,
  go_to: Entity<InputState>,
  pub(super) hidden: Option<Key>,
  /// How many times the logs of all hosts were joined.
  #[cfg(test)]
  pub(super) joins: usize,
  kind: Kind,
  made: Option<Made>,
  news_label: Option<(Instant, String)>,
  /// The log that is open. On the page of all logs, it is the one that a new entry goes to.
  of: Arc<LogOf>,
  opened: HashMap<Key, usize>,
  pub(super) page: LongPage<Row>,
  picker: picker::Picker,
  /// Why the file cannot be read.
  problem: Option<Problem>,
  /// The entry to go to once the file has it.
  reveal: Option<Key>,
  round: changes::Round,
  row_focus: FocusHandle,
  /// What happened to the words that the user wrote last.
  pub(super) said: Option<String>,
  searching: Option<(Made, Instant)>,
  seen: Option<Read>,
  shown: Shown,
  /// Whether the next log shows at once, since the user changed it.
  takes_next: bool,
  /// Which read of the log this is, so that a late answer of an older one does not count.
  turn: u64,
  /// A log with entries that the user did not see yet, and how many. It waits, so that nothing moves.
  pub(super) undo: Option<Undo>,
  visit: Option<(Arc<Thing>, Option<Key>)>,
  waiting: Option<(Read, usize)>,
  pub(super) writing: Option<Writing>,
}

impl LogScreen {
  pub fn new(at: LogPlace, window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let placeholder = if at == LogPlace::Changes {
      "Search every log"
    } else {
      "Search the log"
    };
    let find = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    let go_to = cx.new(|cx| InputState::new(window, cx).placeholder("27 Dec 2026"));
    cx.subscribe(&find, move |this, _, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change) {
        if at == LogPlace::Changes {
          this.docs.changes.reset_filter();
        }
        cx.notify();
      }
    })
    .detach();
    cx.subscribe(&go_to, move |this, field, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. })
        && let Some(day) = format::read_day(&field.read(cx).value(), today())
      {
        this.docs.log_on_mut(at).go_to_day(day, cx);
        cx.notify();
      }
    })
    .detach();
    Self {
      about: picker::Picker::new(true, window, cx),
      add_focus: cx.focus_handle().tab_index(0).tab_stop(true),
      asked: None,
      at,
      count: STEP,
      current: None,
      find,
      found: None,
      gap: None,
      go_to,
      hidden: None,
      #[cfg(test)]
      joins: 0,
      kind: Kind::All,
      made: None,
      news_label: None,
      of: Arc::new(match at {
        LogPlace::Changes => LogOf::Lab,
        LogPlace::Host => LogOf::Host(String::new()),
      }),
      opened: HashMap::new(),
      page: LongPage::new(cx),
      picker: picker::Picker::new(false, window, cx),
      problem: None,
      reveal: None,
      round: changes::Round::default(),
      row_focus: cx.focus_handle().tab_index(0).tab_stop(true),
      said: None,
      searching: None,
      seen: None,
      shown: Shown::default(),
      takes_next: false,
      turn: 0,
      undo: None,
      visit: None,
      waiting: None,
      writing: None,
    }
  }

  pub(super) fn clear_outline(&mut self) -> bool {
    self.gap.is_none() && self.found.take().is_some()
  }

  /// Puts the keyboard on this entry.
  pub(super) fn focus_row(&mut self, key: Key, window: &mut Window, cx: &mut App) {
    self.set_current(key);
    self.take_focus(window, cx);
  }

  /// Brings the rows up to date with the file and the search.
  pub fn follow(&mut self, cx: &App) {
    if let Some((things, made)) = self.prepare(cx) {
      let (rows, shown) = rows(&things, &made);
      self.page.set_rows(rows);
      self.shown = shown;
      self.made = Some(made);
    }
  }

  /// Reads the log again from the start, as after a change of folder.
  pub fn forget(&mut self) {
    self.asked = None;
    self.round = changes::Round::default();
    self.turn += 1;
    self.made = None;
    self.searching = None;
    self.hidden = None;
    self.news_label = None;
    self.problem = None;
    self.seen = None;
    self.waiting = None;
  }

  /// Whether it shows this log now. A late answer about another one is no news here.
  pub(super) fn has(&self, log: &LogOf) -> bool {
    self.at == LogPlace::Changes || *self.of == *log
  }

  pub(super) fn has_form_row(&self) -> bool {
    self.page.rows().iter().any(|row| {
      matches!(
        row,
        Row::Thing {
          form: Some(_),
          ..
        }
      )
    })
  }

  /// The entry that the keyboard is on, or the first one.
  pub(super) fn here(&self) -> Option<Arc<Thing>> {
    let rows = self.page.rows();
    let key = self.current.as_ref().or_else(|| first(rows))?;
    rows.iter().find_map(|row| match row {
      Row::Thing {
        thing, ..
      } if thing.key == *key => Some(thing.clone()),
      _ => None,
    })
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    let is_writing = self
      .writing
      .as_ref()
      .is_some_and(|writing| writing.is_typing(window, cx));
    is_writing
      || self.about.is_typing(window, cx)
      || self.picker.is_typing(window, cx)
      || [&self.find, &self.go_to]
        .iter()
        .any(|field| field.focus_handle(cx).is_focused(window))
  }

  pub const fn is_writing(&self) -> bool {
    self.writing.is_some()
  }

  /// The log that is open.
  pub(super) fn log(&self) -> Arc<LogOf> {
    if self.at == LogPlace::Changes {
      Arc::new(self.picker.of.clone().unwrap_or(LogOf::Lab))
    } else {
      self.of.clone()
    }
  }

  /// Turns to the log of another host, from its top.
  pub fn open(&mut self, host: &str, window: &mut Window, cx: &mut App) {
    let of = LogOf::Host(host.to_owned());
    if *self.of != of {
      self.of = Arc::new(of);
      self.forget();
    }
    if let Some((read, _)) = self.waiting.take() {
      self.seen = Some(read);
    }
    self.count = STEP;
    self.current = None;
    self.found = None;
    self.reveal = None;
    self.said = None;
    self.undo = None;
    self.visit = None;
    self.gap = None;
    self.writing = None;
    self.kind = Kind::All;
    self.opened.clear();
    self.stop_search(window, cx);
    self.go_to.update(cx, |field, cx| field.set_value("", window, cx));
    self.page.reset();
  }

  /// Brings the entry with the open form into view.
  pub(super) fn reveal_form(&self) {
    let has_form = |row: &Row| {
      matches!(
        row,
        Row::Thing {
          form: Some(_),
          ..
        }
      )
    };
    if let Some(row) = self.page.rows().iter().position(has_form) {
      self.page.state().scroll_to_reveal_item(row + 1);
    }
  }

  pub fn search(&self, window: &mut Window, cx: &mut App) {
    self.page.reset();
    self.find.update(cx, |find, cx| find.focus(window, cx));
  }

  /// Makes this the entry that the keyboard comes to in the log.
  pub(super) fn set_current(&mut self, key: Key) {
    self.current = Some(key);
  }

  pub fn stop_search(&self, window: &mut Window, cx: &mut App) {
    if !self.find.read(cx).value().is_empty() {
      self.find.update(cx, |find, cx| find.set_value("", window, cx));
    }
  }

  pub(super) fn take_focus(&self, window: &mut Window, cx: &mut App) {
    window.focus(&self.row_focus, cx);
  }

  /// Whether new entries wait for the user to ask for them.
  pub fn waiting(&self) -> usize {
    self.waiting.as_ref().map_or(0, |(_, count)| *count)
  }

  fn finding(&self, cx: &App) -> Find {
    Find {
      kind: self.kind,
      of: self.picker.of.clone(),
      words: self.find.read(cx).value().trim().to_lowercase(),
    }
  }

  fn form(&self) -> Option<(Key, FocusHandle)> {
    let writing = self.writing.as_ref()?;
    Some((writing.key()?, writing.form().clone()))
  }

  /// Goes to the newest entry on this day or before it that the search lets through, or else to the oldest one.
  fn go_to_day(&mut self, day: Date, cx: &App) {
    if self.at == LogPlace::Changes && self.searching.is_some() {
      return;
    }
    self.follow(cx);
    let (Some(read), Some(made)) = (&self.seen, &self.made) else {
      return;
    };
    let is_there = |thing: &Arc<Thing>| thing.day.is_some_and(|at| at <= day) && made.find.lets_in(thing);
    let last = read
      .things
      .iter()
      .rposition(|thing| thing.day.is_some() && made.find.lets_in(thing));
    if let Some(at) = read.things.iter().position(is_there).or(last) {
      let key = read.things[at].key.clone();
      self.gap = read.things[at]
        .day
        .filter(|found| *found != day && self.at == LogPlace::Changes)
        .map(|found| {
          let date = short_day(day, made.today);
          if found > day {
            format!("No log goes back to {date}. This is the start of the oldest one.")
          } else {
            format!(
              "Nothing on {date}. This is the entry before it, of {}.",
              short_day(found, made.today)
            )
          }
        });
      self.found = Some(key.clone());
      self.show(&key, at);
    } else if self.at == LogPlace::Changes {
      self.gap = Some("Nothing to go to: no entry fits what you chose.".into());
    }
  }

  fn prepare(&mut self, cx: &App) -> Option<(Things, Made)> {
    let find = self.finding(cx);
    if self.searching.as_ref().is_none_or(|(made, _)| made.find != find)
      && self.made.as_ref().is_none_or(|made| made.find != find)
      && let Some((read, _)) = self.waiting.take()
    {
      if self.at == LogPlace::Changes {
        self.news_label = None;
        self.take_changes(read.things, &HashSet::new(), cx);
      } else {
        self.wait_with(read, &find);
      }
    }
    let Some(read) = &self.seen else {
      self.made = None;
      self.shown = Shown::default();
      self.page.set_rows(Vec::new());
      return None;
    };
    let made = Made {
      changes: self.at == LogPlace::Changes,
      count: self.count,
      find,
      form: self.form(),
      opened: self.opened.clone(),
      things: Arc::as_ptr(&read.things) as usize,
      today: today(),
    };
    if self.made.as_ref() == Some(&made) {
      return None;
    }
    Some((read.things.clone(), made))
  }

  fn reveal_saved(&mut self, cx: &App) {
    let seen = self.seen.as_ref().map(|seen| seen.things.clone()).unwrap_or_default();
    if let Some(key) = &self.reveal
      && let Some(at) = seen.iter().position(|thing| thing.key == *key)
    {
      let key = key.clone();
      self.reveal = None;
      if self.at == LogPlace::Changes && !self.finding(cx).lets_in(&seen[at]) {
        self.hidden = Some(key);
        self.page.reset();
      } else {
        self.show(&key, at);
      }
    }
  }

  /// Scrolls to an entry that is this far down the log.
  fn show(&mut self, key: &Key, at: usize) {
    self.count = self.count.max(at + 1);
    self.current = Some(key.clone());
    let Some(read) = &self.seen else {
      return;
    };
    let mut made = self.made.clone().unwrap_or_else(|| Made {
      changes: self.at == LogPlace::Changes,
      count: self.count,
      find: Find::default(),
      form: self.form(),
      opened: self.opened.clone(),
      things: 0,
      today: today(),
    });
    made.form = self.form();
    made.count = self.count;
    made.things = Arc::as_ptr(&read.things) as usize;
    let (rows, shown) = rows(&read.things, &made);
    self.page.set_rows(rows);
    self.shown = shown;
    self.made = Some(made);
    let rows = self.page.rows();
    if let Some(row) = rows.iter().position(|row| is_key(row, key)) {
      // The day above it says when it was.
      let row = row
        .checked_sub(1)
        .filter(|above| matches!(rows[*above], Row::Day(_)))
        .unwrap_or(row);
      self.page.state().scroll_to(ListOffset {
        item_ix: row + 1,
        offset_in_item: px(0.0),
      });
    }
  }

  /// Moves the keyboard to the next entry, or to the one before.
  fn step(&mut self, by: isize, window: &mut Window, cx: &mut App) -> bool {
    let rows = self.page.rows();
    let things: Vec<(usize, &Key)> = rows
      .iter()
      .enumerate()
      .filter_map(|(at, row)| match row {
        Row::Thing {
          thing, ..
        } => Some((at, &thing.key)),
        _ => None,
      })
      .collect();
    let now = things.iter().position(|(_, key)| Some(*key) == self.current.as_ref());
    let is_there = self.row_focus.is_focused(window);
    let next = match now {
      Some(now) if is_there => now.checked_add_signed(by),
      Some(now) => Some(now),
      None => Some(0),
    };
    let Some(next) = next else {
      // Above the first entry is the top of the page.
      self.page.reset();
      return false;
    };
    let Some((row, key)) = things.get(next) else {
      return true;
    };
    let row = *row;
    self.current = Some((*key).clone());
    self.page.state().scroll_to_reveal_item(row + 1);
    window.focus(&self.row_focus, cx);
    true
  }

  /// Takes what Mako read from the file.
  fn take(&mut self, read: Result<Option<Read>, Problem>, is_fetching: bool, cx: &App) {
    let read = match read {
      Ok(Some(read)) => read,
      Ok(None) => return,
      Err(problem) => {
        self.problem = Some(problem);
        self.seen = None;
        self.waiting = None;
        return;
      }
    };
    self.problem = None;
    let takes_next = std::mem::take(&mut self.takes_next);
    let is_first = self.seen.as_ref().is_some_and(Read::is_before_docs);
    if takes_next || is_fetching || is_first {
      self.waiting = None;
      self.seen = Some(read);
    } else {
      self.wait_with(read, &self.finding(cx));
    }
    self.reveal_saved(cx);
  }

  /// Keeps a log back while it has new entries that the search lets through, and shows it at once when it has none.
  fn wait_with(&mut self, read: Read, find: &Find) {
    let count = self
      .seen
      .as_ref()
      .map_or(0, |seen| news(&seen.things, &read.things, find));
    if count > 0 {
      self.waiting = Some((read, count));
    } else {
      self.waiting = None;
      self.seen = Some(read);
    }
  }

  #[cfg(test)]
  pub(super) const fn asked(&self) -> Option<(Instant, bool)> {
    self.asked
  }

  #[cfg(test)]
  pub(super) fn has_read_no_docs(&self) -> bool {
    let is_reading = self.asked.is_none_or(|(_, is_reading)| is_reading);
    let is_empty = match self.at {
      LogPlace::Changes => self.round.has_host_without_docs(),
      LogPlace::Host => self.seen.as_ref().is_some_and(Read::is_before_docs),
    };
    !is_reading && is_empty
  }

  #[cfg(test)]
  pub fn current(&self) -> Option<String> {
    self.current.as_ref().map(ToString::to_string)
  }

  #[cfg(test)]
  pub fn opened(&self, key: &str) -> Option<usize> {
    let mut opened = self.opened.iter();
    opened.find_map(|(opened, count)| (opened.name == key).then_some(*count))
  }
}

/// What the rows are made of.
#[derive(Clone, Debug, PartialEq)]
struct Made {
  changes: bool,
  count: usize,
  find: Find,
  /// The entry that has the open form, and the focus of that.
  form: Option<(Key, FocusHandle)>,
  opened: HashMap<Key, usize>,
  things: usize,
  today: Date,
}

impl Mako {
  /// Whether the user can write in this log now.
  pub(super) fn can_write_log(&self, log: &LogOf) -> bool {
    let docs = &self.docs_folder.now;
    let problem = match log {
      LogOf::Host(host) => docs.hosts.get(host).and_then(|docs| docs.problem.as_ref()),
      LogOf::Lab => docs.lab.problem.as_ref(),
    };
    let is_blocked = problem.and_then(unwritten).is_some();
    !is_blocked && !self.docs_folder.has_folder_problem()
  }

  pub(super) fn cannot_write(&self, of: &LogOf) -> Option<String> {
    let log = &self.docs.changes;
    if self.settings.docs().is_none() {
      return Some("Pick a docs folder first.".into());
    }
    if let LogOf::Host(name) = of
      && !self.settings.hosts().iter().any(|host| host.name() == name)
    {
      return Some("Pick what it is about.".into());
    }
    if let Some(problem) = log
      .problem
      .as_ref()
      .or(self.docs_folder.now.problem.as_ref())
      .or(log.round.problems.get(of))
    {
      return Some(format::sentence(&reason(problem)));
    }
    (!self.can_write_log(of)).then(|| "This log may not be written.".into())
  }

  /// Reads the log that shows when its file changed. The answer comes later, since a share can be slow.
  pub(crate) fn follow_log(&mut self, cx: &mut Context<Self>) {
    if self.shows_log(LogPlace::Changes) {
      return self.follow_changes(cx);
    }
    let log = &self.docs.log;
    let now = cx.background_executor().now();
    let is_due = log
      .asked
      .is_none_or(|(at, is_waiting)| !is_waiting && now.duration_since(at) >= EVERY);
    let Screen::Host(host) = &self.screen else {
      return;
    };
    if !is_due || !self.shows_log(LogPlace::Host) || self.settings.docs().is_none() {
      return;
    }
    let host = host.clone();
    let log = &mut self.docs.log;
    log.asked = Some((now, true));
    log.turn += 1;
    let turn = log.turn;
    let latest = log.waiting.as_ref().map(|(read, _)| read).or(log.seen.as_ref());
    let stamp = latest.map(|read| read.stamp);
    let (monitor, of) = (self.monitor.clone(), log.log());
    let reading = cx.background_executor().spawn(async move {
      monitor.log(&of, stamp).map(|read| {
        read.map(|(stamp, page)| Read {
          stamp,
          things: things(&of, page),
        })
      })
    });
    cx.spawn(async move |this, cx| {
      let read = reading.await;
      let _ = this.update(cx, |this, cx| {
        // Any other answer is of a host that the user left, of another folder, or from before a change of the user.
        if this.docs.log.turn == turn && this.docs.log.asked.is_some() {
          this.docs.log.asked = Some((cx.background_executor().now(), false));
          let is_fetching = this.fetched(&host).is_some_and(|fetched| !fetched.is_done);
          this.docs.log.take(read, is_fetching, cx);
          this.docs.log.arrive(cx);
          cx.notify();
        }
      });
    })
    .detach();
  }

  /// What is above the entries.
  pub(super) fn log_head(&self, host: &HostState, state: &DocsState, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let log = &self.docs.log;
    let name = host.host().name();
    let head = div().child(panel_header(palette).child(heading("Change log", 13.0, palette)));
    if self.settings.docs().is_none() {
      return head.child(self.docs_first_use(cx));
    }
    let head = head.children(self.docs_folder.has_folder_problem().then(|| {
      let problems = self.docs_problems(cx).into_iter();
      div().children(problems.map(|problem| problem.mt(px(16.0)).mx(px(20.0)).test_support()))
    }));
    let state_box = state.blank.as_ref().map(|(title, body)| {
      let last = host.look().is_some().then(|| self.last_look(host));
      let body = format!("{body} {}", last.unwrap_or_default());
      notice("log-state", title, body.trim(), palette.line, palette.strong).test_support()
    });
    if let Some(problem) = &log.problem {
      let (title, body) = unread(name, problem);
      let is_question = *problem == Problem::Unanswered;
      return head
        .children(state_box)
        .when(!self.docs_folder.has_folder_problem(), |head| {
          head.child(
            notice("log-problem", &title, &body, palette.warn, palette.warn)
              .when(is_question, |notice| {
                notice.child(
                  button("docs-answer", "Open Servers", palette)
                    .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Servers, window, cx)))
                    .child("Open Servers")
                    .test_support(),
                )
              })
              .test_support(),
          )
        })
        .child(div().h(px(16.0)));
    }
    let head = head.when(log.found.is_none(), |head| {
      head.children(log.gap.as_ref().map(|_| {
        notice(
          "log-gone",
          "The entry you came for is no longer in this log",
          "It was deleted meanwhile. The log shows the day it was on.",
          palette.warn,
          palette.strong,
        )
        .test_support()
      }))
    });
    let looks = if host.host().source() == SourceType::Agent {
      "every hour, also while Mako is closed"
    } else {
      "only while it is open"
    };
    let count = self.log_count(looks, cx);
    let is_empty = log
      .seen
      .as_ref()
      .is_some_and(|read| read.things.iter().all(|thing| is_mark(thing)));
    let docs = self.docs_folder.now.hosts.get(name);
    let unwritten = docs.and_then(|docs| docs.problem.as_ref()).and_then(unwritten);
    let failure = docs.and_then(|docs| docs.agent_failure.as_ref());
    head
      .child(
        div()
          .border_b_2()
          .border_color(palette.grid)
          .flex()
          .flex_wrap()
          .gap_x(px(12.0))
          .gap_y(px(8.0))
          .items_center()
          .px(px(20.0))
          .py(px(12.0))
          .child(
            field(&log.find, "Search the change log", palette)
              .flex_1()
              .min_w(palette.text_width(220.0)).max_w_full(),
          )
          .child(go_to(log, palette)),
      )
      .child(self.log_kinds(LogPlace::Host, Kind::of_source(host.host().source()), cx))
      .children(count.map(|count| {
        div()
          .id("log-count")
          .aria_label(count.clone())
          .line_height(relative(1.4))
          .pt(px(10.0))
          .px(px(20.0))
          .role(Role::Status)
          .text_color(palette.muted)
          .child(count)
          .test_support()
      }))
      .child(self.log_writer(LogPlace::Host, self.can_write_log(&log.log()), cx))
      .children(state_box)
      .children(unwritten.map(|reason| {
        let title = format!("Mako cannot write the change log of {name}");
        let body = format!(
          "{reason} The entries so far show below. New changes wait in Mako and go into the file once it can be written."
        );
        notice("log-unwritten", &title, &body, palette.warn, palette.warn).test_support()
      }))
      .children(failure.map(|reason| {
        let title = format!("Entries may be missing from the log of {name}");
        let body = missing(reason, self.fetched(name).as_ref());
        notice("log-missing", &title, &body, palette.warn, palette.warn).test_support()
      }))
      .children(self.fetched(name).filter(|fetched| fetched.entries >= MANY).map(|fetched| {
        let text = progress(name, &fetched);
        div()
          .id("log-progress")
          .aria_label(text.clone())
          .border_2()
          .border_color(palette.grid)
          .line_height(relative(1.4))
          .mt(px(12.0))
          .mx(px(20.0))
          .px(px(14.0))
          .py(px(10.0))
          .role(Role::Status)
          .child(text)
          .test_support()
      }))
      .when(is_empty && !log.shown.is_narrowed, |head| {
        let body = format!("Mako looks {looks}, and writes here what is different from the look before.");
        head.child(
          div()
            .id("log-empty")
            .aria_label(format!("No changes yet. {body}"))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .line_height(relative(1.4))
            .px(px(20.0))
            .py(px(24.0))
            .role(Role::Status)
            .child(div().text_color(palette.strong).child("No changes yet"))
            .child(div().text_color(palette.muted).child(body))
            .test_support(),
        )
      })
      .when(log.seen.is_none(), |head| {
        head.child(div().px(px(20.0)).py(px(24.0)).text_color(palette.muted).child("Reading the change log…"))
      })
      .child(div().h(px(8.0)))
  }

  /// The button that shows entries that came while the user reads.
  pub(super) fn log_news(&self, at: LogPlace, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    let palette = &self.palette;
    let log = self.docs.log_on(at);
    let label = match log.waiting() {
      0 => return None,
      _ if at == LogPlace::Changes => log.news_label.as_ref()?.1.clone(),
      1 => "1 new entry. Show it".to_owned(),
      count => format!("{} new entries. Show them", format::count(count)),
    };
    Some(
      div()
        .absolute()
        .map(|bar| match at {
          LogPlace::Changes => bar.top(px(8.0)),
          LogPlace::Host => bar.bottom(px(16.0)),
        })
        .flex()
        .justify_center()
        .left_0()
        .w_full()
        .child(
          button("log-news", label.clone(), palette)
            .bg(palette.wash)
            .border_color(palette.accent)
            .on_click(cx.listener(move |this, _, window, cx| {
              let log = this.docs.log_on_mut(at);
              if let Some((read, _)) = log.waiting.take() {
                log.news_label = None;
                let find = log.finding(cx);
                let known: HashSet<_> = log
                  .seen
                  .iter()
                  .flat_map(|seen| seen.things.iter().map(|thing| &thing.key))
                  .collect();
                let newest = read
                  .things
                  .iter()
                  .enumerate()
                  .find(|(_, thing)| thing.changes().is_some() && !known.contains(&thing.key) && find.lets_in(thing))
                  .map(|(index, thing)| (index, thing.key.clone()));
                log.seen = Some(read);
                if at == LogPlace::Changes
                  && let Some((index, key)) = newest
                {
                  log.found = None;
                  log.show(&key, index);
                } else {
                  log.current = newest.map(|(_, key)| key);
                  log.follow(cx);
                  log.page.reset();
                }
                window.focus(&log.row_focus, cx);
              }
              cx.notify();
            }))
            .px(px(14.0))
            .role(Role::Status)
            .text_color(palette.strong)
            .child(label)
            .test_support(),
        ),
    )
  }

  pub(super) fn log_row(&self, at: LogPlace, index: usize, cx: &Context<Self>) -> AnyElement {
    let palette = &self.palette;
    let log = self.docs.log_on(at);
    let row = log.page.rows().get(index);
    match row {
      None => div().into_any_element(),
      Some(Row::Day(label)) => div()
        .px(px(20.0))
        .child(
          div()
            .id(SharedString::from(format!("log day {label}")))
            .aria_label(label.clone())
            .aria_level(3)
            .border_b_2()
            .border_color(palette.grid)
            .mb(px(6.0))
            .mt(px(16.0))
            .pb(px(4.0))
            .role(Role::Heading)
            .text_color(palette.muted)
            .text_size(palette.text_size(21.0))
            .child(label.clone())
            .test_support(),
        )
        .into_any_element(),
      Some(Row::Older(line)) => div()
        .flex()
        .flex_wrap()
        .gap_x(px(16.0))
        .gap_y(px(8.0))
        .items_center()
        .px(px(20.0))
        .py(px(16.0))
        .child(
          button("log-older", "Show older", palette)
            .on_click(cx.listener(move |this, _, _, cx| {
              this.docs.log_on_mut(at).count += STEP;
              cx.notify();
            }))
            .px(px(14.0))
            .child("Show older")
            .test_support(),
        )
        .child(div().text_color(palette.muted).child(line.clone()))
        .into_any_element(),
      Some(Row::Starts(starts)) => {
        let hosts = starts
          .iter()
          .map(|thing| changes::name(&thing.key.log).to_string())
          .collect::<Vec<_>>();
        let text = format!(
          "The logs of {} hosts start here: {}. Nothing before it is known.",
          hosts.len(),
          hosts.join(", ")
        );
        div()
          .px(px(20.0))
          .py(px(6.0))
          .child(
            div()
              .id(SharedString::from(format!("starts {:?}", starts[0].day)))
              .aria_label(text.clone())
              .role(Role::Note)
              .border_y_2()
              .border_color(palette.line)
              .border_dashed()
              .px(px(12.0))
              .py(px(8.0))
              .text_color(palette.muted)
              .child(text)
              .test_support(),
          )
          .into_any_element()
      }
      Some(Row::Thing {
        find,
        form,
        open,
        thing,
      }) => {
        let row = self.log_thing(at, thing, find.as_deref(), *open, form.is_some(), cx);
        if log.found.as_ref() == Some(&thing.key)
          && let Some(gap) = &log.gap
        {
          return div()
            .child(
              div()
                .id("changes-gap")
                .aria_label(gap.clone())
                .role(Role::Status)
                .px(px(20.0))
                .text_color(palette.muted)
                .child(gap.clone())
                .test_support(),
            )
            .child(row)
            .into_any_element();
        }
        row
      }
    }
  }

  /// What the keyboard does in the log. It returns whether the key was one of its own.
  pub(super) fn press_in_log(&mut self, at: LogPlace, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let can_write = self.settings.docs().is_some()
      && if at == LogPlace::Changes {
        !self.docs_folder.has_folder_problem() && self.docs.changes.problem.is_none()
      } else {
        self.can_write_log(&self.docs.log_on(at).log())
      };
    match key {
      "c" => self.comment_here(at, window, cx),
      "w" if can_write => self.add_entry(at, window, cx),
      "/" | "f" => self.docs.log_on(at).search(window, cx),
      "g" => {
        self.docs.log_on(at).page.reset();
        self
          .docs
          .log_on(at)
          .go_to
          .update(cx, |field, cx| field.focus(window, cx));
      }
      "down" | "j" => {
        self.docs.log_on_mut(at).step(1, window, cx);
      }
      "k" | "up" => {
        if !self.docs.log_on_mut(at).step(-1, window, cx) {
          self.focus_page(window, cx);
        }
      }
      _ => return false,
    }
    true
  }

  /// Reads the log again at once, since the user changed it, and goes to this entry.
  pub(super) fn read_log_now(&mut self, at: LogPlace, key: Option<Key>, cx: &mut Context<Self>) {
    let log = self.docs.log_on_mut(at);
    log.asked = None;
    log.reveal = key;
    log.takes_next = at == LogPlace::Host;
    self.follow_log(cx);
    cx.notify();
  }

  /// Whether the log on this page is what the user sees now.
  pub(super) fn shows_log(&self, at: LogPlace) -> bool {
    match (at, &self.screen) {
      (LogPlace::Changes, Screen::Changes) => true,
      (LogPlace::Host, Screen::Host(name)) => {
        self.docs.shows(DocsTab::Log) && *self.docs.log.of == LogOf::Host(name.clone())
      }
      _ => false,
    }
  }

  fn fetched(&self, host: &str) -> Option<Fetched> {
    self.docs_folder.now.hosts.get(host)?.fetched
  }

  fn log_count(&self, looks: &str, cx: &App) -> Option<String> {
    let log = &self.docs.log;
    let shown = &log.shown;
    log.seen.as_ref()?;
    if shown.is_narrowed {
      let words = log.find.read(cx).value();
      return Some(match (shown.hits, words.trim()) {
        (0, "") => "No change of this kind in this log.".into(),
        (0, words) => format!("No change in this log has \"{words}\" in it."),
        (hits, _) => {
          let hits = counted(hits, "change", "changes");
          let entries = counted(shown.entries, "entry", "entries");
          format!("{hits} in {entries}, from the whole log")
        }
      });
    }
    // An empty log says so further down.
    let entries = (shown.looks > 0).then(|| counted(shown.looks, "entry", "entries"))?;
    let since = shown.since.map(|day| format!(" since {}", short_day(day, today())));
    Some(format!("{entries}{}. Mako looks {looks}.", since.unwrap_or_default()))
  }

  fn log_kinds(&self, at: LogPlace, choices: &'static [Kind], cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let log = self.docs.log_on(at);
    let kinds = choices.iter().map(|kind| {
      let is_on = log.kind == *kind;
      button(
        SharedString::from(format!("log-{}", kind.label())),
        kind.label(),
        palette,
      )
      .aria_toggled(if is_on {
        gpui_kit::Toggled::True
      } else {
        gpui_kit::Toggled::False
      })
      .on_click(cx.listener(move |this, _, _, cx| {
        let log = this.docs.log_on_mut(at);
        log.kind = *kind;
        if at == LogPlace::Changes {
          log.reset_filter();
        }
        cx.notify();
      }))
      .text_size(palette.text_size(18.0))
      .when(is_on, |button| {
        button
          .bg(palette.wash)
          .border_color(palette.accent)
          .text_color(palette.strong)
      })
      .child(kind.label())
      .test_support()
    });
    div()
      .id("log-kinds")
      .aria_label("Kinds of change to show")
      .flex()
      .flex_wrap()
      .gap(px(8.0))
      .pt(px(12.0))
      .px(px(20.0))
      .role(Role::Group)
      .children(kinds)
  }

  fn log_thing(
    &self,
    at: LogPlace,
    thing: &Arc<Thing>,
    find: Option<&Find>,
    open: Option<usize>,
    has_form: bool,
    cx: &Context<Self>,
  ) -> AnyElement {
    let palette = &self.palette;
    let clock = self.settings.clock();
    let log = self.docs.log_on(at);
    let is_current = log.current.as_ref().map_or_else(
      || first(log.page.rows()).is_some_and(|key| *key == thing.key),
      |current| *current == thing.key,
    );
    let is_found = log.found.as_ref() == Some(&thing.key);
    let day = thing
      .day
      .map_or_else(|| "No date".to_owned(), |day| day_name(day, today()));
    let ring = palette.strong;
    let key = thing.key.clone();
    let id = match (&*key.log, at) {
      (LogOf::Host(name), LogPlace::Changes) => format!("host {name:?} {key}"),
      (LogOf::Lab, LogPlace::Changes) => format!("lab {key}"),
      _ => key.to_string(),
    };
    let origin = || (at == LogPlace::Changes).then(|| self.change_origin(thing, &id, cx));
    let say_where = |say: String| {
      if at == LogPlace::Changes {
        format!("{}, {say}", changes::name(&key.log))
      } else {
        say
      }
    };
    let article = |say: String| {
      let key = key.clone();
      div()
        .id(SharedString::from(format!("log {id}")))
        .aria_label(say_where(say))
        .border_2()
        .border_color(if is_found { palette.accent } else { palette.panel })
        .flex()
        .flex_col()
        .focus_visible(move |style| style.border_color(ring))
        .gap(px(4.0))
        .line_height(relative(1.4))
        .min_w(px(0.0))
        .on_mouse_down(
          gpui_kit::MouseButton::Left,
          cx.listener({
            let key = key.clone();
            move |this, _, _, _| this.docs.log_on_mut(at).current = Some(key.clone())
          }),
        )
        .px(px(8.0))
        .py(px(8.0))
        .role(Role::Article)
        .when(thing.changes().is_none(), |row| row.children(origin()))
        .when(is_current, |article| article.track_focus(&log.row_focus))
    };
    let outer = div().px(px(10.0)).py(px(2.0));
    let buttons = || {
      if has_form || (at == LogPlace::Changes && self.settings.docs().is_none()) {
        return None;
      }
      let can_write = self.can_write_log(&thing.key.log);
      let row = self.log_buttons(at, thing, can_write, &id, cx)?;
      Some(row.when(!can_write && at == LogPlace::Changes, |row| {
        let why = format!("The log of {} may not be written.", changes::name(&thing.key.log));
        row.child(
          div()
            .id(SharedString::from(format!("log blocked {id}")))
            .aria_label(why.clone())
            .text_color(palette.warn)
            .child(why)
            .test_support(),
        )
      }))
    };
    let form = || has_form.then(|| self.log_form(at, cx)).flatten();
    let small = |text: String| {
      div()
        .text_color(palette.muted)
        .text_size(palette.text_size(18.0))
        .child(text)
    };
    match &thing.item.kind {
      ItemKind::Found {
        comment,
        entry,
      } if *entry.kind() == EntryKind::Changes => {
        let when = when(entry, clock);
        let whole = find.is_some_and(|find| find.is_whole(thing));
        let fits = |line: &&Line| whole || find.is_none_or(|find| find.fits(line));
        let lines: Vec<&Line> = entry.lines().iter().filter(fits).collect();
        let others: Vec<&Line> = entry.others().iter().filter(fits).collect();
        let is_narrowed = find.is_some() && !whole;
        // A search opens the fold with its hits.
        let open = open.or_else(|| (is_narrowed && !others.is_empty()).then_some(FOLD));
        let total = entry.lines().len() + entry.others().len();
        let limit = open.unwrap_or(FOLD).max(FOLD * 2);
        let has_fold = !others.is_empty() && !is_narrowed;
        let fold = fold_words(entry);
        let more = open.map_or(0, |open| others.len().saturating_sub(open));
        let more_lines = lines.len().saturating_sub(limit);
        let toggle = {
          let key = key.clone();
          move |this: &mut Self, cx: &mut Context<Self>| {
            let opened = &mut this.docs.log_on_mut(at).opened;
            if opened.remove(&key).is_none() {
              opened.insert(key.clone(), FOLD);
            }
            cx.notify();
          }
        };
        let press = toggle.clone();
        let list = |part: &'static str| {
          div()
            .id(SharedString::from(format!("{part} {id}")))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .role(Role::List)
        };
        let changes = |lines: &[&Line], count: usize, part: &str| -> Vec<AnyElement> {
          let lines = lines.iter().take(count).enumerate();
          lines
            .map(|(index, line)| change(line, format!("log line {id} {part}{index}"), palette).into_any_element())
            .collect()
        };
        outer
          .child(
            article(format!("{day}, {when}, {}", counted(total, "change", "changes")))
              // Enter opens the fold of the entry in focus. A press of the mouse does not, since it can start a choice of text.
              .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if has_fold && matches!(event, ClickEvent::Keyboard(_)) {
                  press(this, cx);
                }
              }))
              .child(
                div()
                  .flex()
                  .flex_wrap()
                  .gap_x(px(12.0))
                  .gap_y(px(4.0))
                  .items_baseline()
                  .children(origin())
                  .child(div().text_color(palette.strong).child(when))
                  .children(why(entry).map(|why| small(why.into()))),
              )
              .children(
                (!is_narrowed)
                  .then(|| summary(entry))
                  .flatten()
                  .map(|summary| div().max_w_full().child(summary)),
              )
              .when(!lines.is_empty(), |article| {
                article.child(list("log lines").children(changes(&lines, limit, "")))
              })
              .when(has_fold, |article| {
                let mark = if open.is_some() { "▼" } else { "▶" };
                article.child(
                  button(SharedString::from(format!("log fold {id}")), fold.clone(), palette)
                    .aria_expanded(open.is_some())
                    .bg(palette.panel)
                    .border_color(palette.panel)
                    .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx)))
                    .px(px(0.0))
                    .self_start()
                    .text_color(palette.accent_ink)
                    .child(arrows(mark, palette.accent_ink))
                    .child(div().underline().child(fold.clone()))
                    .test_support(),
                )
              })
              .when_some(open.filter(|_| !others.is_empty()), |article, open| {
                article.child(
                  list("log others")
                    .aria_label(fold)
                    .border_color(palette.grid)
                    .border_l_2()
                    .pl(px(12.0))
                    .children(changes(&others, open, "other ")),
                )
              })
              .when(more > 0 || more_lines > 0, |article| {
                let label = format!("Show {FOLD} more of {}", format::count(others.len().max(lines.len())));
                let next = open.unwrap_or(FOLD).max(if more_lines > 0 { limit } else { 0 }) + FOLD;
                let key = key.clone();
                article.child(
                  button(SharedString::from(format!("log more {id}")), label.clone(), palette)
                    .on_click(cx.listener(move |this, _, _, cx| {
                      this.docs.log_on_mut(at).opened.insert(key.clone(), next);
                      cx.notify();
                    }))
                    .px(px(14.0))
                    .self_start()
                    .child(label)
                    .test_support(),
                )
              })
              .map(|article| match comment {
                Some(comment) if !has_form => {
                  article.child(yours("Your comment", comment, palette).mt(px(4.0)).children(buttons()))
                }
                _ => article.children(buttons()),
              })
              .children(form())
              .test_support(),
          )
          .into_any_element()
      }
      ItemKind::Found {
        entry, ..
      } => {
        let text = mark_words(entry, clock);
        div()
          .px(px(20.0))
          .py(px(6.0))
          .child(
            div()
              .id(SharedString::from(format!("log {id}")))
              .aria_label(say_where(text.clone()))
              .border_b_2()
              .border_color(palette.line)
              .border_dashed()
              .border_t_2()
              .line_height(relative(1.4))
              .px(px(12.0))
              .py(px(8.0))
              .role(Role::Note)
              .children(origin())
              .text_color(palette.muted)
              .child(text)
              .test_support(),
          )
          .into_any_element()
      }
      ItemKind::Lost {
        comment,
        entry,
      } => {
        let when = when(entry, clock);
        let label = format!("Your comment on an entry that is no longer in the file ({when})");
        outer
          .child(
            article(format!("{label}: {comment}"))
              .child(yours(&label, comment, palette))
              .test_support(),
          )
          .into_any_element()
      }
      ItemKind::Typed(text) => {
        let label = "Typed into the file, not by Mako";
        let line = || div().border_color(palette.line).border_l_2();
        outer
          .child(
            article(format!("{day}, {label}: {text}"))
              .child(
                line().pl(px(2.0)).child(
                  line()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .px(px(12.0))
                    .child(small(label.into()))
                    .child(div().max_w_full().child(text.clone())),
                ),
              )
              .test_support(),
          )
          .into_any_element()
      }
      ItemKind::Yours {
        text, ..
      } => {
        let first = text.lines().next().unwrap_or_default();
        outer
          .child(
            article(format!("Your entry of {day}: {first}"))
              .map(|article| match form() {
                Some(form) => article.child(form),
                None => article.child(yours("Your entry", text, palette).children(buttons())),
              })
              .test_support(),
          )
          .into_any_element()
      }
    }
  }
}

/// A log from the file.
#[derive(Clone)]
struct Read {
  stamp: Stamp,
  things: Things,
}

impl Read {
  /// Whether the host had no docs in the folder yet, so that what Mako writes there first is no news.
  fn is_before_docs(&self) -> bool {
    self.stamp == Stamp::default()
  }
}

/// A row of the log.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
  Day(SharedString),
  Older(SharedString),
  Starts(Vec<Arc<Thing>>),
  Thing {
    find: Option<Arc<Find>>,
    /// The form that is open in it.
    form: Option<FocusHandle>,
    /// How many of its folded changes show.
    open: Option<usize>,
    thing: Arc<Thing>,
  },
}

impl Row {
  fn identity(&self) -> (Option<&Key>, Option<&SharedString>) {
    match self {
      Self::Day(day) => (None, Some(day)),
      Self::Older(_) => (None, None),
      Self::Starts(starts) => (Some(&starts[0].key), None),
      Self::Thing {
        thing, ..
      } => (Some(&thing.key), None),
    }
  }
}

impl long_page::Row for Row {
  fn kept(old: &[Self], new: &[Self]) -> Option<(usize, usize)> {
    // Two searches can have thousands of hits and none in common.
    let positions: HashMap<_, _> = new.iter().enumerate().map(|(i, row)| (row.identity(), i)).collect();
    old
      .iter()
      .enumerate()
      .find_map(|(i, row)| Some((i, *positions.get(&row.identity())?)))
  }

  fn focus(&self) -> Option<FocusHandle> {
    match self {
      Self::Thing {
        form, ..
      } => form.clone(),
      _ => None,
    }
  }

  fn is_same(&self, other: &Self) -> bool {
    self.identity() == other.identity()
  }
}

/// What one log and one search give.
#[derive(Debug, Default)]
struct Shown {
  /// How many entries have a hit.
  entries: usize,
  hits: usize,
  hosts: usize,
  is_narrowed: bool,
  /// How many looks found a change.
  looks: usize,
  /// The first day that the log knows.
  since: Option<Date>,
}

/// One thing in the log, where the screen has it.
#[derive(Debug, Eq, PartialEq)]
pub struct Thing {
  /// The day of this computer. The file has the day in UTC.
  pub(super) day: Option<Date>,
  pub(super) item: Item,
  pub(super) key: Key,
}

impl Thing {
  /// An entry with changes, or nothing for a line that is none.
  pub(super) fn changes(&self) -> Option<&Entry> {
    match &self.item.kind {
      ItemKind::Found {
        entry, ..
      } if *entry.kind() == EntryKind::Changes => Some(entry),
      _ => None,
    }
  }
}

pub type Things = Arc<Vec<Arc<Thing>>>;

/// The heading of a day.
pub(super) fn day_name(day: Date, today: Date) -> String {
  match day {
    _ if day == today => "Today".into(),
    _ if day.tomorrow().ok() == Some(today) => "Yesterday".into(),
    _ if day.year() == today.year() => day.strftime("%a %-d %b").to_string(),
    _ => day.strftime("%-d %b %Y").to_string(),
  }
}

/// A day inside a sentence, with the year when that is another one.
pub(super) fn short_day(day: Date, today: Date) -> String {
  let style = if day.year() == today.year() {
    "%-d %b"
  } else {
    "%-d %b %Y"
  };
  day.strftime(style).to_string()
}

pub(super) fn today() -> Date {
  local_day(mako_model::now())
}

/// When the look was that found this. No look knows the exact time of a change.
pub(super) fn when(entry: &Entry, clock: &Clock) -> String {
  let (from, to) = (entry.from(), entry.to());
  let time = |at| format::time(at, clock);
  if entry.id().starts_with('a') && to - from <= HOUR_MS {
    return format!("In the hour before {}", time(to));
  }
  let days = [from, to].map(local_day);
  if days[0] == days[1] {
    return format!("Between {} and {}", time(from), time(to));
  }
  let [first, last] = days.map(|day| short_day(day, today()));
  let apart = match (to - from + DAY_MS / 2) / DAY_MS {
    days if to - from < DAY_MS || days < 1 => String::new(),
    1 => ", 1 day apart".into(),
    days => format!(", {days} days apart"),
  };
  format!("Between {first} at {} and {last} at {}{apart}", time(from), time(to))
}

/// One change with its mark. The arrow between two versions is drawn, since the font lacks it.
fn change(line: &Line, id: String, palette: &Palette) -> impl IntoElement + use<> {
  let color = match line.sign() {
    Sign::Came => palette.good,
    Sign::Changed => palette.accent_ink,
    Sign::Went => palette.bad,
  };
  let mark = div()
    .border_2()
    .border_color(color)
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .line_height(relative(1.0))
    .mt(px(5.0))
    .size(px(18.0))
    .text_color(color)
    .text_size(palette.text_size(18.0))
    .when(line.sign() == Sign::Changed, Styled::border_dashed)
    .child(match line.sign() {
      Sign::Went => "-".to_owned(),
      sign => sign.to_string(),
    });
  let text = line.text();
  let words = if text.contains('→') {
    let words = text.split_inclusive(' ').map(|word| {
      if word.trim() == "→" {
        div().flex().items_center().pr(px(8.0)).child(arrows("→", palette.text))
      } else {
        div().max_w_full().child(word.to_owned())
      }
    });
    div().flex().flex_wrap().children(words)
  } else {
    div().child(text.clone())
  };
  div()
    .id(SharedString::from(id))
    .aria_label(text.clone())
    .flex()
    .gap(px(10.0))
    .min_w(px(0.0))
    .role(Role::ListItem)
    .child(mark)
    .child(words.flex_1().min_w(px(0.0)))
    .test_support()
}

fn counted(number: usize, one: &str, more: &str) -> String {
  format!("{} {}", format::count(number), if number == 1 { one } else { more })
}

fn field(entity: &Entity<InputState>, label: &'static str, palette: &Palette) -> Div {
  div().bg(palette.ground).border_2().border_color(palette.line).child(
    Input::new(entity)
      .appearance(false)
      .aria_label(label)
      .h(crate::widget::scaled(40.0))
      .min_h(px(40.0))
      .text_size(palette.text_size(19.0)),
  )
}

/// The entry that the keyboard comes to first.
fn first(rows: &[Row]) -> Option<&Key> {
  rows.iter().find_map(|row| match row {
    Row::Thing {
      thing, ..
    } => Some(&thing.key),
    _ => None,
  })
}

/// What the line says that opens the changes to software that nobody chose.
fn fold_words(entry: &Entry) -> String {
  let count = entry.others().len();
  if entry.lines().is_empty() {
    return format!("Show the {}", counted(count, "package", "packages"));
  }
  format!(
    "and {} {}",
    counted(count, "other package", "other packages"),
    verb(entry.others())
  )
}

fn go_to(log: &LogScreen, palette: &Palette) -> Div {
  div()
    .flex()
    .gap(px(8.0))
    .items_center()
    .text_color(palette.muted)
    .child("Go to")
    .child(
      field(&log.go_to, "Go to a date, such as 27 Dec 2026", palette)
        .w(palette.text_width(160.0))
        .max_w_full(),
    )
}

fn is_driver(package: &str) -> bool {
  let parts = ["driver", "firmware", "nvidia"];
  parts.iter().any(|part| package.contains(part))
}

fn is_kernel(package: &str) -> bool {
  let starts = [
    "kernel-core",
    "kernel-default",
    "linux-image",
    "pve-kernel",
    "proxmox-kernel",
  ];
  let names = [
    "kernel",
    "linux",
    "linux-hardened",
    "linux-lts",
    "linux-virt",
    "linux-zen",
  ];
  starts.iter().any(|start| package.starts_with(start)) || names.contains(&package)
}

fn is_key(row: &Row, key: &Key) -> bool {
  matches!(row, Row::Thing { thing, .. } if thing.key == *key)
}

/// Whether this says something about the log, and not what changed.
fn is_mark(thing: &Thing) -> bool {
  matches!(&thing.item.kind, ItemKind::Found { .. }) && thing.changes().is_none()
}

/// Joins already read logs in Servers order. A host's own page keeps its file order.
fn joined<'a>(logs: impl IntoIterator<Item = &'a Things>) -> Things {
  use std::cmp::Reverse;

  let mut all = Vec::new();
  for (host, log) in logs.into_iter().enumerate() {
    for group in log.chunk_by(|a, b| a.day == b.day) {
      let time = |thing: &Arc<Thing>| match &thing.item.kind {
        ItemKind::Found {
          entry, ..
        }
        | ItemKind::Lost {
          entry, ..
        } => Some(entry.to()),
        _ => None,
      };
      // Text before the first look takes its time. After that it follows the look above it.
      let mut at = group.iter().find_map(time);
      for thing in group {
        at = time(thing).or(at);
        let (rank, when) = match (&*thing.key.log, thing.day, &thing.item.kind) {
          (LogOf::Lab, ..) => (0, None),
          (_, None, _)
          | (
            _,
            _,
            ItemKind::Yours {
              ..
            },
          ) => (1, None),
          _ => (2, at),
        };
        all.push(((Reverse(thing.day), rank, Reverse(when), host), thing.clone()));
      }
    }
  }
  all.sort_by_key(|(key, _)| *key);
  Arc::new(all.into_iter().map(|(_, thing)| thing).collect())
}

/// The words of an entry that is no change.
fn mark_words(entry: &Entry, clock: &Clock) -> String {
  let (from, to) = (
    short_day(local_day(entry.from()), today()),
    short_day(local_day(entry.to()), today()),
  );
  let at = format!("{to} at {}", format::time(entry.to(), clock));
  match entry.kind() {
    EntryKind::Changes => String::new(),
    EntryKind::Known(parts) => {
      let parts = match parts.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => "More parts".into(),
      };
      format!("{parts} are known from {at}. Those that were there then are not listed as new.")
    }
    EntryKind::Off => format!(
      "Docs were turned off on this host from {from} to {to}. The log starts anew on {at}. What changed meanwhile is not \
       listed."
    ),
    EntryKind::Started => format!("The log starts here, on {at}. Nothing before it is known."),
  }
}

/// What an agent that cannot read its own log means for this one. It sends the oldest entries first.
fn missing(reason: &str, fetched: Option<&Fetched>) -> String {
  let rest = "Mako asks again by itself, and this goes once that works.";
  match fetched.filter(|fetched| fetched.entries > 0) {
    Some(fetched) => {
      let last = short_day(local_day(fetched.to), today());
      format!(
        "Its agent stopped part way through its own change log: {} Entries up to {last} are here, newer ones may not \
         be. {rest}",
        format::sentence(reason)
      )
    }
    None => format!(
      "Its agent cannot read its own change log: {} What Mako got before shows below. {rest}",
      format::sentence(reason)
    ),
  }
}

/// How many looks of the new log found something that the search lets through and are not in the old one.
fn news(old: &[Arc<Thing>], new: &[Arc<Thing>], find: &Find) -> usize {
  let old: HashSet<&Key> = old.iter().map(|thing| &thing.key).collect();
  let new = new.iter().filter(|thing| thing.changes().is_some());
  new
    .filter(|thing| !old.contains(&thing.key) && find.lets_in(thing))
    .count()
}

/// A box that says what is wrong, or why there is no log.
fn notice(id: &'static str, title: &str, body: &str, line: Rgba, ink: Rgba) -> Stateful<Div> {
  div()
    .id(id)
    .aria_label(format!("{title}. {body}"))
    .border_2()
    .border_color(line)
    .flex()
    .flex_col()
    .gap(px(6.0))
    .items_start()
    .line_height(relative(1.4))
    .mt(px(12.0))
    .mx(px(20.0))
    .px(px(16.0))
    .py(px(12.0))
    .role(Role::Alert)
    .child(div().max_w_full().text_color(ink).child(title.to_owned()))
    .child(div().max_w_full().child(body.to_owned()))
}

/// The package that a line about software names.
fn package(change: &str) -> &str {
  let rest = ["Installed ", "Removed ", "Set back ", "Updated "]
    .iter()
    .find_map(|word| change.strip_prefix(word));
  rest.unwrap_or(change).split(' ').next().unwrap_or_default()
}

fn progress(name: &str, fetched: &Fetched) -> String {
  let entries = counted(fetched.entries, "entry", "entries");
  if fetched.is_done {
    let back = local_day(fetched.from).strftime("%-d %b %Y");
    return format!("Got {entries} from the agent of {name}, back to {back}.");
  }
  let so_far = local_day(fetched.to).strftime("%B %Y");
  format!(
    "Getting the log from the agent of {name}: up to {so_far} so far, {entries}. You can read while it runs. Newer \
     entries join at the top."
  )
}

/// The rows of a log that fit a search. Without one, only the newest entries show.
fn rows(things: &[Arc<Thing>], made: &Made) -> (Vec<Row>, Shown) {
  let is_narrowed = made.find.narrows();
  let find = is_narrowed.then(|| Arc::new(made.find.clone()));
  let mut hosts = HashSet::new();
  let mut shown = Shown {
    is_narrowed,
    ..Shown::default()
  };
  let mut rows = Vec::new();
  let mut last: Option<Option<Date>> = None;
  let mut start: Option<usize> = None;
  let count = if is_narrowed { things.len() } else { made.count };
  for thing in things {
    let has_form = made.form.as_ref().is_some_and(|(key, _)| *key == thing.key);
    if !has_form && made.find.of.as_ref().is_some_and(|of| *of != *thing.key.log) {
      continue;
    }
    shown.looks += usize::from(thing.changes().is_some());
    shown.since = thing.day.or(shown.since);
    if let Some(find) = &find {
      let hits = find.hits(thing);
      if hits == 0 && !has_form {
        continue;
      }
      shown.hits += hits;
    }
    if made.changes && matches!(&*thing.key.log, LogOf::Host(_)) {
      hosts.insert(&thing.key.log);
    }
    shown.entries += 1;
    if shown.entries > count && !has_form {
      continue;
    }
    if last != Some(thing.day) {
      last = Some(thing.day);
      start = None;
      let label = thing
        .day
        .map_or_else(|| "No date".into(), |day| day_name(day, made.today));
      rows.push(Row::Day(label.into()));
    }
    if made.changes && matches!(&thing.item.kind, ItemKind::Found { entry, .. } if *entry.kind() == EntryKind::Started)
    {
      if let Some(index) = start {
        match &mut rows[index] {
          Row::Thing {
            thing: first, ..
          } => rows[index] = Row::Starts(vec![first.clone(), thing.clone()]),
          Row::Starts(starts) => starts.push(thing.clone()),
          _ => unreachable!(),
        }
        continue;
      }
      start = Some(rows.len());
    }
    rows.push(Row::Thing {
      find: find.clone(),
      form: made
        .form
        .as_ref()
        .filter(|(key, _)| *key == thing.key)
        .map(|(_, form)| form.clone()),
      open: made.opened.get(&thing.key).copied(),
      thing: thing.clone(),
    });
  }
  shown.hosts = hosts.len();
  if shown.entries > count {
    let back = last.flatten().map(|day| match day_name(day, made.today) {
      name if name == "Today" || name == "Yesterday" => name.to_lowercase(),
      name => name,
    });
    let since = shown.since.map(|day| short_day(day, made.today));
    let line = match (back, since) {
      (Some(back), Some(since)) if made.changes => format!("Showing back to {back}. The logs go back to {since}."),
      (Some(back), Some(since)) => format!("Showing back to {back}. The log goes back to {since}."),
      _ => String::new(),
    };
    rows.push(Row::Older(line.into()));
  }
  (rows, shown)
}

/// The sentence about an entry that has only software that nobody chose. It names each kernel and driver.
fn summary(entry: &Entry) -> Option<String> {
  if !entry.lines().is_empty() || entry.others().is_empty() {
    return None;
  }
  let others = entry.others();
  let was = if others.len() == 1 { "was" } else { "were" };
  let count = counted(others.len(), "package", "packages");
  let mut summary = format!("{count} that nobody chose {was} {}.", verb(others));
  let mut named = Vec::new();
  for (words, is_one) in [
    ("the kernel package", is_kernel as fn(&str) -> bool),
    ("the driver", is_driver),
  ] {
    for line in others {
      let name = package(line.text());
      if is_one(name) {
        let is_new = if line.sign() == Sign::Came { " (new)" } else { "" };
        named.push(format!("{words} {name}{is_new}"));
      }
    }
  }
  if let Some((last, rest)) = named.split_last() {
    let list = if named.len() > NAMED {
      format!(
        "{} and {} more like them",
        named[..NAMED].join(", "),
        named.len() - NAMED
      )
    } else if rest.is_empty() {
      last.clone()
    } else {
      format!("{} and {last}", rest.join(", "))
    };
    summary.push_str(&format!(" Among them: {list}."));
  }
  Some(summary)
}

/// Puts the log in the order of the screen: the days of this computer, with the entries of the user first in each.
fn things(log: &Arc<LogOf>, page: Page) -> Things {
  let mut typed = 0;
  let mut things: Vec<Arc<Thing>> = page
    .items
    .into_iter()
    .map(|item| {
      let (day, name) = match &item.kind {
        ItemKind::Found {
          entry, ..
        } => (Some(local_day(entry.to())), entry.id().clone()),
        ItemKind::Lost {
          entry, ..
        } => (Some(local_day(entry.to())), format!("lost {}", entry.id())),
        ItemKind::Yours {
          id, ..
        } if !id.is_empty() => (item.day, id.clone()),
        ItemKind::Typed(_)
        | ItemKind::Yours {
          ..
        } => {
          typed += 1;
          (item.day, format!("typed {typed}"))
        }
      };
      Arc::new(Thing {
        day,
        item,
        key: Key {
          log: log.clone(),
          name: name.into(),
        },
      })
    })
    .collect();
  let is_yours = |thing: &Thing| matches!(thing.item.kind, ItemKind::Yours { .. });
  // What has no day comes last.
  things.sort_by_key(|thing| (std::cmp::Reverse(thing.day), !is_yours(thing)));
  Arc::new(things)
}

/// Why the log does not show, as a title and what to do.
fn unread(name: &str, problem: &Problem) -> (String, String) {
  let title = format!("Mako cannot read the change log of {name}");
  match problem {
    Problem::Broken(_) => (
      title,
      "log.md is not text Mako can read. Mako leaves the file alone and writes no new entries to it. Open the docs \
       folder to look at it."
        .into(),
    ),
    Problem::TooLarge(_) => (
      title,
      "log.md is too large for Mako. Open it in another program.".into(),
    ),
    Problem::Unanswered => (
      format!("Docs named {name} are in the folder already"),
      "Say on Servers whether they are of this host. Then the change log shows here.".into(),
    ),
    problem => (title, format::sentence(&format!("The reason: {}", reason(problem)))),
  }
}

/// Why the log takes no new entries, when it can still be read.
fn unwritten(problem: &Problem) -> Option<String> {
  match problem {
    Problem::Full => Some("The disk with the docs folder is full.".into()),
    Problem::ReadOnly => Some("The file may not be written.".into()),
    Problem::Other(reason) => Some(format::sentence(reason)),
    _ => None,
  }
}

/// What happened to these packages, in one word.
fn verb(lines: &[Line]) -> &'static str {
  let all = |word: &str| lines.iter().all(|line| line.text().starts_with(word));
  if all("Installed ") {
    "installed"
  } else if all("Removed ") {
    "removed"
  } else if lines.iter().any(|line| line.sign() == Sign::Went) {
    "changed"
  } else {
    // A new kernel comes beside the old one, and that is part of an update.
    "updated"
  }
}

/// Why the time of a change is not known closer.
fn why(entry: &Entry) -> Option<&'static str> {
  (entry.to().saturating_sub(entry.from()) > SHORT_MS).then(|| {
    if entry.id().starts_with('a') {
      "The agent was off, so the time is not known closer."
    } else {
      "Mako was closed, so the time is not known closer."
    }
  })
}

/// Words of the user, which no other part of the log looks like.
fn yours(label: &str, text: &str, palette: &Palette) -> Div {
  div()
    .border_color(palette.accent)
    .border_l_4()
    .flex()
    .flex_col()
    .gap(px(2.0))
    .min_w(px(0.0))
    .px(px(12.0))
    .py(px(6.0))
    .child(
      div()
        .flex()
        .gap(px(6.0))
        .items_center()
        .text_color(palette.muted)
        .text_size(palette.text_size(18.0))
        .child(crate::icon::pen(14.0, palette.muted))
        .child(div().min_w(px(0.0)).child(label.to_owned())),
    )
    .child(div().max_w_full().child(text.to_owned()))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod joined {
    use pretty_assertions::assert_eq;

    use super::*;

    fn look(id: &str, to: i64) -> Item {
      Item {
        day: None,
        kind: ItemKind::Found {
          comment: None,
          entry: Entry::new(EntryKind::Changes, to - 3_600_000, to).with_id(id.into()),
        },
      }
    }

    #[test]
    fn it_keeps_text_beside_looks_and_sorts_by_the_later_look() {
      let midnight = 20_000 * DAY_MS;
      let day = Some(local_day(midnight));
      let typed = || Item {
        day,
        kind: ItemKind::Typed("text".into()),
      };
      let yours = |id: &str| Item {
        day,
        kind: ItemKind::Yours {
          id: id.into(),
          text: id.into(),
        },
      };
      let read = |of, items| {
        things(
          &Arc::new(of),
          Page {
            items,
          },
        )
      };
      let pi = read(
        LogOf::Host("pi".into()),
        vec![
          typed(),
          look("latest", midnight + 120_000),
          look("early", midnight),
          typed(),
          look("middle", midnight + 60_000),
          yours("pi"),
        ],
      );
      let mut long = look("long", midnight + 60_000);
      if let ItemKind::Found {
        entry, ..
      } = &mut long.kind
      {
        *entry = entry.clone().with_from(midnight - 9 * DAY_MS);
      }
      let nas = read(
        LogOf::Host("nas".into()),
        vec![long, look("tie", midnight + 60_000), yours("nas")],
      );
      let lab = read(LogOf::Lab, vec![yours("lab")]);
      let empty = read(LogOf::Host("empty".into()), vec![]);
      let all = joined([&pi, &empty, &nas, &lab]);
      assert_eq!(
        all.iter().map(|t| t.key.to_string()).collect::<Vec<_>>(),
        [
          "lab", "pi", "nas", "typed 1", "latest", "middle", "long", "tie", "early", "typed 2"
        ]
      );
      assert_eq!(pi[3].key.to_string(), "early");
      assert_eq!(all[6].day, day);
    }

    #[test]
    fn it_orders_ten_thousand_entries_across_twenty_hosts() {
      let logs: Vec<_> = (0..20)
        .map(|host| {
          let items = (0..500)
            .map(|n| look(&n.to_string(), (n * 20 + host) * 60_000))
            .collect();
          things(
            &Arc::new(LogOf::Host(host.to_string())),
            Page {
              items,
            },
          )
        })
        .collect();
      let all = joined(&logs);
      assert_eq!(all.len(), 10_000);
      for (n, thing) in all.iter().rev().enumerate() {
        assert_eq!(thing.changes().unwrap().to(), n as i64 * 60_000);
      }
    }
  }

  mod things {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_tells_the_same_entries_of_two_logs_apart() {
      let text = "# Change log of box\n\n<!-- mako log 1 -->\n\n## 2026-12-27\n\n### In the hour before 12:00\n\n\
                  <!-- mako a1-1 2026-12-27T11:00:00Z 2026-12-27T12:00:00Z -->\n\n- `+` Installed curl\n\n\
                  ### You wrote\n\nMine, with no mark.\n\n## 2026-12-26\n\nA line of text.\n";
      let read = |log| things(&Arc::new(log), Page::parse(text).unwrap());
      let (host, lab) = (read(LogOf::Host("lab".into())), read(LogOf::Lab));
      assert_eq!(
        host.iter().map(|thing| thing.key.to_string()).collect::<Vec<_>>(),
        ["typed 1", "a1-1", "typed 2"]
      );
      let both: Vec<Arc<Thing>> = host.iter().chain(&*lab).cloned().collect();
      assert_eq!(both.iter().map(|thing| &thing.key).collect::<HashSet<_>>().len(), 6);
      assert_eq!(news(&host, &both, &Find::default()), 1);
      // A fold that is open in one of them stays closed in the other.
      let made = Made {
        changes: false,
        count: STEP,
        find: Find::default(),
        form: None,
        opened: HashMap::from([(lab[1].key.clone(), FOLD)]),
        things: 0,
        today: today(),
      };
      let (rows, _) = rows(&both, &made);
      let open = rows.iter().filter_map(|row| match row {
        Row::Thing {
          open: Some(_),
          thing,
          ..
        } => Some(&thing.key),
        _ => None,
      });
      assert_eq!(open.collect::<Vec<_>>(), [&lab[1].key]);
    }
  }
}
