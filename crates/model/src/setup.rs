//! What the watcher is told to do: which hosts it watches, what is worth an alert, and where alerts go.
//!
//! Each part comes in two forms. `Setup` holds secrets, and only the watcher keeps it. `ShownSetup` is what a Mako gets
//! to see, and has no place for a secret. A Mako sends a new or changed part in the first form. There a secret that is
//! `None` means "keep the one you have".

mod address;
mod check;
mod destination;
mod edit;
mod host;
mod rule;

use std::collections::HashSet;

pub use address::Dsn;
pub use check::{CheckError, Field, Limits, NAME, Problem, check_name};
pub use destination::{
  Destination, Header, Origin, Outside, Region, Service, ServiceKind, ShownDestination, ShownService,
};
pub use edit::{Edit, EditRefusal, ItemEdit, ShownItem};
use getset::{CopyGetters, Getters};
pub use host::{HostSource, ShownHost, ShownSource, WatchedHost};
pub use rule::{Condition, Rule, RuleHosts, RuleMetric, Sensor, Starter};
use serde::{Deserialize, Serialize};

use crate::Bytes;

/// One host, rule or destination of the setup. Its ID never changes, and its version goes up with each change, so two
/// Makos can tell whether they mean the same one.
#[derive(Clone, CopyGetters, Debug, Deserialize, Eq, Getters, PartialEq, Serialize)]
pub struct Item<T> {
  #[getset(get_copy = "pub")]
  id: ItemId,
  #[getset(get = "pub")]
  value: T,
  #[getset(get_copy = "pub")]
  version: u64,
}

impl<T> Item<T> {
  pub fn new(id: ItemId, value: T) -> Self {
    Self {
      id,
      value,
      version: 1,
    }
  }

  /// Puts another value in the place of this one.
  pub fn changed(&self, value: T) -> Self {
    Self {
      id: self.id,
      value,
      version: self.version + 1,
    }
  }

  /// The same item in its other form.
  pub fn map<U>(&self, change: impl FnOnce(&T) -> U) -> Item<U> {
    Item {
      id: self.id,
      value: change(&self.value),
      version: self.version,
    }
  }
}

pub type ItemId = Bytes<8>;

/// The lists of a setup.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ListKind {
  Destinations,
  Hosts,
  Rules,
}

impl ListKind {
  /// How many items the list takes.
  pub const fn most(self) -> usize {
    match self {
      Self::Destinations => 20,
      Self::Hosts => 200,
      Self::Rules => 100,
    }
  }
}

/// A part with a name that no other of its kind may have. Both forms of a part have one, so Mako and the watcher check
/// it with the same code.
pub trait Named {
  const LIST: ListKind;

  fn name(&self) -> &str;
}

/// All that the watcher keeps about what to do, with its secrets.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Setup {
  pub destinations: Vec<Item<Destination>>,
  pub hosts: Vec<Item<WatchedHost>>,
  pub outside: Option<Item<Outside>>,
  pub rules: Vec<Item<Rule>>,
}

impl Setup {
  /// Checks every part, and that no secret is missing but the keys of hosts, which come from Mako. No two parts may have
  /// the same ID. It gives back what to keep, with the ID and the version of each part as they were. This is for a setup
  /// that comes from a file.
  pub fn checked(mut self) -> Result<Self, CheckError> {
    let mut ids = HashSet::new();
    let destinations = self.destinations.iter().map(Item::id);
    let hosts = self.hosts.iter().map(Item::id);
    let outside = self.outside.iter().map(Item::id);
    let rules = self.rules.iter().map(Item::id);
    if !destinations
      .chain(hosts)
      .chain(outside)
      .chain(rules)
      .all(|id| ids.insert(id))
    {
      return Err(CheckError::new(Field::List, Problem::Taken));
    }
    for item in &mut self.destinations {
      item.value = item.value.clone().checked()?;
      item.value.check_secrets()?;
    }
    for item in &self.destinations {
      check::check_name(&item.value, Some(item.id), &self.destinations)?;
    }
    // Mako takes any number of hosts, also two whose names differ only in case, so the names say nothing about the file.
    for item in &self.hosts {
      item.value.check()?;
    }
    for item in &self.rules {
      item.value.check()?;
      check::check_name(&item.value, Some(item.id), &self.rules)?;
      item.value.check_starter(Some(item.id), &self.rules)?;
    }
    if let Some(outside) = &mut self.outside {
      outside.value = outside.value.clone().checked()?;
    }
    Ok(self)
  }

  /// What a Mako may see.
  pub fn shown(&self) -> ShownSetup {
    ShownSetup {
      destinations: self
        .destinations
        .iter()
        .map(|item| item.map(Destination::shown))
        .collect(),
      hosts: self.hosts.iter().map(|item| item.map(WatchedHost::shown)).collect(),
      outside: self.outside.as_ref().map(|item| item.map(Outside::shown)),
      rules: self.rules.clone(),
    }
  }
}

/// The setup as a Mako sees it. It says that a secret is there, and has no field that could hold one.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct ShownSetup {
  pub destinations: Vec<Item<ShownDestination>>,
  pub hosts: Vec<Item<ShownHost>>,
  pub outside: Option<Item<Option<Origin>>>,
  pub rules: Vec<Item<Rule>>,
}

impl ShownSetup {
  /// The item with this ID, whatever it is.
  pub fn item(&self, id: ItemId) -> Option<ShownItem> {
    let destination = || self.destinations.iter().find(|item| item.id == id).cloned();
    let host = || self.hosts.iter().find(|item| item.id == id).cloned();
    let outside = || self.outside.clone().filter(|item| item.id == id);
    let rule = || self.rules.iter().find(|item| item.id == id).cloned();
    destination()
      .map(ShownItem::Destination)
      .or_else(|| host().map(ShownItem::Host))
      .or_else(|| outside().map(ShownItem::Outside))
      .or_else(|| rule().map(ShownItem::Rule))
  }

  /// The version of the item with this ID, whatever it is.
  pub fn version_of(&self, id: ItemId) -> Option<u64> {
    let destinations = self.destinations.iter().map(|item| (item.id, item.version));
    let hosts = self.hosts.iter().map(|item| (item.id, item.version));
    let outside = self.outside.iter().map(|item| (item.id, item.version));
    let rules = self.rules.iter().map(|item| (item.id, item.version));
    let mut items = destinations.chain(hosts).chain(outside).chain(rules);
    items.find(|(there, _)| *there == id).map(|(_, version)| version)
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::Secret;

  /// It stands in each place that can hold a secret.
  const MARK: &str = "00MARKED00";

  fn id(number: u8) -> ItemId {
    format!("{number:016x}").try_into().unwrap()
  }

  fn secret(text: &str) -> Option<Secret> {
    Some(Secret::new(text))
  }

  fn setup() -> Setup {
    let services = [
      Service::Discord {
        address: secret(&format!("https://discord.com/api/webhooks/1/{MARK}")),
      },
      Service::PagerDuty {
        key: secret(&format!("{MARK:0<32}")),
        region: Region::Eu,
      },
      Service::Sentry {
        dsn: secret(&format!("https://{MARK}@o0.ingest.sentry.io/0")),
      },
      Service::Webhook {
        address: secret(&format!("http://sam:{MARK}@192.0.2.20:8123/{MARK}?key={MARK}")),
        header: Some(Header {
          name: "Authorization".into(),
          value: secret(MARK),
        }),
      },
    ];
    let hosts = [
      WatchedHost::new("build-01", "build-01.lan:7332", HostSource::Agent),
      WatchedHost::new("pi", "sam@pi.lan", HostSource::Ssh),
      WatchedHost::new("nas", "nas.lan", true_nas(secret(MARK))),
    ];
    let rule = Rule::new(
      "Host down",
      Condition::HostDown {
        minutes: 5,
      },
      RuleHosts::Some(vec![id(1)]),
      vec![id(10)],
      Some(Starter::HostDown),
    );
    let outside = Outside {
      address: Secret::new(format!("https://sam:{MARK}@ping.example.com/{MARK}")),
    };
    Setup {
      destinations: (10..)
        .zip(services)
        .map(|(at, service)| Item::new(id(at), Destination::new(&format!("Place {at}"), service)))
        .collect(),
      hosts: (1..).zip(hosts).map(|(at, host)| Item::new(id(at), host)).collect(),
      outside: Some(Item::new(id(30), outside)),
      rules: vec![Item::new(id(20), rule)],
    }
  }

  fn true_nas(key: Option<Secret>) -> HostSource {
    HostSource::TrueNas {
      certificate: "0".repeat(64),
      key,
      key_owner: "sam".into(),
    }
  }

  mod check_name {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_refuses_a_name_that_differs_only_in_case_but_not_its_own() {
      let hosts = setup().shown().hosts;
      let host = WatchedHost::new(" NAS ", "nas.lan", HostSource::Agent);
      let taken = Err(CheckError::new(Field::Name, Problem::Taken));
      assert_eq!(check_name(&host, None, &hosts), taken);
      assert_eq!(check_name(&host, Some(id(1)), &hosts), taken);
      assert_eq!(check_name(&host, Some(id(3)), &hosts), Ok(()));
    }

    #[test]
    fn it_takes_as_many_as_the_list_holds() {
      let places = |count: u8| {
        let place = |at: u8| {
          Destination::new(
            &at.to_string(),
            Service::Discord {
              address: None,
            },
          )
        };
        (0..count).map(|at| Item::new(id(at), place(at))).collect::<Vec<_>>()
      };
      let new = Destination::new(
        "new",
        Service::Discord {
          address: None,
        },
      );
      assert_eq!(check_name(&new, None, &places(19)), Ok(()));
      let full = Problem::Full {
        most: 20,
      };
      assert_eq!(
        check_name(&new, None, &places(20)),
        Err(CheckError::new(Field::List, full))
      );
      assert_eq!(check_name(&new, Some(id(3)), &places(20)), Ok(()));
    }
  }

  mod destination {
    use super::*;

    mod checked {
      use pretty_assertions::assert_eq;

      use super::*;

      fn webhook(name: &str, value: Option<Secret>) -> Service {
        Service::Webhook {
          address: secret(" http://box.lan/hook "),
          header: Some(Header {
            name: name.into(),
            value,
          }),
        }
      }

      #[test]
      fn it_keeps_a_secret_without_the_spaces_around_it() {
        let place = Destination::new(" Home ", webhook("Token ", secret(" 0000\n")));
        let kept = Service::Webhook {
          address: secret("http://box.lan/hook"),
          header: Some(Header {
            name: "Token".into(),
            value: secret("0000"),
          }),
        };
        assert_eq!(place.checked(), Ok(Destination::new("Home", kept)));
      }

      #[test]
      fn it_names_the_field_and_never_what_was_typed() {
        let bad = format!("{MARK} é");
        for (service, field) in [
          (
            Service::Discord {
              address: secret(&bad),
            },
            Field::Address,
          ),
          (
            Service::PagerDuty {
              key: secret(&bad),
              region: Region::Us,
            },
            Field::Key,
          ),
          (
            Service::Sentry {
              dsn: secret(&bad),
            },
            Field::Key,
          ),
          (
            Service::Webhook {
              address: secret(&bad),
              header: None,
            },
            Field::Address,
          ),
          (webhook(&bad, None), Field::HeaderName),
          (webhook("Token", secret(&bad)), Field::HeaderValue),
        ] {
          let error = Destination::new("place", service).checked().unwrap_err();
          assert_eq!(error.field, field);
          assert!(!format!("{error} {error:?}").contains(MARK), "{error}");
        }
      }
    }

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_skips_a_field_and_names_a_service_that_it_does_not_know() {
        let known = r#"{"name":"a","color":1,"service":{"sentry":{"dsn":null,"tier":2}}}"#;
        let expected = Destination::new(
          "a",
          Service::Sentry {
            dsn: None,
          },
        );
        assert_eq!(serde_json::from_str::<Destination>(known).unwrap(), expected);
        let unknown = r#"{"name":"a","service":{"pigeon":{}}}"#;
        let error = serde_json::from_str::<Destination>(unknown).unwrap_err().to_string();
        assert!(error.contains("pigeon"), "{error}");
      }
    }
  }

  mod item {
    use super::*;

    mod changed {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_id_and_raises_the_version() {
        let item = Item::new(id(1), "a").changed("b");
        assert_eq!((item.id(), *item.value(), item.version()), (id(1), "b", 2));
      }
    }
  }

  mod limits {
    use super::*;

    mod parse {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_tells_each_way_to_be_wrong_apart() {
        let load = RuleMetric::Load.limits();
        assert_eq!(load.parse(" 8.5 "), Ok(8.5));
        for wrong in ["abc", "1e3", "inf", "nan", "1.2.3", "8,5", "-"] {
          assert_eq!(load.parse(wrong), Err(Problem::NotANumber), "{wrong}");
        }
        assert_eq!(load.parse(" "), Err(Problem::Missing));
        assert_eq!(
          load.parse("0"),
          Err(Problem::TooLow {
            lowest: 0.1
          })
        );
        assert_eq!(
          load.parse("-3"),
          Err(Problem::TooLow {
            lowest: 0.1
          })
        );
        assert_eq!(
          load.parse("1000.1"),
          Err(Problem::TooHigh {
            highest: 1000.0
          })
        );
        assert_eq!(
          load.parse("8.55"),
          Err(Problem::TooManyDecimals {
            most: 1
          })
        );
        assert_eq!(
          Limits::MINUTES.parse("5.5"),
          Err(Problem::TooManyDecimals {
            most: 0
          })
        );
      }
    }
  }

  mod list_kind {
    use super::*;

    mod most {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_each_list_its_own() {
        let most = [ListKind::Destinations, ListKind::Hosts, ListKind::Rules].map(ListKind::most);
        assert_eq!(most, [20, 200, 100]);
      }
    }
  }

  mod origin {
    use super::*;

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_drops_all_but_the_start_of_an_address() {
        let origin: Origin = serde_json::from_str(r#""https://sam:pass@box.lan:8443/path?key=1#part""#).unwrap();
        assert_eq!(origin.to_string(), "https://box.lan:8443");
        assert!(serde_json::from_str::<Origin>(r#""ftp://box.lan""#).is_err());
      }
    }

    mod of {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_leaves_out_the_usual_port() {
        assert_eq!(
          Origin::of("http://[fd00::9]:80/a").unwrap().to_string(),
          "http://[fd00::9]"
        );
      }
    }
  }

  mod setup {
    use super::*;

    mod checked {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_finds_a_starter_that_is_there_twice_and_needs_no_key_of_a_host() {
        assert_eq!(setup().checked(), Ok(setup()));
        let mut keyless = setup();
        keyless.hosts[2] = keyless.hosts[2].changed(WatchedHost::new("nas", "nas.lan", true_nas(None)));
        assert!(keyless.checked().is_ok());
        let mut twice = setup();
        let rule = twice.rules[0].value();
        let copy = Rule::new("Other", rule.condition(), RuleHosts::Every, Vec::new(), rule.starter());
        twice.rules.push(Item::new(id(21), copy));
        assert_eq!(twice.checked(), Err(CheckError::new(Field::Starter, Problem::Taken)));
      }

      #[test]
      fn it_refuses_a_destination_or_a_rule_whose_name_is_taken_and_a_host_with_a_wrong_address() {
        let mut destinations = setup();
        let copy = Destination::new("PLACE 10", destinations.destinations[0].value().service().clone());
        destinations.destinations.push(Item::new(id(14), copy));
        let mut rules = setup();
        let condition = rules.rules[0].value().condition();
        let copy = Rule::new("HOST DOWN", condition, RuleHosts::Every, Vec::new(), None);
        rules.rules.push(Item::new(id(21), copy));
        let mut hosts = setup();
        hosts.hosts[0] = hosts.hosts[0].changed(WatchedHost::new("box", "sam@box.lan", HostSource::Agent));
        for (setup, field, problem) in [
          (destinations, Field::Name, Problem::Taken),
          (rules, Field::Name, Problem::Taken),
          (hosts, Field::Address, Problem::WrongAddress),
        ] {
          assert_eq!(setup.checked(), Err(CheckError::new(field, problem)));
        }
      }

      #[test]
      fn it_refuses_a_destination_without_its_secret() {
        for (service, field) in [
          (
            Service::Discord {
              address: None,
            },
            Field::Address,
          ),
          (
            Service::PagerDuty {
              key: None,
              region: Region::Us,
            },
            Field::Key,
          ),
          (
            Service::Sentry {
              dsn: None,
            },
            Field::Key,
          ),
          (
            Service::Webhook {
              address: None,
              header: None,
            },
            Field::Address,
          ),
          (
            Service::Webhook {
              address: secret("https://box.lan"),
              header: Some(Header {
                name: "Token".into(),
                value: None,
              }),
            },
            Field::HeaderValue,
          ),
        ] {
          let mut setup = setup();
          setup.destinations = vec![Item::new(id(10), Destination::new("place", service))];
          assert_eq!(setup.checked(), Err(CheckError::new(field, Problem::Missing)));
        }
      }

      #[test]
      fn it_refuses_an_id_that_two_parts_share() {
        let changes: [fn(&mut Setup); 4] = [
          |setup| {
            let value = Destination::new("Other", setup.destinations[0].value().service().clone());
            setup.destinations.push(Item::new(setup.destinations[0].id(), value));
          },
          |setup| setup.hosts[0].id = setup.hosts[1].id,
          |setup| setup.hosts[0].id = setup.rules[0].id,
          |setup| setup.hosts[0].id = setup.outside.as_ref().unwrap().id,
        ];
        for (at, change) in changes.into_iter().enumerate() {
          let mut setup = setup();
          change(&mut setup);
          let taken = Err(CheckError::new(Field::List, Problem::Taken));
          assert_eq!(setup.checked(), taken, "{at}");
        }
      }
    }

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_back_what_it_wrote() {
        let written = serde_json::to_string(&setup()).unwrap();
        assert_eq!(serde_json::from_str::<Setup>(&written).unwrap(), setup());
      }
    }

    mod fmt {
      use super::*;

      #[test]
      fn it_prints_no_secret_in_either_form() {
        let setup = setup();
        let mut printed = format!("{setup:?} {setup:#?} {:?}", setup.shown());
        for item in &setup.destinations {
          printed += &format!("{:?}", item.value().service());
        }
        for item in &setup.hosts {
          printed += &format!("{:?} {:?}", item.value().source(), item.value().target());
        }
        printed += &format!("{:?}", setup.outside);
        assert!(!printed.contains(MARK), "{printed}");
      }
    }

    mod shown {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_says_what_is_there_and_holds_no_secret() {
        let shown = setup().shown();
        let sent = serde_json::to_string(&shown).unwrap();
        assert!(!sent.contains(MARK) && !sent.contains("sam:"), "{sent}");
        let origin = |address: &str| Origin::of(address);
        let services: Vec<_> = shown
          .destinations
          .iter()
          .map(|item| item.value().service().clone())
          .collect();
        assert_eq!(
          services,
          [
            ShownService::Discord {
              address: origin("https://discord.com")
            },
            ShownService::PagerDuty {
              has_key: true,
              region: Region::Eu
            },
            ShownService::Sentry {
              address: origin("https://o0.ingest.sentry.io")
            },
            ShownService::Webhook {
              address: origin("http://192.0.2.20:8123"),
              header: Some("Authorization".into()),
            },
          ]
        );
        assert_eq!(
          shown.outside.unwrap().value().as_ref().unwrap().to_string(),
          "https://ping.example.com"
        );
      }
    }
  }

  mod shown_setup {
    use super::*;

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_back_what_it_wrote() {
        let shown = serde_json::to_string(&setup().shown()).unwrap();
        assert_eq!(serde_json::from_str::<ShownSetup>(&shown).unwrap(), setup().shown());
      }
    }
  }

  mod watched_host {
    use super::*;

    mod check {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_follows_the_rules_for_an_address_on_servers() {
        for (address, source, expected) in [
          ("box.lan:7332", HostSource::Agent, Ok(())),
          ("sam@box.lan", HostSource::Agent, Err(Problem::WrongAddress)),
          ("sam@box.lan", HostSource::Ssh, Ok(())),
          ("-oProxyCommand=id", HostSource::Ssh, Err(Problem::WrongAddress)),
          ("https://nas.lan", true_nas(None), Ok(())),
          ("nas.lan/ui", true_nas(None), Err(Problem::WrongAddress)),
          ("http://nas.lan", true_nas(None), Err(Problem::PlainHttp)),
          ("", HostSource::Agent, Err(Problem::Missing)),
          ("", HostSource::Local, Ok(())),
        ] {
          let host = WatchedHost::new("box", address, source);
          let expected = expected.map_err(|problem| CheckError::new(Field::Address, problem));
          assert_eq!(host.check(), expected, "{address}");
        }
        let long = WatchedHost::new("box", &"a".repeat(261), HostSource::Ssh);
        let problem = Problem::TooLong {
          length: 261,
          most: 260,
        };
        assert_eq!(long.check(), Err(CheckError::new(Field::Address, problem)));
      }

      #[test]
      fn it_takes_a_name_of_one_to_a_hundred_characters_on_one_line() {
        let check = |name: &str| {
          let host = WatchedHost::new(name, "box.lan", HostSource::Agent);
          host.check().map_err(|error| (error.field, error.problem))
        };
        assert_eq!(check(&"é".repeat(100)), Ok(()));
        let long = Problem::TooLong {
          length: 101,
          most: 100,
        };
        assert_eq!(check(&"é".repeat(101)), Err((Field::Name, long)));
        assert_eq!(check(" "), Err((Field::Name, Problem::Missing)));
        assert_eq!(check("a\u{7}b"), Err((Field::Name, Problem::ControlCharacter)));
      }

      #[test]
      fn it_wants_the_owner_and_the_certificate_of_a_truenas_host() {
        let check = |certificate: &str, key_owner: &str| {
          let source = HostSource::TrueNas {
            certificate: certificate.into(),
            key: None,
            key_owner: key_owner.into(),
          };
          WatchedHost::new("nas", "nas.lan", source).check()
        };
        let certificate = "0".repeat(64);
        assert_eq!(check(&certificate, "sam"), Ok(()));
        assert_eq!(
          check(&certificate, ""),
          Err(CheckError::new(Field::KeyOwner, Problem::Missing))
        );
        let wrong = Err(CheckError::new(Field::Certificate, Problem::WrongCertificate));
        assert_eq!(check("0000", "sam"), wrong);
      }
    }
  }
}
