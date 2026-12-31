//! What an alert says to a person. PagerDuty, Discord and Sentry use the same words.

use std::time::Duration;

use mako_model::{DownReason, Trouble};
use serde::{Serialize, Serializer};
use time::{OffsetDateTime, macros::format_description};

use crate::message::{self, Facts, Kind, Message, State, Unit};

/// How many characters of the name of a host the first line has at most.
const HOST: usize = 24;
/// How many characters of the name of a disk, a pool or an app the first line has at most.
const ITEM: usize = 20;
/// A message that goes out later than this says when its alert started or ended.
const LATE: Duration = Duration::from_secs(300);
pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// One fact of a message, with its name.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Field {
  /// For a person.
  pub(super) name: &'static str,
  /// For a program, and the name of a tag in Sentry.
  pub(super) tag: &'static str,
  pub(super) value: String,
}

/// Writes fields as one JSON object, in their order.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fields(pub(super) Vec<Field>);

impl Serialize for Fields {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_map(self.0.iter().map(|field| (field.name, &field.value)))
  }
}

/// The facts of a message in their order, but for its state and who sent it, which each service shows in its own way.
pub(super) fn fields(message: &Message) -> Vec<Field> {
  let mut fields = Vec::new();
  let mut add = |name, tag, value: Option<String>| {
    fields.extend(value.map(|value| Field {
      name,
      tag,
      value,
    }));
  };
  if let Some(facts) = message.facts() {
    let kind = facts.kind();
    let is_end = matches!(message.state(), State::Ended(_));
    let item = facts.item().map(str::to_owned);
    let (disk, app) = if kind == Kind::Disk { (item, None) } else { (None, item) };
    let amount = |value: Option<f64>| value.map(|value| format!("{value}{}", unit(kind)));
    let (name, tag) = if is_end {
      ("Last value", "last_value")
    } else {
      ("Value", "value")
    };
    let minutes = facts.minutes().filter(|_| !is_end);
    let (current, new) = facts.versions();
    add("Host", "host", Some(facts.host().clone()));
    add("Rule", "rule", Some(facts.rule().clone()));
    add("Kind", "kind", Some(self::kind(kind).to_owned()));
    add(
      "Reason",
      "reason",
      facts.reason().map(|reason| capital(self::reason(reason))),
    );
    add("Disk or pool", "disk", disk);
    add("App", "app", app);
    add(name, tag, amount(facts.trouble().value()));
    add("Limit", "limit", amount(facts.limit()));
    add("Over it for", "minutes", minutes.map(self::minutes));
    add("Current version", "current_version", current.map(str::to_owned));
    add("New version", "new_version", new.map(str::to_owned));
  }
  let (name, tag) = match message.state() {
    State::Ended(_) => ("Ended", "ended"),
    State::Started(_) => ("Started", "started"),
    State::Test => ("Time", "time"),
  };
  let format = format_description!("[year]-[month]-[day] [hour]:[minute] UTC");
  let time = message.date().format(format).expect("the date has all its parts");
  add(name, tag, Some(time));
  add("Alert ID", "alert_id", Some(message.id().to_string()));
  fields
}

/// The line that a phone shows. `plain` changes each name so that the service reads it as text.
pub(super) fn first_line(message: &Message, now: i64, plain: fn(&str) -> String) -> String {
  let line = match message.state() {
    State::Ended(facts) => ended(facts, plain),
    State::Started(facts) => started(facts, plain),
    State::Test => "Mako test: nothing is wrong".to_owned(),
  };
  if now.saturating_sub(message.time()) <= LATE.as_millis() as i64 {
    return line;
  }
  let format = format_description!("[hour]:[minute] UTC");
  let time = message.date().format(format).expect("the date has all its parts");
  format!("{line} (at {time})")
}

/// The words for a kind of trouble, as they stand in a field.
pub(super) const fn kind(kind: Kind) -> &'static str {
  match kind {
    Kind::AgentUpdate => "Agent update",
    Kind::AppCrashed => "App crashed",
    Kind::AppNeedsAction => "App needs action",
    Kind::AppUpdate => "App update",
    Kind::Cpu => "CPU",
    Kind::CpuTemperature => "CPU temperature",
    Kind::Disk => "Disk nearly full",
    Kind::Download => "Download",
    Kind::Gpu => "GPU",
    Kind::GpuTemperature => "GPU temperature",
    Kind::HostDown => "Host down",
    Kind::Latency => "Latency",
    Kind::Load => "Load",
    Kind::Memory => "Memory",
    Kind::Upload => "Upload",
  }
}

/// What Mako is called in a message.
pub(super) fn sender() -> Field {
  Field {
    name: "Sent by",
    tag: "mako",
    value: format!("Mako {VERSION}"),
  }
}

/// What a message says below its first line.
pub(super) fn sentence(message: &Message) -> &'static str {
  let facts = match message.state() {
    State::Ended(_) => {
      return "This alert is over. The trouble may be gone, or the rule, the host or the destination changed. This \
              message cannot say which.";
    }
    State::Started(facts) => facts,
    State::Test => return "A test from Mako. Nothing is wrong. Somebody sent it from the Alerts page.",
  };
  match facts.kind() {
    Kind::AgentUpdate => "A newer version of the agent is out.",
    Kind::AppCrashed => "An app on TrueNAS crashed.",
    Kind::AppNeedsAction => "An app on TrueNAS needs action.",
    Kind::AppUpdate => "A newer version of an app on TrueNAS is out.",
    Kind::Cpu | Kind::Download | Kind::Gpu | Kind::Latency | Kind::Load | Kind::Memory | Kind::Upload => {
      "The value stayed over its limit for the whole time."
    }
    Kind::CpuTemperature | Kind::GpuTemperature => "The temperature stayed over its limit for the whole time.",
    Kind::Disk => "A disk or pool is over its limit.",
    Kind::HostDown => "The watcher has no reading from this host.",
  }
}

/// The time as the services take it, to the second.
pub(super) fn stamp(date: OffsetDateTime) -> String {
  let format = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");
  date.format(format).expect("the date has all its parts")
}

fn capital(text: &str) -> String {
  let (first, rest) = text.split_at(1);
  first.to_uppercase() + rest
}

fn ended(facts: &Facts, plain: fn(&str) -> String) -> String {
  let kind = facts.kind();
  let what = match facts.trouble() {
    Trouble::AgentUpdate {
      ..
    } => "agent update".to_owned(),
    Trouble::HostDown {
      ..
    } => "host down".to_owned(),
    Trouble::AppUpdate {
      ..
    } => format!("update for {}", thing(facts, plain)),
    _ => trouble(facts, plain),
  };
  let last = facts.trouble().value();
  let last = last.map(|value| format!(", last {value}{}", short_unit(kind)));
  format!("Ended: {}, {what}{}", host(facts, plain), last.unwrap_or_default())
}

fn host(facts: &Facts, plain: fn(&str) -> String) -> String {
  short(facts.host(), HOST, plain)
}

fn minutes(minutes: u32) -> String {
  if minutes == 1 {
    "1 minute".to_owned()
  } else {
    format!("{minutes} minutes")
  }
}

const fn reason(reason: DownReason) -> &'static str {
  match reason {
    DownReason::AgentTooOld => "agent too old",
    DownReason::CannotRead => "cannot read the host",
    DownReason::CertificateChanged => "certificate changed",
    DownReason::LoginRefused => "login refused",
    DownReason::NoAnswer => "no answer",
  }
}

/// A name cut to its place in the first line. The cut comes first, so that it never splits what `plain` adds.
fn short(name: &str, limit: usize, plain: fn(&str) -> String) -> String {
  let start = message::cut(name, limit);
  let dots = if start.len() < name.len() { "…" } else { "" };
  plain(start) + dots
}

/// The unit in the first line behind a value whose limit has been named before.
const fn short_unit(kind: Kind) -> &'static str {
  match kind.unit() {
    Some(Unit::MegabitsPerSecond) => "",
    _ => unit(kind),
  }
}

fn started(facts: &Facts, plain: fn(&str) -> String) -> String {
  let host = host(facts, plain);
  if let Some(why) = facts.reason() {
    return format!("{host} is down: {}", reason(why));
  }
  let mut line = format!("{host}: {}", trouble(facts, plain));
  if let Some(minutes) = facts.minutes() {
    line += &format!(" for {}", self::minutes(minutes));
  }
  if let Some(value) = facts.trouble().value() {
    line += &format!(", now {value}{}", short_unit(facts.kind()));
  }
  line
}

/// The disk or the app that an alert is about.
fn thing(facts: &Facts, plain: fn(&str) -> String) -> String {
  let word = if facts.kind() == Kind::Disk { "disk" } else { "app" };
  format!("{word} {}", short(facts.item().unwrap_or_default(), ITEM, plain))
}

/// What is wrong, as it stands behind the name of the host.
fn trouble(facts: &Facts, plain: fn(&str) -> String) -> String {
  let kind = facts.kind();
  let what = match kind {
    Kind::AppCrashed => return format!("{} crashed", thing(facts, plain)),
    Kind::AppNeedsAction => return format!("{} needs action", thing(facts, plain)),
    Kind::AgentUpdate | Kind::AppUpdate => {
      let what = if kind == Kind::AgentUpdate {
        "agent update".to_owned()
      } else {
        format!("update for {}", thing(facts, plain))
      };
      return match facts.versions() {
        (Some(from), Some(to)) => format!("{what}, {} to {}", plain(from), plain(to)),
        (None, Some(to)) => format!("{what}, to {}", plain(to)),
        (_, None) => what,
      };
    }
    Kind::HostDown => return "host down".to_owned(),
    Kind::Disk => thing(facts, plain),
    Kind::Cpu | Kind::CpuTemperature => "CPU".to_owned(),
    Kind::Download => "download".to_owned(),
    Kind::Gpu | Kind::GpuTemperature => "GPU".to_owned(),
    Kind::Latency => "latency".to_owned(),
    Kind::Load => "load".to_owned(),
    Kind::Memory => "memory".to_owned(),
    Kind::Upload => "upload".to_owned(),
  };
  let full = if kind == Kind::Disk { " full" } else { "" };
  let limit = facts.limit().unwrap_or_default();
  format!("{what} over {limit}{}{full}", unit(kind))
}

const fn unit(kind: Kind) -> &'static str {
  match kind.unit() {
    Some(Unit::Celsius) => " °C",
    Some(Unit::MegabitsPerSecond) => " Mbit/s",
    Some(Unit::Milliseconds) => " ms",
    Some(Unit::Percent) => "%",
    Some(Unit::Load) | None => "",
  }
}

#[cfg(test)]
mod tests {
  use mako_stand_in::leaks::Place;

  use super::*;
  use crate::{
    alerts::Change,
    message::tests::{change, disk, messages},
  };

  /// Puts short names in the place of the marks.
  fn readable(text: &str) -> String {
    [
      (Place::App, "photos"),
      (Place::AppVersion, "1.0"),
      (Place::Disk, "tank"),
      (Place::NewAppVersion, "1.1"),
    ]
    .into_iter()
    .fold(text.to_owned(), |text, (place, name)| text.replace(&place.mark(), name))
  }

  mod fields {
    use pretty_assertions::assert_eq;

    use super::*;

    fn names(message: &Message) -> String {
      let names: Vec<_> = fields(message).iter().map(|field| field.name).collect();
      names.join(", ")
    }

    fn values(change: Change) -> Vec<(&'static str, String)> {
      let fields = fields(&change.into()).into_iter();
      let is_random = |field: &Field| field.name != "Alert ID";
      fields.filter(is_random).map(|field| (field.tag, field.value)).collect()
    }

    #[test]
    fn it_gives_those_of_the_kind_in_their_order() {
      let names: Vec<_> = messages().iter().map(names).collect();
      let expected = [
        "Host, Rule, Kind, Current version, New version, Started, Alert ID",
        "Host, Rule, Kind, Current version, New version, Ended, Alert ID",
        "Host, Rule, Kind, App, Started, Alert ID",
        "Host, Rule, Kind, App, Ended, Alert ID",
        "Host, Rule, Kind, App, Started, Alert ID",
        "Host, Rule, Kind, App, Ended, Alert ID",
        "Host, Rule, Kind, App, Current version, New version, Started, Alert ID",
        "Host, Rule, Kind, App, Current version, New version, Ended, Alert ID",
        "Host, Rule, Kind, Disk or pool, Value, Limit, Started, Alert ID",
        "Host, Rule, Kind, Disk or pool, Last value, Limit, Ended, Alert ID",
        "Host, Rule, Kind, Reason, Started, Alert ID",
        "Host, Rule, Kind, Reason, Ended, Alert ID",
        "Host, Rule, Kind, Value, Limit, Over it for, Started, Alert ID",
        "Host, Rule, Kind, Last value, Limit, Ended, Alert ID",
      ];
      assert_eq!(names[..expected.len()], expected);
      assert_eq!(names.last().unwrap(), "Time, Alert ID");
    }

    #[test]
    fn it_writes_values_with_their_unit() {
      let mut change = change(disk("tank", None), true);
      change.at = 1_798_412_650_000;
      let expected = [
        ("host", "nas-01"),
        ("rule", "Disks"),
        ("kind", "Disk nearly full"),
        ("disk", "tank"),
        ("limit", "90%"),
        ("ended", "2026-12-27 23:04 UTC"),
      ];
      assert_eq!(values(change), expected.map(|(tag, value)| (tag, value.to_owned())));
    }
  }

  mod first_line {
    use pretty_assertions::assert_eq;

    use super::*;

    fn line(change: Change, now: i64) -> String {
      first_line(&change.into(), now, str::to_owned)
    }

    #[test]
    fn it_cuts_long_names_and_nothing_else() {
      let mut change = change(disk(&"d".repeat(21), Some(93.0)), false);
      change.alert.host_name = "h".repeat(25);
      let (host, name) = ("h".repeat(24), "d".repeat(20));
      assert_eq!(
        line(change.clone(), 0),
        format!("{host}…: disk {name}… over 90% full, now 93%")
      );
      change.alert.host_name = "h".repeat(24);
      change.alert.trouble = disk(&"d".repeat(20), None);
      change.is_end = true;
      assert_eq!(line(change, 0), format!("Ended: {host}, disk {name} over 90% full"));
    }

    #[test]
    fn it_says_each_kind_as_it_was_drawn() {
      let lines: Vec<_> = messages()
        .iter()
        .map(|message| readable(&first_line(message, 9000, str::to_owned)))
        .collect();
      let expected = [
        "nas-01: agent update, 26.12.1 to 27.1.0",
        "Ended: nas-01, agent update",
        "nas-01: app photos crashed",
        "Ended: nas-01, app photos crashed",
        "nas-01: app photos needs action",
        "Ended: nas-01, app photos needs action",
        "nas-01: update for app photos, 1.0 to 1.1",
        "Ended: nas-01, update for app photos",
        "nas-01: disk tank over 90% full, now 93%",
        "Ended: nas-01, disk tank over 90% full, last 93%",
        "nas-01 is down: no answer",
        "Ended: nas-01, host down",
        "nas-01: CPU over 80 °C for 1 minute, now 84.5 °C",
        "Ended: nas-01, CPU over 80 °C, last 84.5 °C",
        "nas-01: GPU over 80 °C for 1 minute, now 84.5 °C",
        "Ended: nas-01, GPU over 80 °C, last 84.5 °C",
        "nas-01: CPU over 90% for 5 minutes, now 93.4%",
        "Ended: nas-01, CPU over 90%, last 93.4%",
        "nas-01: download over 90 Mbit/s for 5 minutes, now 93.4",
        "Ended: nas-01, download over 90 Mbit/s, last 93.4",
        "nas-01: GPU over 90% for 5 minutes, now 93.4%",
        "Ended: nas-01, GPU over 90%, last 93.4%",
        "nas-01: latency over 90 ms for 5 minutes, now 93.4 ms",
        "Ended: nas-01, latency over 90 ms, last 93.4 ms",
        "nas-01: load over 90 for 5 minutes, now 93.4",
        "Ended: nas-01, load over 90, last 93.4",
        "nas-01: memory over 90% for 5 minutes, now 93.4%",
        "Ended: nas-01, memory over 90%, last 93.4%",
        "nas-01: upload over 90 Mbit/s for 5 minutes, now 93.4",
        "Ended: nas-01, upload over 90 Mbit/s, last 93.4",
        "Ended: nas-01, latency over 90 ms",
        "Mako test: nothing is wrong",
      ];
      assert_eq!(lines, expected);
    }

    #[test]
    fn it_says_only_the_versions_that_are_known() {
      let update = |current: Option<&str>, newest: Option<&str>| {
        let trouble = Trouble::AppUpdate {
          app: "photos".into(),
          current: current.map(Into::into),
          newest: newest.map(Into::into),
        };
        line(change(trouble, false), 0)
      };
      assert_eq!(update(None, Some("1.1")), "nas-01: update for app photos, to 1.1");
      assert_eq!(update(Some("1.0"), None), "nas-01: update for app photos");
      assert_eq!(update(None, None), "nas-01: update for app photos");
    }

    #[test]
    fn it_says_when_it_happened_once_that_is_five_minutes_ago() {
      let mut change = change(
        Trouble::HostDown {
          reason: DownReason::LoginRefused,
        },
        false,
      );
      change.at = 1_798_412_650_000;
      let at = change.at;
      assert_eq!(line(change.clone(), at + 300_000), "nas-01 is down: login refused");
      assert_eq!(
        line(change, at + 300_001),
        "nas-01 is down: login refused (at 23:04 UTC)"
      );
    }
  }
}
