//! The fields that can travel to another Mako. Only names link the lists in this file.

mod colors;
mod read;

use std::path::Path;

pub use colors::Selection;
use mako_model::{Condition, Item, ItemId, Metric, Region, RuleHosts, ShownService, ShownSetup, Starter};
pub use read::Refusal;
use serde::{
  Deserialize, Deserializer, Serialize,
  de::{DeserializeOwned, IgnoredAny},
};

use crate::{
  Clock, DiskScale, DocsTab, Error, Gem, GraphSmoothing, History, Host, InstallUpdates, Layout, Mode, NetworkScale,
  NetworkUnits, Panel, Redraw, Settings, SourceType, Temperature, Units,
  layout::{SavedSize, read_sizes},
};

const HOSTS: usize = 200;
const KIND: &str = "mako-setup";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
  pub name: String,
  pub service: Service,
}

impl Destination {
  pub fn all(settings: &Settings, setup: &ShownSetup) -> Vec<Item<Self>> {
    let mut places = setup.destinations.clone();
    for item in &settings.waiting().destinations {
      if !places.iter().any(|saved| saved.id() == item.id()) {
        places.push(item.map(|destination| destination.incomplete().shown()));
      }
    }
    places
      .iter()
      .map(|item| {
        let service = match item.value().service() {
          ShownService::Discord {
            ..
          } => Service::Discord,
          ShownService::PagerDuty {
            region, ..
          } => Service::PagerDuty {
            region: *region,
          },
          ShownService::Sentry {
            ..
          } => Service::Sentry,
          ShownService::Webhook {
            header, ..
          } => Service::Webhook {
            header: header.clone(),
          },
        };
        item.map(|_| Destination {
          name: item.value().name().clone(),
          service,
        })
      })
      .collect()
  }

  pub fn incomplete(&self) -> mako_model::Destination {
    let service = match &self.service {
      Service::Discord => mako_model::Service::Discord {
        address: None,
      },
      Service::PagerDuty {
        region,
      } => mako_model::Service::PagerDuty {
        key: None,
        region: *region,
      },
      Service::Sentry => mako_model::Service::Sentry {
        dsn: None,
      },
      Service::Webhook {
        header,
      } => mako_model::Service::Webhook {
        address: None,
        header: header.as_ref().map(|name| mako_model::Header {
          name: name.clone(),
          value: None,
        }),
      },
    };
    mako_model::Destination::new(&self.name, service)
  }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
  pub destinations: Vec<Destination>,
  pub hosts: Vec<Server>,
  pub kind: String,
  pub mako: String,
  pub options: Options,
  pub outside: bool,
  pub rules: Vec<Rule>,
  pub saved_at: i64,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub themes: Option<Selection>,
}

impl Export {
  pub fn new(settings: &Settings, setup: &ShownSetup, saved_at: i64) -> Result<Self, Error> {
    if settings.hosts().len() > HOSTS {
      return Err(Error::Invalid(format!("Mako can export at most {HOSTS} hosts.")));
    }
    let hosts = settings
      .hosts()
      .iter()
      .map(|host| {
        let mut server = Server::try_from(host)?;
        if server.source == SourceType::Agent && settings.waiting().approvals.contains(&host.id()) {
          server.approval = true;
        }
        Ok::<_, Error>(server)
      })
      .collect::<Result<_, _>>()?;
    let places = Destination::all(settings, setup);
    let destinations = places.iter().map(|item| item.value().clone()).collect();
    let host = |id: &ItemId| {
      settings
        .hosts()
        .iter()
        .find(|host| host.id() == *id)
        .map(|host| host.name().clone())
    };
    let destination = |id: &ItemId| {
      places
        .iter()
        .find(|item| item.id() == *id)
        .map(|item| item.value().name.clone())
    };
    let rules = setup
      .rules
      .iter()
      .map(|item| {
        let rule = item.value();
        Rule {
          condition: rule.condition(),
          destinations: rule.destinations().iter().filter_map(destination).collect(),
          hosts: match rule.hosts() {
            RuleHosts::Every => None,
            RuleHosts::Some(ids) => Some(ids.iter().filter_map(host).collect()),
          },
          name: rule.name().clone(),
          starter: rule.starter(),
        }
      })
      .collect();
    Ok(Self {
      destinations,
      hosts,
      kind: KIND.into(),
      mako: env!("CARGO_PKG_VERSION").into(),
      options: Options::from(settings),
      outside: setup.outside.is_some() || settings.waiting().outside,
      rules,
      saved_at,
      themes: None,
    })
  }

  pub fn parse(bytes: &[u8]) -> Result<Self, Refusal> {
    read::parse(bytes)
  }

  pub fn read(path: &Path) -> Result<Self, Refusal> {
    read::read(path)
  }

  pub fn bytes(&self) -> Result<Vec<u8>, Error> {
    serde_json::to_vec_pretty(self).map_err(|_| Error::Invalid("Mako could not write the setup.".into()))
  }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub area_overlay: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub background_update: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub check_for_updates: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub clock: Option<Clock>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub disk_scale: Option<DiskScale>,
  /// Empty for the normal sizes, and absent from a file of an older Mako.
  #[serde(default, deserialize_with = "known_sizes", skip_serializing_if = "Option::is_none")]
  pub graph_sizes: Option<Vec<SavedSize<Metric>>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub graph_smoothing: Option<GraphSmoothing>,
  /// Older versions of Mako wrote it. This one has no such option and takes any value.
  #[serde(default, skip_serializing)]
  pub graph_style: IgnoredAny,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub graph_titles: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub history: Option<History>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub install_updates: Option<InstallUpdates>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub log_level: Option<log::LevelFilter>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub mode: Option<Mode>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub network_maximum: Option<u32>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub network_scale: Option<NetworkScale>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub network_units: Option<NetworkUnits>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub overview: Option<Layout>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub panel_order: Option<Vec<Panel>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub redraw: Option<Redraw>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub temperature: Option<Temperature>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub units: Option<Units>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub vim_keys: Option<bool>,
}

impl Options {
  /// Apply only options named by the file. The list records which ones the environment kept.
  pub fn apply(&self, mut settings: Settings, kept: &mut Vec<String>) -> Settings {
    macro_rules! take {
      ($field:ident,$set:ident) => {
        if let Some(value) = &self.$field {
          let key = stringify!($field);
          if crate::File::is_set_outside(key) {
            kept.push(key.to_owned());
          } else {
            settings = settings.$set(value.to_owned());
          }
        }
      };
    }
    take!(area_overlay, with_area_overlay);
    take!(background_update, with_background_update);
    take!(check_for_updates, with_check_for_updates);
    take!(clock, with_clock);
    take!(disk_scale, with_disk_scale);
    take!(graph_smoothing, with_graph_smoothing);
    take!(graph_titles, with_graph_titles);
    take!(history, with_history);
    take!(install_updates, with_install_updates);
    take!(log_level, with_log_level);
    take!(mode, with_mode);
    take!(network_maximum, with_network_maximum);
    take!(network_scale, with_network_scale);
    take!(network_units, with_network_units);
    let holds_rows = ["graphs", "overview"].into_iter().any(crate::File::is_set_outside);
    let holds_sizes = holds_rows || crate::File::is_set_outside("graph_sizes");
    if holds_sizes && self.graph_sizes.is_some() {
      kept.push("graph_sizes".to_owned());
    }
    if !holds_rows {
      let own = settings.overview().sizes();
      let overview = match &self.overview {
        // A file of an older Mako says nothing of sizes, so those that still fit its rows stay.
        Some(overview) => {
          let sizes = self.graph_sizes.as_ref().filter(|_| !holds_sizes).unwrap_or(&own);
          overview.clone().with_sizes(sizes)
        }
        // With no layout in the file, the graphs go to their first places.
        None if holds_sizes => Layout::default().with_sizes(&own),
        None => Layout::default(),
      };
      settings = settings.with_overview(overview);
    } else if self.overview.is_some() {
      kept.push("overview".to_owned());
    }
    take!(panel_order, with_panel_order);
    take!(redraw, with_redraw);
    take!(temperature, with_temperature);
    take!(units, with_units);
    take!(vim_keys, with_vim_keys);
    settings
  }
}

impl From<&Settings> for Options {
  fn from(settings: &Settings) -> Self {
    Self {
      area_overlay: Some(settings.area_overlay()),
      background_update: Some(settings.background_update()),
      check_for_updates: Some(settings.check_for_updates()),
      clock: Some(settings.clock().clone()),
      disk_scale: Some(settings.disk_scale()),
      graph_sizes: Some(settings.overview().sizes()),
      graph_smoothing: Some(settings.graph_smoothing()),
      graph_style: IgnoredAny,
      graph_titles: Some(settings.graph_titles()),
      history: Some(settings.history()),
      install_updates: Some(settings.install_updates()),
      log_level: Some(settings.log_level()),
      mode: Some(settings.mode()),
      network_maximum: Some(settings.network_maximum()).filter(|value| (1..=999_999).contains(value)),
      network_scale: Some(settings.network_scale()),
      network_units: Some(settings.network_units()),
      overview: Some(settings.overview().clone().with_sizes(&[])),
      panel_order: Some(once(settings.panel_order())),
      redraw: Some(settings.redraw()),
      temperature: Some(settings.temperature()),
      units: Some(settings.units()),
      vim_keys: Some(settings.vim_keys()),
    }
  }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
  pub condition: Condition,
  pub destinations: Vec<String>,
  /// None covers every host, including those added later.
  pub hosts: Option<Vec<String>>,
  pub name: String,
  pub starter: Option<Starter>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub address: Option<String>,
  pub approval: bool,
  pub color: Gem,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub cpu_name: Option<String>,
  pub description: String,
  pub docs_tab: Option<DocsTab>,
  /// As in the settings. A file of an older Mako has none, so Latency and Load show.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub hidden_panels: Vec<Panel>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub interface: Option<String>,
  /// Holds nothing for the first layout, and is absent from a file of an older Mako.
  #[serde(default, deserialize_with = "known_layout", skip_serializing_if = "Option::is_none")]
  pub layout: Option<Option<Layout<Panel>>>,
  pub name: String,
  pub panels: Option<Vec<Panel>>,
  pub shows_docs: bool,
  /// The sizes of the rows of its layout.
  #[serde(default, deserialize_with = "known_sizes", skip_serializing_if = "Option::is_none")]
  pub sizes: Option<Vec<SavedSize<Panel>>>,
  pub source: SourceType,
}

impl Server {
  pub fn host(&self) -> Result<Host, Error> {
    let mut host = Host::new(&self.name, self.address.as_deref().unwrap_or_default(), self.source)?
      .with_color(self.color)
      .with_description(self.description.clone())
      .with_docs_tab(self.docs_tab)
      .with_interface(self.interface.clone())
      .with_layout(
        self
          .layout
          .clone()
          .flatten()
          .map(|layout| layout.with_sizes(self.sizes.as_deref().unwrap_or_default())),
      )
      .with_panels(self.panels.clone())
      .with_shows_docs(self.shows_docs);
    host.cpu_name = self.cpu_name.clone();
    host.hidden_panels = self.hidden_panels.clone();
    host.validate()?;
    Ok(host)
  }

  pub fn matches(&self, host: &Host) -> bool {
    self.source == host.source()
      && (self.source == SourceType::Local
        || (self.name == *host.name() && self.address.as_ref() == Some(host.address())))
  }

  pub fn restore(&self, id: ItemId, before: &Settings) -> Result<Host, Error> {
    let mut host = self.host()?;
    host.id = Some(id);
    if let Some(old) = before.hosts().iter().find(|old| old.id() == id) {
      if !self.matches(old) {
        return Err(Error::Invalid("The host changed since the import was planned.".into()));
      }
      host.approval = old.approval.clone();
      host.key_name = old.key_name.clone();
      host.key_owner = old.key_owner.clone();
      if self.layout.is_none() {
        host = host.with_layout(old.layout().clone());
      }
      if host.source() == SourceType::Local {
        host.cpu_name = old.cpu_name.clone();
        host.interface = old.interface.clone();
      }
    }
    Ok(host)
  }
}

impl TryFrom<&Host> for Server {
  type Error = Error;

  fn try_from(host: &Host) -> Result<Self, Error> {
    let remote = host.source() != SourceType::Local;
    if remote && host.validate().is_err() {
      return Err(Error::Invalid(format!(
        "Check the address of {} and remove any password.",
        host.name()
      )));
    }
    Ok(Self {
      address: remote.then(|| host.address().clone()),
      approval: host.approval().is_some(),
      color: host.color(),
      cpu_name: host.cpu_name().clone().filter(|_| remote),
      description: host.description().clone(),
      docs_tab: host.docs_tab(),
      hidden_panels: once(&host.hidden_panels),
      interface: host.interface().clone().filter(|_| remote),
      layout: Some(host.layout().clone().map(|layout| layout.with_sizes(&[]))),
      name: host.name().clone(),
      panels: host.panels.as_deref().map(once),
      shows_docs: host.shows_docs(),
      sizes: Some(host.layout().as_ref().map(Layout::sizes).unwrap_or_default()),
      source: host.source(),
    })
  }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "snake_case")]
pub enum Service {
  Discord,
  PagerDuty { region: Region },
  Sentry,
  Webhook { header: Option<String> },
}

/// What this computer still needs after an import. Only saving a key clears its mark, even if the source changes.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Waiting {
  pub approvals: Vec<ItemId>,
  pub destinations: Vec<Item<Destination>>,
  pub keys: Vec<ItemId>,
  /// Whether nobody can read `keys` in the settings file. `Settings::with_marks` then marks every host.
  #[serde(skip)]
  pub lost_keys: bool,
  pub outside: bool,
}

impl Waiting {
  pub fn is_empty(&self) -> bool {
    self.approvals.is_empty() && self.destinations.is_empty() && self.keys.is_empty() && !self.outside
  }
}

fn known_layout<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Option<Layout<Panel>>>, D::Error> {
  let Some(names) = Option::deserialize(deserializer)? else {
    return Ok(Some(None));
  };
  let layout = Layout::from_names(names).ok_or_else(|| serde::de::Error::custom("no layout"))?;
  Ok(Some(Some(layout)))
}

fn known_sizes<'de, D: Deserializer<'de>, T: DeserializeOwned>(
  deserializer: D,
) -> Result<Option<Vec<SavedSize<T>>>, D::Error> {
  read_sizes(deserializer).map(Some)
}

/// Each panel once. A settings file can repeat one, and a setup cannot.
fn once(panels: &[Panel]) -> Vec<Panel> {
  let mut kept = Vec::new();
  for panel in panels {
    if !kept.contains(panel) {
      kept.push(*panel);
    }
  }
  kept
}

#[cfg(test)]
mod tests {
  use mako_model::{Bytes, Header, Item, KnownAgent, Outside, Secret, Setup};
  use serde_json::json;

  use super::*;
  use crate::{LeftApproval, LeftReason};

  pub(super) fn filled() -> (Settings, ShownSetup) {
    let approval = KnownAgent {
      certificate: Bytes::random().unwrap(),
      id: "deadbeef".parse().unwrap(),
      key: Bytes::random().unwrap(),
    };
    let mut host = Host::new("box", "box.lan", SourceType::Agent)
      .unwrap()
      .with_approval(Some(approval.clone()))
      .with_key_name(Some("zq-name".into()))
      .with_key_owner(Some("zq-owner".into()))
      .with_panels(Some(vec![Panel::Cpu]))
      .with_interface(Some("eth1".into()))
      .with_docs_tab(Some(DocsTab::Notes))
      .with_description("Server".into())
      .with_layout(Some(
        Layout::first(&Panel::FIRST, &Panel::ALL).with_height(0, Some(300.0)),
      ))
      .with_shows_docs(true);
    host.cpu_name = Some("CPU".into());
    let settings = Settings::default()
      .with_overview(
        Layout::in_one_box()
          .moved(Metric::Gpu, Metric::Cpu, crate::Place::Right)
          .unwrap()
          .with_height(0, Some(300.0))
          .with_shares(0, &[0.64, 0.36]),
      )
      .with_theme_dark(Some("night".into()))
      .with_theme_light(Some("day".into()))
      .with_docs(Some("zq-docs".into()))
      .with_docs_links(vec!["zq-link".into()])
      .with_left_approval(LeftApproval {
        address: "zq-left.lan".into(),
        certificate: Some(approval.certificate),
        host: "zq-left".into(),
        id: approval.id,
        key: Some(approval.key),
        why: LeftReason::Removed,
      })
      .with_host(host.clone())
      .unwrap();
    let services = [
      mako_model::Service::Discord {
        address: Some(Secret::new("https://zq-chat.example/zq-path")),
      },
      mako_model::Service::PagerDuty {
        key: Some(Secret::new("zq-pager")),
        region: Region::Eu,
      },
      mako_model::Service::Sentry {
        dsn: Some(Secret::new("https://zq-user@zq-sentry.example/1")),
      },
      mako_model::Service::Webhook {
        address: Some(Secret::new(
          "https://zq-user:zq-password@zq-hook.example/zq-path?zq-query",
        )),
        header: Some(Header {
          name: "X-Key".into(),
          value: Some(Secret::new("zq-value")),
        }),
      },
    ];
    let id = || ItemId::random().unwrap();
    let destinations: Vec<_> = services
      .into_iter()
      .enumerate()
      .map(|(n, service)| Item::new(id(), mako_model::Destination::new(&format!("Place {n}"), service)))
      .collect();
    let rule = mako_model::Rule::new(
      "Updates",
      Condition::Update,
      RuleHosts::Some(vec![host.id(), id()]),
      vec![destinations[0].id(), id()],
      Some(Starter::HostDown),
    );
    let outside = Outside {
      address: Secret::new("https://zq-user:zq-password@zq-outside.example"),
    };
    let setup = Setup {
      destinations,
      outside: Some(Item::new(id(), outside)),
      rules: vec![Item::new(id(), rule)],
      ..Setup::default()
    };
    (settings, setup.shown())
  }

  /// The names of all fields of a struct, also of those that a file leaves out.
  fn fields(value: &impl std::fmt::Debug) -> String {
    let text = format!("{value:#?}");
    let lines = text.lines().filter_map(|line| line.strip_prefix("    "));
    let mut fields: Vec<_> = lines
      .filter(|line| line.starts_with(|start: char| start.is_ascii_lowercase()))
      .filter_map(|line| line.split_once(':').map(|(name, _)| name))
      .collect();
    fields.sort_unstable();
    fields.join(" ")
  }

  fn keys(value: &impl Serialize) -> String {
    let value = serde_json::to_value(value).unwrap();
    let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys.join(" ")
  }

  mod export {
    use super::*;

    mod bytes {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_accounts_for_every_source_field() {
        let (settings, setup) = filled();
        let host = &settings.hosts()[0];
        let both = |carried: String, left: &str| {
          let mut names: Vec<_> = carried.split(' ').chain(left.split(' ')).collect();
          names.sort_unstable();
          names.join(" ")
        };
        // What a setup leaves out has to stand here. `overview` carries `graphs`, and the themes go beside the options.
        let left = "docs docs_links font graphs hosts left_approvals orb text_size theme_dark theme_light waiting";
        assert_eq!(fields(&settings), both(keys(&Options::from(&settings)), left));
        assert_eq!(
          fields(host),
          both(keys(&Server::try_from(host).unwrap()), "id key_name key_owner")
        );
        // A settings file leaves out a field that is not set, so `filled` has to set each one.
        assert_eq!((keys(&settings), keys(host)), (fields(&settings), fields(host)));
        assert_eq!(keys(&setup), "destinations hosts outside rules");
        assert_eq!(
          keys(setup.rules[0].value()),
          "condition destinations hosts name starter"
        );
        for (item, fields) in setup
          .destinations
          .iter()
          .zip(["address", "has_key region", "address", "address header"])
        {
          assert_eq!(keys(item.value()), "name service");
          let service = serde_json::to_value(item.value().service()).unwrap();
          assert_eq!(keys(service.as_object().unwrap().values().next().unwrap()), fields);
        }
      }

      #[test]
      fn it_holds_no_secret() {
        let (settings, setup) = filled();
        let export = Export::new(&settings, &setup, 1).unwrap();
        let text = String::from_utf8(export.bytes().unwrap()).unwrap();
        assert!(!text.contains("zq-") && !text.contains("deadbeef"));
        let approval = serde_json::to_value(settings.hosts()[0].approval().unwrap()).unwrap();
        for value in approval.as_object().unwrap().values() {
          assert!(!text.contains(value.as_str().unwrap()));
        }
        assert!(export.outside && export.hosts[0].approval);
        assert_eq!(export.rules[0].hosts, Some(vec!["box".to_owned()]));
        assert_eq!(export.rules[0].destinations, ["Place 0"]);
        assert_eq!(
          export.destinations[1].service,
          Service::PagerDuty {
            region: Region::Eu
          }
        );
        assert_eq!(
          export.destinations[3].service,
          Service::Webhook {
            header: Some("X-Key".into())
          }
        );
        assert_eq!(
          export.bytes().unwrap(),
          Export::new(&settings, &setup, 1).unwrap().bytes().unwrap()
        );
      }

      #[test]
      fn it_writes_an_empty_setup() {
        let mut export = Export::new(&Settings::default(), &ShownSetup::default(), 1).unwrap();
        export.mako = "26.12.3".into();
        assert_eq!(
          String::from_utf8(export.bytes().unwrap()).unwrap(),
          r#"{
  "destinations": [],
  "hosts": [],
  "kind": "mako-setup",
  "mako": "26.12.3",
  "options": {
    "area_overlay": true,
    "background_update": true,
    "check_for_updates": true,
    "clock": "24h",
    "disk_scale": "auto",
    "graph_sizes": [
      {
        "height": 360,
        "row": [
          [
            "cpu"
          ],
          [
            "memory"
          ]
        ],
        "shares": [
          0.64,
          0.36
        ]
      },
      {
        "height": 210,
        "row": [
          [
            "gpu"
          ],
          [
            "disk"
          ],
          [
            "network"
          ]
        ]
      },
      {
        "height": 210,
        "row": [
          [
            "latency"
          ],
          [
            "load"
          ]
        ]
      }
    ],
    "graph_smoothing": "medium",
    "graph_titles": true,
    "history": "30d",
    "install_updates": "ask",
    "log_level": "WARN",
    "mode": "system",
    "network_maximum": 1000,
    "network_scale": "auto",
    "network_units": "bytes",
    "overview": [
      [
        [
          "cpu"
        ],
        [
          "memory"
        ]
      ],
      [
        [
          "gpu"
        ],
        [
          "disk"
        ],
        [
          "network"
        ]
      ],
      [
        [
          "latency"
        ],
        [
          "load"
        ]
      ]
    ],
    "panel_order": [
      "cpu",
      "gpu",
      "memory",
      "storage",
      "network",
      "latency",
      "load",
      "tasks"
    ],
    "redraw": "1s",
    "temperature": "celsius",
    "units": "binary",
    "vim_keys": false
  },
  "outside": false,
  "rules": [],
  "saved_at": 1
}"#
        );
      }
    }

    mod new {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_leaves_out_local_details_and_an_unused_maximum() {
        let local =
          json!({"name":"desk", "source":"local", "address":"zq-address", "cpu_name":"zq-cpu", "interface":"zq-link"});
        let ssh = Host::new("pi", "me@pi.lan", SourceType::Ssh).unwrap();
        let settings = Settings::default()
          .with_host(serde_json::from_value(local).unwrap())
          .unwrap()
          .with_host(ssh)
          .unwrap()
          .with_network_maximum(0);
        let export = Export::new(&settings, &ShownSetup::default(), 1).unwrap();
        let text = String::from_utf8(export.bytes().unwrap()).unwrap();
        assert!(!text.contains("zq-") && !text.contains("network_maximum"));
        assert_eq!(export.hosts[1].address.as_deref(), Some("me@pi.lan"));
      }

      #[test]
      fn it_names_each_panel_once_and_adds_none() {
        let host = |name: &str, panels| {
          Host::new(name, "box.lan", SourceType::Agent)
            .unwrap()
            .with_panels(panels)
        };
        let repeated = vec![Panel::Gpu, Panel::Cpu, Panel::Gpu, Panel::Cpu];
        let settings = Settings::default()
          .with_panel_order(repeated.clone())
          .with_host(host("some", Some(repeated)))
          .unwrap()
          .with_host(host("hidden", Some(Vec::new())))
          .unwrap()
          .with_host(host("untouched", None))
          .unwrap();
        let export = Export::new(&settings, &ShownSetup::default(), 1).unwrap();
        let read = Export::parse(&export.bytes().unwrap()).unwrap();
        let once = Some(vec![Panel::Gpu, Panel::Cpu]);
        assert_eq!(read.options.panel_order, once);
        let panels: Vec<_> = read.hosts.iter().map(|server| server.panels.clone()).collect();
        assert_eq!(panels, [once, Some(Vec::new()), None]);
      }

      #[test]
      fn it_refuses_an_address_with_a_password() {
        for (source, address) in [
          (SourceType::TrueNas, "https://user:password@nas.lan"),
          (SourceType::Ssh, "user:password@pi.lan"),
        ] {
          let mut settings = Settings::default();
          settings
            .hosts
            .push(serde_json::from_value(json!({"name":"box", "source":source, "address":address})).unwrap());
          let error = Export::new(&settings, &ShownSetup::default(), 1)
            .unwrap_err()
            .to_string();
          assert!(error.contains("box") && !error.contains(address));
        }
      }

      #[test]
      fn it_refuses_more_than_two_hundred_hosts() {
        let mut settings = Settings::default();
        settings
          .hosts
          .resize(201, Host::new("pi", "pi.lan", SourceType::Agent).unwrap());
        assert!(
          Export::new(&settings, &ShownSetup::default(), 1)
            .unwrap_err()
            .to_string()
            .contains("200")
        );
      }
    }
  }

  mod options {
    use super::*;

    mod apply {
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::file::tests::file::{CLEAN, program};

      #[test]
      fn it_goes_to_the_first_layout_when_the_file_has_none() {
        std::sync::LazyLock::force(&CLEAN);
        let (settings, _) = filled();
        assert_ne!(settings.overview(), &Layout::default());
        let mut options = Options::from(&settings);
        options.graph_sizes = None;
        options.overview = None;
        let after = options.apply(settings, &mut Vec::new());
        assert_eq!(after.overview(), &Layout::default());
      }

      #[test]
      fn it_keeps_the_sizes_that_fit_when_an_older_file_has_none() {
        std::sync::LazyLock::force(&CLEAN);
        let sized = Layout::in_one_box().with_height(0, Some(300.0));
        let before = Settings::default()
          .with_area_overlay(false)
          .with_overview(sized.clone())
          .with_graph_smoothing(GraphSmoothing::High)
          .with_graph_titles(false);
        let mut options = Options::from(&Settings::default());
        options.area_overlay = None;
        options.graph_sizes = None;
        options.graph_smoothing = None;
        options.graph_titles = None;
        options.overview = Some(Layout::in_one_box());
        let after = options.apply(before.clone(), &mut Vec::new());
        assert_eq!((after.overview(), after.graph_titles()), (&sized, false));
        assert_eq!(after.graph_smoothing(), GraphSmoothing::High);
        assert!(!after.area_overlay());
        let split = Layout::in_one_box()
          .moved(Metric::Gpu, Metric::Cpu, crate::Place::Right)
          .unwrap();
        options.overview = Some(split.clone());
        assert_eq!(options.apply(before.clone(), &mut Vec::new()).overview(), &split);
        // A newer file says what the sizes are.
        let after = Options::from(&Settings::default()).apply(before, &mut Vec::new());
        assert_eq!((after.overview(), after.graph_titles()), (&Layout::default(), true));
        assert_eq!(after.graph_smoothing(), GraphSmoothing::Medium);
        assert!(after.area_overlay());
      }

      #[test]
      fn it_keeps_what_is_set_outside_and_names_it() {
        const CHILD: &str = "MAKO_TEST_KEPT";
        let Ok(names) = std::env::var(CHILD) else {
          for (name, kept) in [
            ("AREA_OVERLAY", "area_overlay"),
            ("GRAPH_TITLES", "graph_titles"),
            ("GRAPH_SIZES", "graph_sizes"),
            ("GRAPHS", "graph_sizes overview"),
          ] {
            let child = program()
              .args(["--exact", std::thread::current().name().unwrap()])
              .env(CHILD, kept)
              .env(format!("MAKO_{name}"), "1")
              .output()
              .unwrap();
            assert!(child.status.success(), "{name}: {child:?}");
          }
          return;
        };
        let (settings, _) = filled();
        let mut kept = Vec::new();
        let after = Options::from(&settings).apply(Settings::default(), &mut kept);
        assert_eq!(kept.join(" "), names);
        let height = match names.as_str() {
          "graph_sizes" => None,
          "area_overlay" | "graph_titles" => Some(300),
          _ => Layout::default().height(0),
        };
        assert_eq!(after.overview().height(0), height);
      }
    }
  }

  mod server {
    use super::*;

    mod restore {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_approval_and_the_key_of_the_same_host_alone() {
        let (settings, _) = filled();
        let host = &settings.hosts()[0];
        let server = Server::try_from(host).unwrap();
        let restored = server.restore(host.id(), &settings).unwrap();
        assert!(restored.approval().is_some() && restored.key_name().is_some() && restored.key_owner().is_some());
        assert_eq!(
          (restored.approval(), restored.key_name(), restored.key_owner()),
          (host.approval(), host.key_name(), host.key_owner())
        );
        let others = [
          Server {
            name: "other".into(),
            ..server.clone()
          },
          Server {
            address: Some("other.lan".into()),
            ..server.clone()
          },
          Server {
            source: SourceType::Ssh,
            ..server
          },
        ];
        for other in others {
          assert!(other.host().is_ok());
          let error = other.restore(host.id(), &settings).unwrap_err().to_string();
          assert_eq!(error, "The host changed since the import was planned.");
        }
      }

      #[test]
      fn it_takes_the_layout_of_the_file_or_keeps_the_one_here() {
        let (settings, _) = filled();
        let host = &settings.hosts()[0];
        let server = Server::try_from(host).unwrap();
        let plain = settings
          .clone()
          .with_changed_host_by("box", |host| host.with_layout(None));
        let restored = |server: &Server, before| server.restore(host.id(), before).unwrap().layout().clone();
        assert_eq!(&restored(&server, &plain), host.layout());
        // The normal layout comes back too.
        let first = Server::try_from(&plain.hosts()[0]).unwrap();
        assert_eq!(restored(&first, &settings), None);
        let older = Server {
          layout: None,
          sizes: None,
          ..server
        };
        assert_eq!(&restored(&older, &settings), host.layout());
      }
    }
  }
}
