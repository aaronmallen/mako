use std::fmt;

use getset::{CopyGetters, Getters, WithSetters};
use serde::{Deserialize, Serialize};

use crate::names::{clean_line, clean_name};

/// What one look at a host found, as the change log keeps it.
///
/// Its lines are words already, so that a Mako can keep a kind of change that it does not know.
#[derive(Clone, CopyGetters, Debug, Deserialize, Eq, Getters, PartialEq, Serialize, WithSetters)]
pub struct Entry {
  /// The time of the look before.
  #[getset(get_copy = "pub", set_with = "pub")]
  from: i64,
  /// Its name for good: a series and a number. It is empty until the entry goes into a log.
  #[getset(get = "pub", set_with = "pub")]
  id: String,
  #[getset(get = "pub")]
  kind: EntryKind,
  /// What concerns software that a person chose, containers, apps, ports and facts.
  #[getset(get = "pub", set_with = "pub")]
  lines: Vec<Line>,
  /// What concerns other software.
  #[getset(get = "pub", set_with = "pub")]
  others: Vec<Line>,
  /// The time of the look that found it.
  #[getset(get_copy = "pub", set_with = "pub")]
  to: i64,
}

impl Entry {
  /// Puts the two times in order, since the clock of a host can go back between two looks.
  pub fn new(kind: EntryKind, from: i64, to: i64) -> Self {
    Self {
      from: from.min(to),
      id: String::new(),
      kind,
      lines: Vec::new(),
      others: Vec::new(),
      to: to.max(from),
    }
  }

  /// Makes each text one short line, as `Snapshot::with_clean_names` does.
  #[must_use]
  pub fn with_clean_names(mut self) -> Self {
    if let EntryKind::Known(parts) = &mut self.kind {
      parts.iter_mut().for_each(clean_name);
    }
    let lines = self.lines.iter_mut().chain(&mut self.others);
    lines.for_each(|line| clean_line(&mut line.text));
    self
  }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(content = "parts", rename_all = "snake_case", tag = "kind")]
pub enum EntryKind {
  Changes,
  /// These parts of the host were read for the first time, so what they hold is not new.
  Known(Vec<String>),
  /// Docs were turned off between the two times, and the log starts anew at the second.
  Off,
  /// The log starts here.
  Started,
}

/// One change, in the words that the file and the screen use.
#[derive(Clone, CopyGetters, Debug, Deserialize, Eq, Getters, PartialEq, Serialize)]
pub struct Line {
  #[getset(get_copy = "pub")]
  sign: Sign,
  #[getset(get = "pub")]
  text: String,
}

impl Line {
  pub fn new(sign: Sign, text: impl Into<String>) -> Self {
    Self {
      sign,
      text: text.into(),
    }
  }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sign {
  Came,
  Changed,
  Went,
}

impl fmt::Display for Sign {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str(match self {
      Self::Came => "+",
      Self::Changed => "~",
      Self::Went => "−",
    })
  }
}
