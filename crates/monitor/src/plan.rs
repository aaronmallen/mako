//! The question and the work that Mako does if the answer is yes.

use mako_config::{
  Error, LeftApproval, LeftReason, OwnTheme, Settings, SourceType, Themes, check_name,
  setup::{Destination, Export, Options, Selection, Server, Service, Waiting},
};
use mako_model::{Item, ItemId, Rule, RuleHosts, ShownSetup};
use serde::{Deserialize, Serialize};

use crate::{HostState, LeftKey, give_up::left_behind};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Difference {
  pub come: Vec<String>,
  pub go: Vec<String>,
  pub stay: Vec<String>,
}

impl crate::Monitor {
  pub fn plan(&self, export: &Export) -> Result<Plan, crate::ExportError> {
    let watching = self.current()?;
    let mut plan = Plan::new(
      &self.settings(),
      &watching.setup,
      watching.all_alerts,
      &self.hosts(),
      export,
    )?;
    plan.themes = export
      .themes
      .as_ref()
      .map(|choice| ThemePlan::new(choice, &self.themes()))
      .transpose()?;
    Ok(plan)
  }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Plan {
  pub alerts: usize,
  pub approvals: Vec<LeftApproval>,
  pub changed: Vec<(String, String)>,
  pub destinations: Difference,
  pub hosts: Difference,
  pub keys: Vec<LeftKey>,
  pub loses_keys: bool,
  pub options: Options,
  pub outside: Vec<String>,
  pub places: Vec<Item<Destination>>,
  pub renamed: Option<(String, String)>,
  pub rules: Difference,
  pub servers: Vec<Item<Server>>,
  pub shorter: bool,
  pub themes: Option<ThemePlan>,
  pub waiting: Waiting,
  pub watch: Vec<Item<Rule>>,
}

impl Plan {
  pub fn new(
    before: &Settings,
    setup: &ShownSetup,
    alerts: usize,
    states: &[HostState],
    export: &Export,
  ) -> Result<Self, Error> {
    let mut hosts = Difference::default();
    let mut servers = Vec::new();
    let mut renamed = None;
    let mut waiting = Waiting {
      outside: export.outside && setup.outside.is_none(),
      ..Waiting::default()
    };
    for server in &export.hosts {
      let old = before.hosts().iter().find(|host| server.matches(host));
      let id = if let Some(old) = old {
        hosts.stay.push(server.name.clone());
        if old.name() != &server.name {
          renamed = Some((old.name().clone(), server.name.clone()));
        }
        old.id()
      } else {
        hosts.come.push(server.name.clone());
        fresh()?
      };
      if old.is_none() && server.source.uses_keyring() || before.waiting().keys.contains(&id) {
        waiting.keys.push(id);
      }
      if server.approval && old.and_then(mako_config::Host::approval).is_none() {
        waiting.approvals.push(id);
      }
      servers.push(Item::new(id, server.clone()));
    }
    let mut keys = Vec::new();
    let mut loses_keys = false;
    let mut approvals = Vec::new();
    let mut seen = Vec::new();
    for gone in before
      .hosts()
      .iter()
      .filter(|host| !servers.iter().any(|item| item.id() == host.id()))
    {
      hosts.go.push(gone.name().clone());
      loses_keys |= gone.source() == SourceType::TrueNas && !before.waiting().keys.contains(&gone.id());
      keys.extend(LeftKey::of(gone));
      let Some(known) = gone.approval() else { continue };
      let same = |other: &mako_config::Host| {
        other
          .approval()
          .is_some_and(|a| a.key == known.key && a.certificate == known.certificate)
      };
      if seen.contains(&(known.key, known.certificate))
        || before
          .hosts()
          .iter()
          .any(|other| same(other) && servers.iter().any(|item| item.id() == other.id()))
      {
        continue;
      }
      seen.push((known.key, known.certificate));
      let pending;
      let state = if let Some(state) = states.iter().find(|s| s.host().id() == gone.id()) {
        state
      } else {
        pending = HostState::new(gone.clone(), None, vec![]);
        &pending
      };
      approvals.extend(left_behind(
        &Settings::default().with_host(gone.clone())?,
        state,
        LeftReason::Removed,
      ));
    }
    let mut destinations = Difference::default();
    let mut changed = Vec::new();
    let mut places = Vec::new();
    let existing = Destination::all(before, setup);
    for place in &export.destinations {
      let old = existing
        .iter()
        .position(|d| d.value().name.to_lowercase() == place.name.to_lowercase());
      let id = if let Some(index) = old
        && existing[index].value().service == place.service
      {
        destinations.stay.push(place.name.clone());
        existing[index].id()
      } else {
        if let Some(index) = old {
          let why = match (&existing[index].value().service, &place.service) {
            (
              Service::Webhook {
                ..
              },
              Service::Webhook {
                ..
              },
            ) => "The header name changed.",
            (
              Service::PagerDuty {
                ..
              },
              Service::PagerDuty {
                ..
              },
            ) => "The region changed.",
            _ => "The service changed.",
          };
          changed.push((place.name.clone(), why.to_owned()));
        }
        destinations.come.push(place.name.clone());
        fresh()?
      };
      let item = Item::new(id, place.clone());
      if !setup.destinations.iter().any(|old| old.id() == id) {
        waiting.destinations.push(item.clone());
      }
      places.push(item);
    }
    for old in existing
      .iter()
      .filter(|old| !places.iter().any(|item| item.id() == old.id()))
    {
      destinations.go.push(old.value().name.clone());
    }
    let mut rules = Difference {
      go: setup.rules.iter().map(|r| r.value().name().clone()).collect(),
      ..Difference::default()
    };
    let mut watch = Vec::new();
    let missing = || Error::Invalid("A rule names a host or destination outside the setup.".into());
    for rule in &export.rules {
      let hosts = match &rule.hosts {
        None => RuleHosts::Every,
        Some(names) => RuleHosts::Some(
          names
            .iter()
            .map(|name| {
              servers
                .iter()
                .find(|s| &s.value().name == name)
                .map(Item::id)
                .ok_or_else(missing)
            })
            .collect::<Result<_, _>>()?,
        ),
      };
      let targets = rule
        .destinations
        .iter()
        .map(|name| {
          places
            .iter()
            .find(|s| &s.value().name == name)
            .map(Item::id)
            .ok_or_else(missing)
        })
        .collect::<Result<_, _>>()?;
      rules.come.push(rule.name.clone());
      watch.push(Item::new(
        fresh()?,
        Rule::new(&rule.name, rule.condition, hosts, targets, rule.starter),
      ));
    }
    let mut outside = Vec::new();
    let options = export.options.clone();
    let shorter = options.apply(before.clone(), &mut outside).history().days() < before.history().days();
    Ok(Self {
      alerts,
      approvals,
      changed,
      destinations,
      hosts,
      keys,
      loses_keys,
      options,
      outside,
      places,
      renamed,
      rules,
      servers,
      shorter,
      themes: None,
      waiting,
      watch,
    })
  }

  pub fn lost(&self) -> Vec<&'static str> {
    let mut lost = Vec::new();
    if !self.hosts.go.is_empty() {
      lost.push("Readings and trusted certificates of removed hosts");
    }
    if self.loses_keys {
      lost.push("TrueNAS keys");
    }
    if !self.approvals.is_empty() {
      lost.push("Agent approvals");
    }
    if !self.destinations.go.is_empty() {
      lost.push("Destination keys and addresses");
    }
    if self.shorter {
      lost.push("Readings beyond the new history limit");
    }
    if self.alerts > 0 {
      lost.push("Open alerts");
    }
    lost
  }

  pub fn settings(&self, before: &Settings) -> Result<Settings, Error> {
    let mut settings = self.options.apply(before.clone(), &mut Vec::new());
    if let Some(themes) = &self.themes {
      settings = settings
        .with_theme_dark(Some(themes.dark.clone()))
        .with_theme_light(Some(themes.light.clone()));
    }
    for host in before.hosts() {
      settings = settings.without_host(host.name());
    }
    for item in &self.servers {
      settings = settings.with_host(item.value().restore(item.id(), before)?)?;
    }
    for note in &self.approvals {
      settings = settings.with_left_approval(note.clone());
    }
    Ok(settings.with_waiting(self.waiting.clone()))
  }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ThemePlan {
  dark: String,
  pub files: Vec<(String, Vec<u8>)>,
  light: String,
  pub notes: Vec<String>,
}

impl ThemePlan {
  pub fn new(selection: &Selection, folder: &Themes) -> Result<Self, Error> {
    selection.check().map_err(|_| Error::Invalid("Broken themes.".into()))?;
    let mut plan = Self::default();
    let mut names = Vec::new();
    if !selection.colors.is_empty() {
      match folder.folder().read_dir() {
        Ok(entries) => {
          for entry in entries {
            let file = entry?.file_name().to_string_lossy().into_owned();
            if file.to_lowercase().ends_with(".theme") {
              names.push(file[..file.len() - 6].to_owned());
            }
          }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
      }
    }
    names.sort();
    let mut choose = |name: &str| -> Result<String, Error> {
      if let Some(own) = OwnTheme::named(name) {
        return Ok(own.name().into());
      }
      if !selection.colors.contains_key(name) {
        plan.notes.push(format!(
          "{name} comes by name alone. If it is missing here, Mako uses its own colors."
        ));
        return Ok(name.into());
      }
      let mut target = name.to_owned();
      if let Some(found) = names
        .iter()
        .find(|other| other.as_str() == name)
        .or_else(|| names.iter().find(|other| other.to_lowercase() == name.to_lowercase()))
      {
        if folder.read(found).is_ok_and(|theme| selection.same(name, &theme)) {
          plan.notes.push(format!("Mako keeps {found}. It has the same colors."));
          return Ok(found.clone());
        }
        for n in 2.. {
          let suffix = format!("-{n}");
          target = format!("{}{suffix}", name.chars().take(64 - suffix.len()).collect::<String>());
          if check_name(
            &target,
            names
              .iter()
              .map(String::as_str)
              .chain([selection.dark.as_str(), selection.light.as_str()]),
          )
          .is_ok()
          {
            break;
          }
        }
        plan.notes.push(format!(
          "{name} comes as {target}, since a theme here has that name and other colors."
        ));
      } else {
        plan.notes.push(format!("Mako adds {name}."));
      }
      names.push(target.clone());
      plan.files.push((
        target.clone(),
        selection
          .text(name)
          .map_err(|_| Error::Invalid("Broken theme.".into()))?,
      ));
      Ok(target)
    };
    plan.dark = choose(&selection.dark)?;
    plan.light = if selection.light == selection.dark {
      plan.dark.clone()
    } else {
      choose(&selection.light)?
    };
    Ok(plan)
  }
}

fn fresh() -> Result<ItemId, Error> {
  ItemId::random().map_err(|_| Error::Invalid("Mako could not make an ID for this import.".into()))
}

#[cfg(test)]
mod tests {
  use mako_config::{File, History, Host, Layout, Units};
  use mako_model::{Bytes, KnownAgent, Region};
  use mako_stand_in::leaks;

  use super::*;

  fn empty() -> Export {
    Export::new(&Settings::default(), &ShownSetup::default(), 1).unwrap()
  }

  fn host(name: &str, source: SourceType) -> Host {
    Host::new(name, "box.lan", source).unwrap()
  }

  fn plan(settings: &Settings, export: &Export) -> Plan {
    Plan::new(settings, &ShownSetup::default(), 0, &[], export).unwrap()
  }

  mod plan {
    use super::*;

    mod new {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_counts_an_approval_once_and_only_if_no_host_keeps_it() {
        let known = KnownAgent {
          certificate: Bytes::random().unwrap(),
          id: "deadbeef".parse().unwrap(),
          key: Bytes::random().unwrap(),
        };
        let make = |name| host(name, SourceType::Agent).with_approval(Some(known.clone()));
        let one = Settings::default().with_host(make("a")).unwrap();
        let two = one.clone().with_host(make("b")).unwrap();
        assert_eq!(plan(&two, &empty()).approvals.len(), 1);
        let keeps = Export::new(&one, &ShownSetup::default(), 1).unwrap();
        assert!(plan(&two, &keeps).approvals.is_empty());
        for unsaved in [false, true] {
          let mut state = HostState::new(one.hosts()[0].clone(), None, vec![]);
          state.apply(&mako_sources::Event::Approval(mako_sources::Approval::Approved(
            known.id,
          )));
          state.lose_approval(known.id, unsaved);
          let result = Plan::new(&one, &ShownSetup::default(), 0, &[state], &empty()).unwrap();
          assert_eq!(
            result.approvals.first().map(|note| note.why),
            unsaved.then_some(LeftReason::NotSaved)
          );
        }
      }

      #[test]
      fn it_keeps_a_place_only_with_the_same_kind_region_and_header() {
        let setup = leaks::setup().shown();
        let settings = Settings::default();
        let mut file = Export::new(&settings, &setup, 1).unwrap();
        file.destinations[0].name.make_ascii_uppercase();
        for rule in &mut file.rules {
          rule.destinations[0].make_ascii_uppercase();
        }
        file.destinations[1].service = Service::PagerDuty {
          region: Region::Eu,
        };
        file.destinations[2].service = Service::Discord;
        file.destinations[3].service = Service::Webhook {
          header: None,
        };
        let result = Plan::new(&settings, &setup, 2000, &[], &file).unwrap();
        assert_eq!(result.alerts, 2000);
        assert_eq!(result.changed.len(), 3);
        assert_eq!(result.places[0].id(), setup.destinations[0].id());
        assert_eq!(result.waiting.destinations.len(), 3);
        assert_eq!(result.destinations.go.len(), 3);
        assert!(
          result
            .watch
            .iter()
            .zip(&setup.rules)
            .all(|(new, old)| new.id() != old.id())
        );
        let bytes = serde_json::to_vec(&result).unwrap();
        assert!(leaks::find(&bytes).is_empty());
        assert_eq!(serde_json::from_slice::<Plan>(&bytes).unwrap(), result);
      }

      #[test]
      fn it_keeps_the_same_waits_through_two_imports_and_exports_them_again() {
        let setup = leaks::setup().shown();
        let from = Settings::default().with_host(host("box", SourceType::TrueNas)).unwrap();
        let file = Export::new(&from, &setup, 1).unwrap();
        let start = Settings::default();
        let first = plan(&start, &file);
        let after = first.settings(&start).unwrap();
        let shown = ShownSetup {
          rules: first.watch.clone(),
          ..ShownSetup::default()
        };
        let second = Plan::new(&after, &shown, 0, &[], &file).unwrap();
        assert_eq!(second.waiting, first.waiting);
        assert!(second.hosts.come.is_empty() && second.hosts.go.is_empty());
        assert_eq!(Export::new(&after, &shown, 1).unwrap(), file);
        let same = Plan::new(&from, &setup, 0, &[], &file).unwrap();
        assert_eq!(same.hosts.stay, ["box"]);
        assert!(same.hosts.go.is_empty() && same.hosts.come.is_empty());
      }

      #[test]
      fn it_replaces_a_host_at_another_address_or_source_and_keeps_the_rest_in_file_order() {
        let old = host("box", SourceType::TrueNas)
          .with_key_name(Some("old".into()))
          .with_key_owner(Some("user".into()));
        let local = host("desk", SourceType::Local).with_interface(Some("eth1".into()));
        let before = Settings::default()
          .with_host(old.clone())
          .unwrap()
          .with_host(local.clone())
          .unwrap();
        let mut file = Export::new(&before, &ShownSetup::default(), 1).unwrap();
        file.hosts.reverse();
        file.hosts[0].name = "laptop".into();
        file.hosts[1].description = "new".into();
        let same = plan(&before, &file);
        let after = same.settings(&before).unwrap();
        assert_eq!(same.renamed, Some(("desk".into(), "laptop".into())));
        assert_eq!(after.hosts()[0].id(), local.id());
        assert_eq!(after.hosts()[0].interface(), local.interface());
        assert_eq!(after.hosts()[1].id(), old.id());
        assert_eq!(after.hosts()[1].key_owner(), old.key_owner());
        assert_eq!(after.hosts()[1].key_name(), old.key_name());
        assert_eq!(after.hosts()[1].description(), "new");
        for (address, source) in [("Box.lan", SourceType::TrueNas), ("box.lan", SourceType::Agent)] {
          file.hosts[1].address = Some(address.into());
          file.hosts[1].source = source;
          let result = plan(&before, &file);
          assert_eq!(result.hosts.go, ["box"]);
          assert_eq!(result.hosts.come, ["box"]);
          assert_eq!(result.keys[0].name, "old");
          assert!(result.lost().contains(&"TrueNAS keys"));
          assert_ne!(result.servers[1].id(), old.id());
        }
      }
    }

    mod settings {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_an_option_that_a_variable_sets_and_lists_it() {
        if std::env::var_os("MAKO_TEST_PLAN").is_none() {
          let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env("MAKO_TEST_PLAN", "1")
            .env("MAKO_HISTORY", "90d")
            .output()
            .unwrap();
          assert!(
            child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "{child:?}"
          );
          return;
        }
        let folder = tempfile::tempdir().unwrap();
        let before = mako_config::File::new(Some(folder.path().join("settings.toml")))
          .unwrap()
          .load()
          .unwrap();
        let saved = Export::new(&before, &ShownSetup::default(), 1).unwrap();
        assert_eq!(saved.options.history, Some(History::Quarter));
        let result = plan(&before, &empty());
        assert!(result.outside.contains(&"history".to_owned()));
        assert_eq!(result.settings(&before).unwrap().history(), History::Quarter);
        assert!(!result.shorter);
      }

      #[test]
      fn it_keeps_local_and_absent_options_and_warns_of_shorter_history() {
        let before = Settings::default()
          .with_docs(Some("local".into()))
          .with_units(Units::Decimal);
        let mut file = empty();
        file.options.units = None;
        file.options.history = Some(History::Week);
        let result = plan(&before, &file);
        assert!(result.shorter);
        let after = result.settings(&before).unwrap();
        assert_eq!(after.units(), Units::Decimal);
        assert_eq!(after.docs(), before.docs());
        assert_eq!(after.history(), History::Week);
      }

      #[test]
      fn it_keeps_the_rows_and_tabs_of_a_matching_host_alone() {
        let names = [["cpu", "gpu"].as_slice(), &["memory"]].map(|tabs| tabs.iter().map(ToString::to_string).collect());
        let layout = Layout::from_names(vec![names.to_vec()]);
        assert!(layout.is_some());
        let folder = tempfile::tempdir().unwrap();
        let settings = File::new(Some(folder.path().join("config.toml"))).unwrap();
        let box_host = host("box", SourceType::Ssh).with_layout(layout.clone());
        let before = Settings::default().with_host(box_host).unwrap();
        settings.save(&Settings::default(), &before).unwrap();
        let before = settings.load().unwrap();
        let export = Export::new(&before, &ShownSetup::default(), 1).unwrap();
        let mut older = export.clone();
        older.hosts[0].layout = None;
        older.hosts[0].sizes = None;
        for export in [&export, &older] {
          let after = plan(&before, export).settings(&before).unwrap();
          settings.save(&before, &after).unwrap();
          assert_eq!(settings.load().unwrap().hosts()[0].layout(), &layout);
        }
        older.hosts[0].address = Some("other.lan".into());
        let after = plan(&before, &older).settings(&before).unwrap();
        assert_eq!(after.hosts()[0].layout(), &None);
      }
    }
  }
}
