//! Finds a secret, or a text of a host, in anything that comes out of the watcher.
//!
//! `setup`, `snapshots` and `error` hold a mark in each place that matters. A test puts them into the code that it
//! checks, and gives all that comes out to `find`.

use std::collections::BTreeSet;

use base64::{
  Engine,
  alphabet::STANDARD,
  engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use mako_model::{
  App, AppState, Condition, Destination, Gpu, Header, HostSource, Interface, Item, ItemId, Memory, Outside, Process,
  Region, Rule, RuleHosts, RuleMetric, Secret, Sensor, Service, Setup, Snapshot, Tasks, Volume, WatchedHost,
};
use serde_json::Value;

/// Where a mark stands.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Place {
  AgentAddress,
  App,
  AppVersion,
  Container,
  Disk,
  DiscordAddress,
  /// A text in an error, such as what a host answered.
  Error,
  ErrorAddress,
  Gpu,
  Interface,
  KeyOwner,
  NewAppVersion,
  OutsideAddress,
  OutsidePassword,
  OutsidePath,
  PagerDutyKey,
  Process,
  SentryAddress,
  SentryKey,
  SshAddress,
  SshUser,
  TrueNasAddress,
  TrueNasKey,
  UpdateError,
  User,
  WebhookAddress,
  WebhookHeader,
  WebhookPassword,
  WebhookPath,
}

impl Place {
  pub const ALL: [Self; 29] = [
    Self::AgentAddress,
    Self::App,
    Self::AppVersion,
    Self::Container,
    Self::Disk,
    Self::DiscordAddress,
    Self::Error,
    Self::ErrorAddress,
    Self::Gpu,
    Self::Interface,
    Self::KeyOwner,
    Self::NewAppVersion,
    Self::OutsideAddress,
    Self::OutsidePassword,
    Self::OutsidePath,
    Self::PagerDutyKey,
    Self::Process,
    Self::SentryAddress,
    Self::SentryKey,
    Self::SshAddress,
    Self::SshUser,
    Self::TrueNasAddress,
    Self::TrueNasKey,
    Self::UpdateError,
    Self::User,
    Self::WebhookAddress,
    Self::WebhookHeader,
    Self::WebhookPassword,
    Self::WebhookPath,
  ];

  /// The mark of this place. It fits in a host name, in a key and in a path.
  pub fn mark(self) -> String {
    format!("zq{:02}mark{:02}qz", self as u8, self as u8)
  }

  /// Whether the spec lets the text in this place out of the network, in an alert about it. An app that is in trouble has
  /// to have a name.
  pub const fn may_leave(self) -> bool {
    matches!(self, Self::App | Self::AppVersion | Self::Disk | Self::NewAppVersion)
  }
}

/// The text of an error about a host, with what the host answered.
pub fn error() -> String {
  let (address, answer) = (Place::ErrorAddress.mark(), Place::Error.mark());
  format!("cannot read https://{address}.lan:7332/stats: {answer}")
}

/// Every place whose mark is in these bytes: as it is, in capital or small letters, as Base64, in the form of a web
/// address, with JSON escapes, or in two of those at once.
pub fn find(bytes: &[u8]) -> BTreeSet<Place> {
  let texts = readings(bytes);
  let is_there = |place: &Place| {
    let mark = place.mark();
    texts.iter().any(|text| text.contains(&mark))
  };
  Place::ALL.into_iter().filter(is_there).collect()
}

/// Those of the texts that are in these bytes, in one of the forms that `find` knows. It is for addresses that a test
/// cannot choose, such as those of its own servers.
pub fn find_texts(bytes: &[u8], texts: &[String]) -> BTreeSet<String> {
  let readings = readings(bytes);
  let is_there = |text: &&String| {
    let text = text.to_lowercase();
    readings.iter().any(|reading| reading.contains(&text))
  };
  texts.iter().filter(is_there).cloned().collect()
}

/// Every place whose mark is in these bytes and may not leave the network.
pub fn forbidden(bytes: &[u8]) -> BTreeSet<Place> {
  find(bytes).into_iter().filter(|place| !place.may_leave()).collect()
}

/// A setup with a mark in every secret and every address. Its rules cover every host and every kind of trouble.
pub fn setup() -> Setup {
  let secret = |text: String| Some(Secret::new(text));
  let services = [
    Service::Discord {
      address: secret(format!(
        "https://discord.com/api/webhooks/1/{}",
        Place::DiscordAddress.mark()
      )),
    },
    Service::PagerDuty {
      key: secret(format!("{:0<32}", Place::PagerDutyKey.mark())),
      region: Region::Us,
    },
    Service::Sentry {
      dsn: secret(format!(
        "https://{}@{}.lan/1",
        Place::SentryKey.mark(),
        Place::SentryAddress.mark()
      )),
    },
    Service::Webhook {
      address: secret(address(
        Place::WebhookAddress,
        Place::WebhookPassword,
        Place::WebhookPath,
      )),
      header: Some(Header {
        name: "X-Token".into(),
        value: secret(Place::WebhookHeader.mark()),
      }),
    },
  ];
  let true_nas = HostSource::TrueNas {
    certificate: "0".repeat(64),
    key: secret(Place::TrueNasKey.mark()),
    key_owner: Place::KeyOwner.mark(),
  };
  let lan = |place: Place| format!("{}.lan", place.mark());
  let ssh = format!("{}@{}", Place::SshUser.mark(), lan(Place::SshAddress));
  let hosts = [
    WatchedHost::new("build-01", &lan(Place::AgentAddress), HostSource::Agent),
    WatchedHost::new("pi", &ssh, HostSource::Ssh),
    WatchedHost::new("nas-01", &lan(Place::TrueNasAddress), true_nas),
  ];
  let conditions = [
    Condition::AppTrouble,
    Condition::Disk {
      limit: 50.0,
    },
    Condition::HostDown {
      minutes: 1,
    },
    Condition::Metric {
      limit: 50.0,
      metric: RuleMetric::Cpu,
      minutes: 1,
    },
    Condition::Update,
    Condition::Temperature {
      limit: 50.0,
      minutes: 1,
      sensor: Sensor::Cpu,
    },
  ];
  let places: Vec<_> = (1..=services.len() as u8).map(id).collect();
  let rule = |(at, condition)| {
    let rule = Rule::new(&format!("Rule {at}"), condition, RuleHosts::Every, places.clone(), None);
    Item::new(id(at), rule)
  };
  let place = |(at, service)| Item::new(id(at), Destination::new(&format!("Place {at}"), service));
  let outside = Outside {
    address: Secret::new(address(
      Place::OutsideAddress,
      Place::OutsidePassword,
      Place::OutsidePath,
    )),
  };
  Setup {
    destinations: (1..).zip(services).map(place).collect(),
    hosts: (11..).zip(hosts).map(|(at, host)| Item::new(id(at), host)).collect(),
    outside: Some(Item::new(id(31), outside)),
    rules: (21..).zip(conditions).map(rule).collect(),
  }
}

/// Two readings that set off each rule of `setup`, with a mark in every text that a host controls. The first is of a
/// TrueNAS host, and the second of any other.
pub fn snapshots() -> [Snapshot; 2] {
  let app = |place: Place| {
    App::default()
      .with_name(place.mark())
      .with_state(AppState::Crashed)
      .with_update(Some(Place::NewAppVersion.mark()))
      .with_version(Place::AppVersion.mark())
  };
  let process = Process::new(1, Place::Process.mark(), Place::User.mark(), 90.0, 1);
  let snapshot = Snapshot::default()
    .with_apps_known(true)
    .with_can_need_action(true)
    .with_containers(Some(vec![app(Place::Container)]))
    .with_cpu(90.0)
    .with_cpu_temperature(Some(90.0))
    .with_gpus(vec![Gpu::new(Place::Gpu.mark(), 90.0)])
    .with_interfaces(vec![Interface::new(Place::Interface.mark(), 1.0, 1.0)])
    .with_memory(Memory::default().with_total(100).with_used(90))
    .with_update_error(Some(Place::UpdateError.mark()))
    .with_volumes(vec![Volume::new(Place::Disk.mark(), 90, 100)]);
  [
    snapshot
      .clone()
      .with_tasks(Tasks::Apps(vec![app(Place::App).with_action_required(true)])),
    snapshot.with_tasks(Tasks::Processes(vec![process])),
  ]
}

/// The names of all fields in a JSON message that are not on the list, also of those inside other fields. A field in
/// another one has both names, such as `sender.version`. Fields in a list have the name of the list before them.
/// A dot or a backslash that is part of a name has a backslash before it.
pub fn unlisted(json: &[u8], listed: &[&str]) -> BTreeSet<String> {
  let mut names = BTreeSet::new();
  collect("", &serde_json::from_slice(json).unwrap(), &mut names);
  names.retain(|name| !listed.contains(&name.as_str()));
  names
}

fn address(host: Place, password: Place, path: Place) -> String {
  format!(
    "https://sam:{}@{}.lan/{}?key={}",
    password.mark(),
    host.mark(),
    path.mark(),
    path.mark()
  )
}

fn collect(parent: &str, value: &Value, names: &mut BTreeSet<String>) {
  match value {
    Value::Array(items) => items.iter().for_each(|item| collect(parent, item, names)),
    Value::Object(fields) => {
      for (name, value) in fields {
        let name = name.replace('\\', r"\\").replace('.', r"\.");
        let name = if parent.is_empty() {
          name
        } else {
          format!("{parent}.{name}")
        };
        collect(&name, value, names);
        names.insert(name);
      }
    }
    _ => {}
  }
}

/// These bytes read as Base64, as a part of a web address and as JSON.
fn forms(bytes: &[u8]) -> Vec<Vec<u8>> {
  // Nobody knows where in a longer text the Base64 starts, so each of the four places gets a try.
  let mut forms: Vec<_> = (0..4).map(|start| from_base64(bytes, start)).collect();
  forms.push(from_url(bytes));
  forms.push(from_json(bytes));
  forms
}

fn from_base64(bytes: &[u8], start: usize) -> Vec<u8> {
  let config = GeneralPurposeConfig::new()
    .with_decode_allow_trailing_bits(true)
    .with_decode_padding_mode(DecodePaddingMode::RequireNone);
  let engine = GeneralPurpose::new(&STANDARD, config);
  let plain: Vec<_> = bytes
    .iter()
    .map(|byte| match byte {
      b'-' => b'+',
      b'_' => b'/',
      byte => *byte,
    })
    .collect();
  plain
    .split(|byte| !byte.is_ascii_alphanumeric() && !b"+/".contains(byte))
    .filter_map(|run| run.get(start..))
    .flat_map(|run| {
      // One letter alone holds no whole byte.
      let end = if run.len() % 4 == 1 { run.len() - 1 } else { run.len() };
      let mut decoded = engine.decode(&run[..end]).unwrap();
      decoded.push(b' ');
      decoded
    })
    .collect()
}

fn from_hex(digits: Option<&[u8]>) -> Option<u32> {
  u32::from_str_radix(std::str::from_utf8(digits?).ok()?, 16).ok()
}

fn from_json(bytes: &[u8]) -> Vec<u8> {
  let mut plain = Vec::new();
  let mut at = 0;
  while let Some(&byte) = bytes.get(at) {
    at += 1;
    if byte != b'\\' {
      plain.push(byte);
      continue;
    }
    let letter = from_hex(bytes.get(at + 1..at + 5)).and_then(char::from_u32);
    if let (Some(b'u'), Some(letter)) = (bytes.get(at), letter) {
      plain.extend(letter.to_string().bytes());
      at += 5;
    }
  }
  plain
}

fn from_url(bytes: &[u8]) -> Vec<u8> {
  let mut plain = Vec::new();
  let mut at = 0;
  while let Some(&byte) = bytes.get(at) {
    at += 1;
    match from_hex(bytes.get(at..at + 2)) {
      Some(code) if byte == b'%' => {
        plain.push(code as u8);
        at += 2;
      }
      _ => plain.push(byte),
    }
  }
  plain
}

fn id(number: u8) -> ItemId {
  format!("{number:016x}").try_into().unwrap()
}

/// These bytes as a text in small letters, in each form that a text in them can have.
fn readings(bytes: &[u8]) -> Vec<String> {
  let once: Vec<_> = forms(bytes);
  let twice = once.iter().flat_map(|form| forms(form));
  [bytes.to_vec()]
    .into_iter()
    .chain(twice)
    .chain(once.iter().cloned())
    .map(|form| String::from_utf8_lossy(&form).to_lowercase())
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  mod find {
    use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
    use pretty_assertions::assert_eq;

    use super::*;

    const PLACE: Place = Place::TrueNasKey;

    fn in_json(text: &str) -> String {
      text.bytes().map(|byte| format!("\\u{byte:04X}")).collect()
    }

    fn in_url(text: &str) -> String {
      text.bytes().map(|byte| format!("%{byte:02x}")).collect()
    }

    #[test]
    fn it_finds_a_mark_in_base64_wherever_it_starts() {
      // The last two bytes are no text. They give the two characters that differ between the kinds of Base64.
      for before in [&b""[..], b"s", b"sa", b"sam", b"sam:", b"\xfb\xff"] {
        for after in ["", "x", "xy"] {
          let text = [before, PLACE.mark().as_bytes(), after.as_bytes()].concat();
          for encoded in [BASE64_STANDARD.encode(&text), BASE64_URL_SAFE_NO_PAD.encode(&text)] {
            for around in ["", "a", "a/b", "abc"] {
              let line = format!("https://box.lan/{around}{encoded}{around}");
              assert_eq!(find(line.as_bytes()), BTreeSet::from([PLACE]), "{line}");
            }
          }
        }
      }
    }

    #[test]
    fn it_finds_a_mark_in_each_form() {
      let mark = PLACE.mark();
      for (name, form) in [
        ("plain", mark.clone()),
        ("capitals", mark.to_uppercase()),
        ("url", in_url(&mark)),
        ("json", in_json(&mark)),
        ("json in url", in_url(&in_json(&mark))),
        ("url in base64", BASE64_STANDARD.encode(in_url(&mark))),
      ] {
        let text = format!("{{\"a\":\"b{form}c\"}}");
        assert_eq!(find(text.as_bytes()), BTreeSet::from([PLACE]), "{name}");
      }
    }

    #[test]
    fn it_finds_nothing_in_other_bytes() {
      assert_eq!(find(b"% \\u \\ %z %\xff\xfe zq29mark28qz zq2=="), BTreeSet::new());
    }
  }

  mod find_texts {
    use base64::prelude::BASE64_STANDARD;
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_finds_each_text_in_any_form() {
      let texts = ["127.0.0.1:80", "127.0.0.1:81", "Box.lan"].map(str::to_owned);
      let bytes = format!("{} http%3A%2F%2FBOX.lan", BASE64_STANDARD.encode("a 127.0.0.1:81"));
      let found: Vec<_> = find_texts(bytes.as_bytes(), &texts).into_iter().collect();
      assert_eq!(found, texts[1..]);
    }
  }

  mod forbidden {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_lets_out_the_names_of_disks_and_apps_and_their_versions() {
      let all: String = Place::ALL.iter().map(|place| place.mark()).collect();
      let allowed: Vec<_> = Place::ALL
        .into_iter()
        .filter(|place| !forbidden(all.as_bytes()).contains(place))
        .collect();
      assert_eq!(
        allowed,
        [Place::App, Place::AppVersion, Place::Disk, Place::NewAppVersion]
      );
    }
  }

  mod setup {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_marks_every_place_together_with_the_readings_and_the_error() {
      let setup = serde_json::to_string(&setup()).unwrap();
      let text = setup + &serde_json::to_string(&snapshots()).unwrap() + &error();
      assert_eq!(find(text.as_bytes()), Place::ALL.into_iter().collect());
    }
  }

  mod unlisted {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_names_each_field_that_should_not_be_there() {
      let json = br#"{"id":1,"sender":{"name":"Mako","os":null},"cards":[{"title":"a"},{"color":3}]}"#;
      let listed = ["id", "sender", "sender.name", "cards", "cards.title", "missing"];
      let names: Vec<_> = unlisted(json, &listed).into_iter().collect();
      assert_eq!(names, ["cards.color", "sender.os"]);
    }

    #[test]
    fn it_tells_a_name_with_a_dot_from_a_field_in_another() {
      let listed = ["embeds", "embeds.fields"];
      assert_eq!(unlisted(br#"{"embeds":[{"fields":1}]}"#, &listed), BTreeSet::new());
      let names: Vec<_> = unlisted(br#"{"embeds.fields":1}"#, &listed).into_iter().collect();
      assert_eq!(names, [r"embeds\.fields"]);
    }
  }
}
