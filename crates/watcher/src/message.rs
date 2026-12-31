//! What a message about an alert may say. A destination gets this and its own secret, and nothing else.

use std::time::Duration;

use getset::{CopyGetters, Getters};
use mako_model::{Alert, AlertId, Bytes, CallFailure, DownReason, RuleMetric, Sensor, Trouble};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use unicode_segmentation::UnicodeSegmentation;

use crate::alerts::Change;

/// How many bytes a text has at most for each character that it may have. One character that a person sees can hold any
/// number of marks.
const BYTES: usize = 4;
/// How many characters the name of a host or of a rule has at most.
const NAME: usize = 100;
/// How many characters the name of a disk, a pool or an app has at most.
const PART: usize = 200;
/// What stands for a name of which nothing is left.
const UNNAMED: &str = "unnamed";
/// How many characters a version has at most.
const VERSION: usize = 50;

/// What a start and an end say.
#[derive(Clone, Debug, Deserialize, Getters, PartialEq, Serialize)]
#[getset(get = "pub")]
pub struct Facts {
  /// The name that the user gave the host.
  host: String,
  /// The name of the rule.
  rule: String,
  /// Its names and versions are cleaned and cut. An end holds no value when none ended it.
  trouble: Trouble,
}

impl Facts {
  /// The name of the disk, pool or app.
  pub fn item(&self) -> Option<&str> {
    match &self.trouble {
      Trouble::AppCrashed {
        app,
      }
      | Trouble::AppNeedsAction {
        app,
      }
      | Trouble::AppUpdate {
        app, ..
      } => Some(app),
      Trouble::DiskFull {
        disk, ..
      } => Some(disk),
      _ => None,
    }
  }

  pub const fn kind(&self) -> Kind {
    match self.trouble {
      Trouble::AgentUpdate {
        ..
      } => Kind::AgentUpdate,
      Trouble::AppCrashed {
        ..
      } => Kind::AppCrashed,
      Trouble::AppNeedsAction {
        ..
      } => Kind::AppNeedsAction,
      Trouble::AppUpdate {
        ..
      } => Kind::AppUpdate,
      Trouble::DiskFull {
        ..
      } => Kind::Disk,
      Trouble::HostDown {
        ..
      } => Kind::HostDown,
      Trouble::Metric {
        metric, ..
      } => match metric {
        RuleMetric::Cpu => Kind::Cpu,
        RuleMetric::Download => Kind::Download,
        RuleMetric::Gpu => Kind::Gpu,
        RuleMetric::Latency => Kind::Latency,
        RuleMetric::Load => Kind::Load,
        RuleMetric::Memory => Kind::Memory,
        RuleMetric::Upload => Kind::Upload,
      },
      Trouble::Temperature {
        sensor, ..
      } => match sensor {
        Sensor::Cpu => Kind::CpuTemperature,
        Sensor::Gpu => Kind::GpuTemperature,
      },
    }
  }

  pub const fn limit(&self) -> Option<f64> {
    match self.trouble {
      Trouble::DiskFull {
        limit, ..
      }
      | Trouble::Metric {
        limit, ..
      }
      | Trouble::Temperature {
        limit, ..
      } => Some(limit),
      _ => None,
    }
  }

  /// How long the value has to stay over the limit.
  pub const fn minutes(&self) -> Option<u32> {
    match self.trouble {
      Trouble::Metric {
        minutes, ..
      }
      | Trouble::Temperature {
        minutes, ..
      } => Some(minutes),
      _ => None,
    }
  }

  /// Why the host is down.
  pub const fn reason(&self) -> Option<DownReason> {
    match self.trouble {
      Trouble::HostDown {
        reason,
      } => Some(reason),
      _ => None,
    }
  }

  /// The version that is there now, and the one that an update brings.
  pub fn versions(&self) -> (Option<&str>, Option<&str>) {
    match &self.trouble {
      Trouble::AgentUpdate {
        current,
        newest,
      } => (Some(current), Some(newest)),
      Trouble::AppUpdate {
        current,
        newest,
        ..
      } => (current.as_deref(), newest.as_deref()),
      _ => (None, None),
    }
  }
}

impl From<&Alert> for Facts {
  fn from(alert: &Alert) -> Self {
    Self {
      host: name(&alert.host_name, NAME),
      rule: name(&alert.rule_name, NAME),
      trouble: clean_trouble(alert.trouble.clone()),
    }
  }
}

/// What kind of trouble an alert is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
  AgentUpdate,
  AppCrashed,
  AppNeedsAction,
  AppUpdate,
  Cpu,
  CpuTemperature,
  Disk,
  Download,
  Gpu,
  GpuTemperature,
  HostDown,
  Latency,
  Load,
  Memory,
  Upload,
}

impl Kind {
  /// What its value and its limit count, if it has them.
  pub const fn unit(self) -> Option<Unit> {
    match self {
      Self::Cpu | Self::Disk | Self::Gpu | Self::Memory => Some(Unit::Percent),
      Self::CpuTemperature | Self::GpuTemperature => Some(Unit::Celsius),
      Self::Download | Self::Upload => Some(Unit::MegabitsPerSecond),
      Self::Latency => Some(Unit::Milliseconds),
      Self::Load => Some(Unit::Load),
      Self::AgentUpdate | Self::AppCrashed | Self::AppNeedsAction | Self::AppUpdate | Self::HostDown => None,
    }
  }
}

/// One start, end or test, as it goes to every destination. It holds nothing but what the spec lets out of the network,
/// and each text in it is cleaned and cut.
#[derive(Clone, CopyGetters, Debug, Deserialize, Getters, PartialEq, Serialize)]
pub struct Message {
  /// It names this one message and stays the same when it goes out again. Only Sentry gets it.
  #[getset(get_copy = "pub")]
  event: Bytes<16>,
  /// The start and the end of an alert share it.
  #[getset(get_copy = "pub")]
  id: AlertId,
  #[getset(get = "pub")]
  state: State,
  /// When the alert started, or ended, or when somebody asked for the test: in milliseconds since 1970, by the clock of
  /// the watcher.
  #[getset(get_copy = "pub")]
  time: i64,
}

impl Message {
  /// The start of an alert that is open.
  pub(crate) fn start(alert: &Alert) -> Self {
    Self::new(alert.id, State::Started(Facts::from(alert)), alert.started)
  }

  pub fn test(time: i64) -> Self {
    Self::new(new_id(), State::Test, time)
  }

  fn new(id: AlertId, state: State, time: i64) -> Self {
    Self {
      event: new_id(),
      id,
      state,
      time,
    }
  }

  /// The same start for a destination that heard of the end of this alert. It is a message of its own.
  pub(crate) fn again(&self) -> Self {
    Self::new(self.id, self.state.clone(), self.time)
  }

  /// The time, for a person to read. It is the start of 1970 for a time that no calendar has.
  pub fn date(&self) -> OffsetDateTime {
    date(self.time)
  }

  /// The end of the alert that this message starts, when no value ended it.
  pub(crate) fn ended(&self, time: i64) -> Self {
    let state = match self.state.clone() {
      State::Ended(mut facts) | State::Started(mut facts) => {
        facts.trouble.set_value(None);
        State::Ended(facts)
      }
      State::Test => State::Test,
    };
    Self::new(self.id, state, time)
  }

  /// What it says about the alert. A test is about none.
  pub const fn facts(&self) -> Option<&Facts> {
    match &self.state {
      State::Ended(facts) | State::Started(facts) => Some(facts),
      State::Test => None,
    }
  }
}

impl From<Change> for Message {
  fn from(change: Change) -> Self {
    let facts = Facts::from(&change.alert);
    let state = if change.is_end {
      State::Ended(facts)
    } else {
      State::Started(facts)
    };
    Self::new(change.alert.id, state, change.at)
  }
}

/// What came of sending a message to a destination. It has no room for anything that the service wrote.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Outcome {
  /// The number of the answer, or why there is none to go by.
  pub answer: Result<u16, CallFailure>,
  pub verdict: Verdict,
}

impl Outcome {
  /// Whether the message can have reached the other side. If so, sending it again may show it twice.
  pub const fn may_have_arrived(&self) -> bool {
    match self.answer {
      Ok(_) => true,
      Err(failure) => failure.may_have_arrived(),
    }
  }
}

/// How far a wait reaches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scope {
  Destination,
  /// Every destination at the same service.
  Service,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
  Ended(Facts),
  Started(Facts),
  /// Nothing is wrong. Somebody wants to see whether a message arrives.
  Test,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
  Celsius,
  Load,
  MegabitsPerSecond,
  Milliseconds,
  Percent,
}

/// What to do after a message was sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
  /// The service took it. The next message may have to wait.
  Arrived(Option<Wait>),
  /// The destination is not there any more, and no message will ever arrive.
  Gone,
  /// The service refuses the key or the address, so another message would fail the same way.
  KeyRefused,
  /// This message will never work. Another one may.
  MessageRefused,
  TryLater(Option<Wait>),
}

/// How long a service wants to be left alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wait {
  pub scope: Scope,
  pub time: Duration,
}

/// The start of a text: so many characters at most, as a person counts them, and none of them in half.
pub(crate) fn cut(text: &str, limit: usize) -> &str {
  let ends = text
    .grapheme_indices(true)
    .take(limit)
    .map(|(start, letter)| start + letter.len());
  &text[..ends.take_while(|end| *end <= limit * BYTES).last().unwrap_or_default()]
}

/// The time that many milliseconds after the start of 1970.
pub(crate) fn date(time: i64) -> OffsetDateTime {
  OffsetDateTime::from_unix_timestamp(time.div_euclid(1000)).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

/// A name, which is never empty.
pub(crate) fn name(text: &str, limit: usize) -> String {
  let text = clean(text, limit);
  if text.is_empty() { UNNAMED.to_owned() } else { text }
}

/// Takes out all that shows nothing or turns the direction of the text, and cuts the rest.
fn clean(text: &str, limit: usize) -> String {
  let text: String = text.chars().filter(|&letter| !is_hidden(letter)).collect();
  cut(text.trim(), limit).trim_end().to_owned()
}

fn clean_trouble(trouble: Trouble) -> Trouble {
  let version = |text: Option<String>| text.map(|text| clean(&text, VERSION)).filter(|text| !text.is_empty());
  match trouble {
    Trouble::AgentUpdate {
      current,
      newest,
    } => Trouble::AgentUpdate {
      current: name(&current, VERSION),
      newest: name(&newest, VERSION),
    },
    Trouble::AppCrashed {
      app,
    } => Trouble::AppCrashed {
      app: name(&app, PART),
    },
    Trouble::AppNeedsAction {
      app,
    } => Trouble::AppNeedsAction {
      app: name(&app, PART),
    },
    Trouble::AppUpdate {
      app,
      current,
      newest,
    } => Trouble::AppUpdate {
      app: name(&app, PART),
      current: version(current),
      newest: version(newest),
    },
    Trouble::DiskFull {
      disk,
      limit,
      value,
    } => Trouble::DiskFull {
      disk: name(&disk, PART),
      limit: rounded(limit),
      value: shown(value),
    },
    Trouble::HostDown {
      reason,
    } => Trouble::HostDown {
      reason,
    },
    Trouble::Metric {
      limit,
      metric,
      minutes,
      value,
    } => Trouble::Metric {
      limit: rounded(limit),
      metric,
      minutes,
      value: shown(value),
    },
    Trouble::Temperature {
      limit,
      minutes,
      sensor,
      value,
    } => Trouble::Temperature {
      limit: rounded(limit),
      minutes,
      sensor,
      value: shown(value),
    },
  }
}

/// Whether a character shows nothing, ends a line, or turns the direction of the text around it.
fn is_hidden(letter: char) -> bool {
  // The last arms are what Unicode calls "default ignorable", with the empty Braille sign and the marks for notes
  // between the lines.
  letter.is_control()
    || matches!(letter,
      '\u{2028}' | '\u{2029}' | '\u{2800}' | '\u{FFF9}'..='\u{FFFB}'
      | '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
      | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
      | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFF8}'
      | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}')
}

fn new_id() -> Bytes<16> {
  Bytes::random().expect("the system gives random numbers")
}

/// One decimal at most, and no minus before a zero.
fn rounded(value: f64) -> f64 {
  (value * 10.0).round() / 10.0 + 0.0
}

/// A value that can be shown, if it is one.
fn shown(value: Option<f64>) -> Option<f64> {
  value.filter(|value| value.is_finite()).map(rounded)
}

#[cfg(test)]
impl Message {
  pub(crate) fn with_id(self, id: AlertId) -> Self {
    Self {
      id,
      ..self
    }
  }
}

#[cfg(test)]
pub(crate) mod tests {
  use mako_model::ItemId;
  use mako_stand_in::leaks::Place;

  use super::*;

  pub(crate) fn change(trouble: Trouble, is_end: bool) -> Change {
    Change {
      alert: Alert {
        host: ItemId::random().unwrap(),
        host_name: "nas-01".into(),
        id: new_id(),
        rule: ItemId::random().unwrap(),
        rule_name: "Disks".into(),
        started: 1000,
        trouble,
      },
      at: if is_end { 9000 } else { 1000 },
      is_end,
    }
  }

  pub(crate) fn disk(disk: &str, value: Option<f64>) -> Trouble {
    Trouble::DiskFull {
      disk: disk.into(),
      limit: 90.0,
      value,
    }
  }

  /// The start and the end of an alert of each kind, and a test.
  pub(crate) fn messages() -> Vec<Message> {
    let alerts = troubles().into_iter().flat_map(|trouble| {
      let start = change(trouble, false);
      let end = Change {
        at: 9000,
        is_end: true,
        ..start.clone()
      };
      [start.into(), end.into()]
    });
    let missing = Trouble::Metric {
      limit: 90.0,
      metric: RuleMetric::Latency,
      minutes: 5,
      value: None,
    };
    alerts
      .chain([change(missing, true).into(), Message::test(5000)])
      .collect()
  }

  /// One alert of each kind. The names and versions hold the marks of the leak helper.
  pub(crate) fn troubles() -> Vec<Trouble> {
    use RuleMetric::{Cpu, Download, Gpu, Latency, Load, Memory, Upload};
    let (app, version) = (|| Place::App.mark(), Place::AppVersion.mark());
    let metric = |metric| Trouble::Metric {
      limit: 90.0,
      metric,
      minutes: 5,
      value: Some(93.4),
    };
    let temperature = |sensor| Trouble::Temperature {
      limit: 80.0,
      minutes: 1,
      sensor,
      value: Some(84.5),
    };
    let mut troubles = vec![
      Trouble::AgentUpdate {
        current: "26.12.1".into(),
        newest: "27.1.0".into(),
      },
      Trouble::AppCrashed {
        app: app(),
      },
      Trouble::AppNeedsAction {
        app: app(),
      },
      Trouble::AppUpdate {
        app: app(),
        current: Some(version),
        newest: Some(Place::NewAppVersion.mark()),
      },
      disk(&Place::Disk.mark(), Some(93.0)),
      Trouble::HostDown {
        reason: DownReason::NoAnswer,
      },
      temperature(Sensor::Cpu),
      temperature(Sensor::Gpu),
    ];
    troubles.extend([Cpu, Download, Gpu, Latency, Load, Memory, Upload].map(metric));
    troubles
  }

  mod clean {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_cuts_at_whole_characters() {
      assert_eq!(clean(&"e\u{301}".repeat(120), NAME), "e\u{301}".repeat(100));
      assert_eq!(clean(&"🇳🇱".repeat(120), NAME), "🇳🇱".repeat(50));
      assert_eq!(clean("tank and more", 5), "tank");
    }

    #[test]
    fn it_drops_a_character_with_too_many_marks() {
      let marks = "\u{301}".repeat(10_000);
      assert_eq!(clean(&format!("nas{marks}"), NAME), "na");
      assert_eq!(name(&format!("n{marks}"), NAME), UNNAMED);
    }

    #[test]
    fn it_keeps_a_place_and_other_letters() {
      for text in ["/srv", "C:\\", "Büro 2", "サーバー", "חדר"] {
        assert_eq!(clean(text, PART), text);
      }
    }

    #[test]
    fn it_takes_out_what_nobody_sees() {
      assert_eq!(clean(" na\r\n\ts\u{0}\u{7f}\u{85}\u{2028} ", NAME), "nas");
      assert_eq!(
        clean("\u{202e}na\u{200b}s\u{2066}\u{feff}\u{e0041}\u{3164}", NAME),
        "nas"
      );
      for text in ["", " \n", "\u{200b}\u{202e}", "\u{2800}"] {
        assert_eq!(name(text, NAME), UNNAMED);
      }
    }
  }

  mod message {
    use super::*;

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_stays_the_same_in_a_file() {
        let down = Trouble::HostDown {
          reason: DownReason::NoAnswer,
        };
        for message in [Message::from(change(down, false)), Message::test(1)] {
          let text = serde_json::to_string(&message).unwrap();
          assert_eq!(serde_json::from_str::<Message>(&text).unwrap(), message);
        }
      }
    }

    mod from {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_cleans_every_text() {
        let long = "a\n".repeat(300);
        let app = || long.clone();
        let mut change = change(disk(&long, None), false);
        (change.alert.host_name, change.alert.rule_name) = (long.clone(), long.clone());
        let message = Message::from(change.clone());
        let facts = message.facts().unwrap();
        assert_eq!((facts.host(), facts.rule()), (&"a".repeat(100), &"a".repeat(100)));
        for (trouble, cleaned) in [
          (disk(&long, None), disk(&"a".repeat(200), None)),
          (
            Trouble::AppUpdate {
              app: app(),
              current: Some(long.clone()),
              newest: Some("\n".into()),
            },
            Trouble::AppUpdate {
              app: "a".repeat(200),
              current: Some("a".repeat(50)),
              newest: None,
            },
          ),
          (
            Trouble::AgentUpdate {
              current: long.clone(),
              newest: "27.1.0".into(),
            },
            Trouble::AgentUpdate {
              current: "a".repeat(50),
              newest: "27.1.0".into(),
            },
          ),
          (
            Trouble::AppCrashed {
              app: app(),
            },
            Trouble::AppCrashed {
              app: "a".repeat(200),
            },
          ),
          (
            Trouble::AppNeedsAction {
              app: app(),
            },
            Trouble::AppNeedsAction {
              app: "a".repeat(200),
            },
          ),
        ] {
          change.alert.trouble = trouble;
          assert_eq!(*Message::from(change.clone()).facts().unwrap().trouble(), cleaned);
        }
      }

      #[test]
      fn it_gives_the_start_and_the_end_one_id_and_each_an_event_and_a_time() {
        let start = change(disk("tank", Some(93.0)), false);
        let end = Change {
          at: 9000,
          is_end: true,
          ..start.clone()
        };
        let (start, end) = (Message::from(start), Message::from(end));
        assert_eq!((start.id(), start.time(), end.time()), (end.id(), 1000, 9000));
        assert_ne!(start.event(), end.event());
        assert!(matches!(
          (start.state(), end.state()),
          (State::Started(_), State::Ended(_))
        ));
        let id = start.id().to_string();
        assert!(id.len() == 32 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
      }

      #[test]
      fn it_shows_a_value_with_one_decimal_or_none() {
        for (value, expected) in [
          (92.96, Some(93.0)),
          (0.04, Some(0.0)),
          (f64::NAN, None),
          (f64::INFINITY, None),
        ] {
          let metric = |value| Trouble::Metric {
            limit: 90.0,
            metric: RuleMetric::Cpu,
            minutes: 5,
            value,
          };
          let message = Message::from(change(metric(Some(value)), true));
          assert_eq!(*message.facts().unwrap().trouble(), metric(expected));
        }
      }
    }

    mod test {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_tests_with_new_ids_and_no_facts() {
        let (one, other) = (Message::test(5), Message::test(5));
        assert_eq!((one.facts(), one.time()), (None, 5));
        assert_ne!(one.id(), other.id());
        assert_ne!(one.id(), one.event());
      }
    }
  }

  mod outcome {
    use super::*;

    mod may_have_arrived {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_says_whether_the_message_can_be_there() {
        for (answer, expected) in [
          (Ok(200), true),
          (Err(CallFailure::Status(500)), true),
          (Err(CallFailure::NoAnswer), true),
          (Err(CallFailure::NoConnection), false),
        ] {
          let outcome = Outcome {
            answer,
            verdict: Verdict::TryLater(None),
          };
          assert_eq!(outcome.may_have_arrived(), expected);
        }
      }
    }
  }
}
