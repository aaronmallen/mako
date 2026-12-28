use std::{collections::HashSet, fmt, path::PathBuf, time::Duration};

use chrono::format::{Item, StrftimeItems};
use getset::{CopyGetters, Getters, WithSetters};
use mako_model::ApprovalId;
use serde::{Deserialize, Serialize};

use crate::{Error, Gem, Host, Layout, LeftApproval, SourceType, Temperature};

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(into = "String", try_from = "String")]
pub enum Clock {
  /// A format of the user's own, in the style of strftime.
  Custom(String),
  Twelve,
  #[default]
  TwentyFour,
}

impl fmt::Display for Clock {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str(match self {
      Self::Custom(format) => format,
      Self::Twelve => "12h",
      Self::TwentyFour => "24h",
    })
  }
}

impl From<Clock> for String {
  fn from(clock: Clock) -> Self {
    clock.to_string()
  }
}

impl TryFrom<String> for Clock {
  type Error = Error;

  fn try_from(format: String) -> Result<Self, Error> {
    match format.as_str() {
      "12h" => Ok(Self::Twelve),
      "24h" => Ok(Self::TwentyFour),
      custom if custom.contains('%') && StrftimeItems::new(custom).all(|item| item != Item::Error) => {
        Ok(Self::Custom(format))
      }
      _ => Err(Error::Invalid(format!(
        "{format} is not a clock. Use 12h, 24h, or a format such as %H:%M:%S."
      ))),
    }
  }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskScale {
  #[default]
  Auto,
  Fixed,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum GraphStyle {
  /// Hard pixel steps.
  #[serde(rename = "16-bit")]
  SixteenBit,
  #[default]
  #[serde(rename = "smooth")]
  Smooth,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum History {
  #[default]
  #[serde(rename = "30d")]
  Month,
  #[serde(rename = "90d")]
  Quarter,
  #[serde(rename = "7d")]
  Week,
}

impl History {
  pub const fn days(self) -> i64 {
    match self {
      Self::Month => 30,
      Self::Quarter => 90,
      Self::Week => 7,
    }
  }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallUpdates {
  #[default]
  Ask,
  OnQuit,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
  Dark,
  Light,
  #[default]
  System,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkScale {
  #[default]
  Auto,
  Fixed,
  /// One scale for both directions, which fits recent traffic.
  Shared,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkUnits {
  Bits,
  #[default]
  Bytes,
}

/// A part of the docs of a host.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DocsTab {
  Log,
  #[default]
  Notes,
  Software,
}

/// A panel of the host view.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Panel {
  Cpu,
  Gpu,
  Memory,
  Network,
  Storage,
  /// Apps on TrueNAS, and processes elsewhere.
  Tasks,
}

impl Panel {
  pub const ALL: [Self; 6] = [
    Self::Cpu,
    Self::Gpu,
    Self::Memory,
    Self::Storage,
    Self::Network,
    Self::Tasks,
  ];
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Redraw {
  #[serde(rename = "5s")]
  Five,
  #[default]
  #[serde(rename = "1s")]
  One,
  #[serde(rename = "10s")]
  Ten,
  #[serde(rename = "2s")]
  Two,
}

impl Redraw {
  pub const ALL: [Self; 4] = [Self::One, Self::Two, Self::Five, Self::Ten];

  pub const fn interval(self) -> Duration {
    Duration::from_secs(match self {
      Self::Five => 5,
      Self::One => 1,
      Self::Ten => 10,
      Self::Two => 2,
    })
  }
}

#[derive(Clone, CopyGetters, Debug, Deserialize, Getters, PartialEq, Serialize, WithSetters)]
#[getset(set_with = "pub")]
#[serde(default)]
pub struct Settings {
  #[getset(get_copy = "pub")]
  background_update: bool,
  #[getset(get_copy = "pub")]
  check_for_updates: bool,
  #[getset(get = "pub")]
  clock: Clock,
  #[getset(get_copy = "pub")]
  disk_scale: DiskScale,
  /// The folder with the docs of the hosts, if the user picked one.
  #[getset(get = "pub")]
  docs: Option<PathBuf>,
  #[getset(get_copy = "pub")]
  graph_style: GraphStyle,
  #[getset(get_copy = "pub")]
  history: History,
  #[getset(skip)]
  pub(crate) hosts: Vec<Host>,
  #[getset(get_copy = "pub")]
  install_updates: InstallUpdates,
  /// The approvals that Mako left on agents it does not watch any more.
  #[getset(skip)]
  #[serde(deserialize_with = "crate::left_approval::lenient_list")]
  left_approvals: Vec<LeftApproval>,
  #[getset(get_copy = "pub")]
  log_level: log::LevelFilter,
  #[getset(get_copy = "pub")]
  mode: Mode,
  /// The top of a fixed network graph, in megabits a second.
  #[getset(get_copy = "pub")]
  network_maximum: u32,
  #[getset(get_copy = "pub")]
  network_scale: NetworkScale,
  #[getset(get_copy = "pub")]
  network_units: NetworkUnits,
  #[getset(get = "pub")]
  overview: Layout,
  /// The order of the panels in a host view. Panels it leaves out come last.
  #[getset(get = "pub")]
  panel_order: Vec<Panel>,
  #[getset(get_copy = "pub")]
  redraw: Redraw,
  #[getset(get_copy = "pub")]
  temperature: Temperature,
  #[getset(get_copy = "pub")]
  units: Units,
  #[getset(get_copy = "pub")]
  vim_keys: bool,
}

impl Settings {
  /// Puts panels in the order the user chose.
  pub fn arranged(&self, panels: &[Panel]) -> Vec<Panel> {
    let rest = Panel::ALL.iter().filter(|panel| !self.panel_order.contains(panel));
    let order = self.panel_order.iter().chain(rest);
    order.filter(|panel| panels.contains(panel)).copied().collect()
  }

  /// The first color no host has, or the first of all when every color is taken.
  pub fn free_color(&self) -> Gem {
    Gem::ALL
      .into_iter()
      .find(|color| self.hosts.iter().all(|host| host.color != Some(*color)))
      .unwrap_or_default()
  }

  pub fn hosts(&self) -> &[Host] {
    &self.hosts
  }

  pub fn left_approvals(&self) -> &[LeftApproval] {
    &self.left_approvals
  }

  pub fn validate(&self) -> Result<(), Error> {
    let mut names = HashSet::new();
    for host in &self.hosts {
      host.validate()?;
      if !names.insert(host.name()) {
        return Err(Error::Invalid(format!(
          "There is already a host named {}.",
          host.name()
        )));
      }
    }
    if self
      .hosts
      .iter()
      .filter(|host| host.source() == SourceType::Local)
      .count()
      > 1
    {
      return Err(Error::Invalid("This machine is already in the list.".into()));
    }
    Ok(())
  }

  /// The host that sends the alerts, if the user chose one. A choice that somebody damaged by hand counts as none.
  pub fn watcher(&self) -> Option<&Host> {
    let mut marked = self.hosts.iter().filter(|host| host.watcher);
    let watcher = marked.next().filter(|host| host.source() == SourceType::Agent);
    watcher.filter(|_| marked.next().is_none())
  }

  /// Puts another host in the place of the one with this name. What the new one leaves out stays as it was, but another
  /// source has another key and is no watcher.
  pub fn with_changed_host(mut self, name: &str, host: Host) -> Result<Self, Error> {
    let old = self
      .hosts
      .iter_mut()
      .find(|old| old.name() == name)
      .ok_or_else(|| Error::Invalid(format!("There is no host named {name}.")))?;
    let color = host.color.or(old.color);
    let (cpu_name, interface, panels) = (old.cpu_name.take(), old.interface.take(), old.panels.take());
    let (docs_tab, shows_docs) = (old.docs_tab, old.shows_docs);
    let id = old.id();
    let (key_name, key_owner) = if old.source() == host.source() {
      (old.key_name.take(), old.key_owner.take())
    } else {
      (None, None)
    };
    let approval = old.approval().cloned().filter(|_| host.source() == SourceType::Agent);
    let watcher = old.watcher && host.source() == SourceType::Agent;
    let watched = std::mem::take(&mut old.watched);
    *old = host;
    old.key_name = old.key_name.take().or(key_name);
    old.key_owner = old.key_owner.take().or(key_owner);
    old.color = color;
    old.cpu_name = old.cpu_name.take().or(cpu_name);
    old.interface = old.interface.take().or(interface);
    old.panels = old.panels.take().or(panels);
    old.docs_tab = old.docs_tab.or(docs_tab);
    old.id = Some(id);
    old.shows_docs |= shows_docs;
    old.approval = old.approval.take().or(approval);
    old.watched = watched;
    old.watcher = watcher;
    self.validate()?;
    Ok(self)
  }

  /// Changes the host with this name, if there is one.
  pub fn with_changed_host_by(mut self, name: &str, change: impl FnOnce(Host) -> Host) -> Self {
    if let Some(host) = self.hosts.iter_mut().find(|host| host.name() == name) {
      *host = change(host.clone());
    }
    self
  }

  /// Gives a color to each host that has none, by its place in the list.
  pub fn with_colors(mut self) -> Self {
    for (host, color) in self.hosts.iter_mut().zip(Gem::ALL.into_iter().cycle()) {
      host.color.get_or_insert(color);
    }
    self
  }

  pub fn with_host(mut self, mut host: Host) -> Result<Self, Error> {
    host.color = host.color.or(Some(self.free_color()));
    host.watched.clear();
    host.watcher = false;
    self.hosts.push(host);
    self.validate()?;
    Ok(self)
  }

  /// Remembers an approval that stays on its agent. One with the same address and ID takes the place of the first.
  pub fn with_left_approval(self, approval: LeftApproval) -> Self {
    let mut settings = self.without_left_approval(&approval.address, approval.id);
    settings.left_approvals.push(approval);
    settings
  }

  /// Moves a host up or down the list, and leaves the list alone at its ends.
  pub fn with_moved_host(mut self, name: &str, by: isize) -> Self {
    if let Some(at) = self.hosts.iter().position(|host| host.name() == name)
      && let Some(to) = at.checked_add_signed(by).filter(|to| *to < self.hosts.len())
    {
      self.hosts.swap(at, to);
    }
    self
  }

  /// Makes the host with this name the watcher in place of any other, or chooses none.
  pub fn with_watcher(mut self, name: Option<&str>) -> Result<Self, Error> {
    if let Some(name) = name
      && !(self.hosts.iter()).any(|host| host.name() == name && host.source() == SourceType::Agent)
    {
      return Err(Error::Invalid(format!("There is no host named {name} with an agent.")));
    }
    for host in &mut self.hosts {
      host.watcher = Some(host.name().as_str()) == name;
    }
    Ok(self)
  }

  /// Forgets the approval of a host, and leaves the host.
  pub fn without_approval(self, name: &str) -> Self {
    self.with_changed_host_by(name, |host| host.with_approval(None))
  }

  pub fn without_host(mut self, name: &str) -> Self {
    self.hosts.retain(|host| host.name() != name);
    self
  }

  pub fn without_left_approval(mut self, address: &str, id: ApprovalId) -> Self {
    self
      .left_approvals
      .retain(|left| left.address != address || left.id != id);
    self
  }

  /// Forgets whose key a host has, for one that gets another key.
  pub fn without_key_owner(mut self, name: &str) -> Self {
    for host in self.hosts.iter_mut().filter(|host| host.name() == name) {
      host.key_name = None;
      host.key_owner = None;
    }
    self
  }
}

impl Default for Settings {
  fn default() -> Self {
    Self {
      background_update: true,
      check_for_updates: true,
      clock: Clock::default(),
      disk_scale: DiskScale::default(),
      docs: None,
      graph_style: GraphStyle::default(),
      history: History::default(),
      hosts: Vec::new(),
      install_updates: InstallUpdates::default(),
      left_approvals: Vec::new(),
      log_level: log::LevelFilter::Warn,
      mode: Mode::default(),
      network_maximum: 1000,
      network_scale: NetworkScale::default(),
      network_units: NetworkUnits::default(),
      overview: Layout::default(),
      panel_order: Panel::ALL.to_vec(),
      redraw: Redraw::default(),
      temperature: Temperature::default(),
      units: Units::default(),
      vim_keys: false,
    }
  }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Units {
  #[default]
  Binary,
  Decimal,
}

#[cfg(test)]
mod tests {
  use super::*;

  mod clock {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_takes_a_format_that_works_and_refuses_others() {
      for name in ["12h", "24h", "%H.%M"] {
        assert_eq!(Clock::try_from(name.to_owned()).unwrap().to_string(), name);
      }
      for wrong in ["", "noon", "%Q"] {
        assert!(Clock::try_from(wrong.to_owned()).is_err(), "{wrong}");
      }
    }
  }

  mod settings {
    use super::*;

    fn settings(names: &[&str]) -> Settings {
      names.iter().fold(Settings::default(), |settings, name| {
        settings
          .with_host(Host::new(name, "box.lan", SourceType::Ssh).unwrap())
          .unwrap()
      })
    }

    mod arranged {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_puts_panels_the_order_leaves_out_last() {
        let settings = Settings::default().with_panel_order(vec![Panel::Memory, Panel::Tasks]);
        let panels = settings.arranged(&[Panel::Cpu, Panel::Network, Panel::Tasks]);
        assert_eq!(panels, [Panel::Tasks, Panel::Cpu, Panel::Network]);
      }
    }

    mod with_changed_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_id() {
        let before = settings(&["a", "b"]);
        let renamed = Host::new("c", "c.lan", SourceType::Agent).unwrap();
        let after = before.clone().with_changed_host("b", renamed).unwrap();
        assert_eq!(after.hosts()[1].id(), before.hosts()[1].id());
        let mut unmarked = before;
        unmarked.hosts[1].id = None;
        let renamed = Host::new("c", "c.lan", SourceType::Agent).unwrap();
        let after = unmarked.clone().with_changed_host("b", renamed).unwrap();
        assert_eq!(after.hosts()[1].id(), unmarked.hosts()[1].id());
      }

      #[test]
      fn it_keeps_the_place_and_color_and_refuses_a_taken_name() {
        let before = settings(&["a", "b"]);
        let renamed = Host::new("c", "c.lan", SourceType::Agent).unwrap();
        let after = before.clone().with_changed_host("b", renamed).unwrap();
        assert_eq!(
          (after.hosts()[1].name().as_str(), after.hosts()[1].color()),
          ("c", Gem::Gold)
        );
        let taken = Host::new("a", "c.lan", SourceType::Agent).unwrap();
        assert!(before.with_changed_host("b", taken).is_err());
      }
    }

    mod with_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_allows_this_machine_once() {
        let local = |name| Host::new(name, "", SourceType::Local).unwrap();
        let settings = settings(&["a"]).with_host(local("desk")).unwrap();
        assert!(settings.with_host(local("again")).is_err());
      }

      #[test]
      fn it_gives_a_new_host_the_first_free_color() {
        let settings = settings(&["a", "b", "c"]).without_host("b");
        assert_eq!(settings.free_color(), Gem::Gold);
      }
    }

    mod with_moved_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_stops_at_both_ends() {
        let names = |settings: Settings| {
          settings
            .hosts()
            .iter()
            .map(|host| host.name().clone())
            .collect::<String>()
        };
        let list = settings(&["a", "b", "c"]);
        assert_eq!(names(list.clone().with_moved_host("a", 1)), "bac");
        assert_eq!(names(list.clone().with_moved_host("a", -1)), "abc");
        assert_eq!(names(list.with_moved_host("c", 1)), "abc");
      }
    }

    mod with_watcher {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_takes_one_host_and_only_with_an_agent() {
        let agent = |name| Host::new(name, "box.lan", SourceType::Agent).unwrap();
        let settings = settings(&["ssh"]).with_host(agent("a")).unwrap();
        let settings = settings.with_host(agent("b")).unwrap().with_watcher(Some("a")).unwrap();
        assert!(settings.clone().with_watcher(Some("ssh")).is_err());
        assert!(settings.clone().with_watcher(Some("gone")).is_err());
        let settings = settings.with_watcher(Some("b")).unwrap();
        assert_eq!(settings.watcher().unwrap().name(), "b");
        assert_eq!(settings.with_watcher(None).unwrap().watcher(), None);
      }
    }
  }
}
