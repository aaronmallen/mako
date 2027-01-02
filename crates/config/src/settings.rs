use std::{
  collections::{HashMap, HashSet},
  fmt,
  path::PathBuf,
  time::Duration,
};

use getset::{CopyGetters, Getters, WithSetters};
use jiff::{ZonedDateTime, fmt::strtime};
use mako_model::{ApprovalId, Item, ItemId, KnownAgent, Metric};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
  Error, Gem, Host, Layout, LeftApproval, OwnTheme, SourceType, Temperature,
  layout::{SavedSize, read_sizes},
  left_approval::Lenient,
  setup::{Destination, Waiting},
};

/// The font that Mako drew in up to 26.12. A file that names it means Mako's own font.
pub const OLD_FONT: &str = "VT323";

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
      // A format that works for one time works for all.
      custom if custom.contains('%') && strtime::format(with_new_codes(custom), &ZonedDateTime::default()).is_ok() => {
        Ok(Self::Custom(with_new_codes(custom)))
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

/// A part of the docs of a host.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DocsTab {
  Log,
  #[default]
  Notes,
  Software,
}

/// How much the lines of the graphs even out small jumps. The readings stay as they are.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphSmoothing {
  High,
  Low,
  #[default]
  Medium,
  Off,
}

impl GraphSmoothing {
  /// How many times each reading becomes the mean of itself and its neighbors.
  pub const fn passes(self) -> usize {
    match self {
      Self::High => 12,
      Self::Low => 1,
      Self::Medium => 4,
      Self::Off => 0,
    }
  }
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

/// A panel of the host view.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Panel {
  Cpu,
  Gpu,
  Latency,
  Load,
  Memory,
  Network,
  Storage,
  /// Apps on TrueNAS, and processes elsewhere.
  Tasks,
}

impl Panel {
  /// In the order of their numbers on the page of a host.
  pub const ALL: [Self; 8] = [
    Self::Cpu,
    Self::Gpu,
    Self::Memory,
    Self::Storage,
    Self::Network,
    Self::Tasks,
    Self::Latency,
    Self::Load,
  ];
  /// In the order of a page that nobody arranged.
  pub const FIRST: [Self; 8] = [
    Self::Cpu,
    Self::Gpu,
    Self::Memory,
    Self::Storage,
    Self::Network,
    Self::Latency,
    Self::Load,
    Self::Tasks,
  ];
  /// What 26.12.4 does not know. It refuses a whole settings file that names one in `panels` or `panel_order`, so Mako
  /// writes them in neither.
  pub(crate) const LATER: [Self; 2] = [Self::Latency, Self::Load];
}

/// Tenths of a second, from one through a hundred.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(into = "String", try_from = "String")]
pub struct Redraw(u8);

impl Redraw {
  pub const FIVE: Self = Self(50);
  pub const HALF: Self = Self(5);
  pub const LEAST: Self = Self(1);
  pub const ONE: Self = Self(10);
  pub const TEN: Self = Self(100);
  pub const TWO: Self = Self(20);

  pub const fn interval(self) -> Duration {
    Duration::from_millis(self.0 as u64 * 100)
  }

  pub fn shifted(self, steps: i8) -> Self {
    Self(self.0.saturating_add_signed(steps).clamp(1, 100))
  }

  pub fn spoken(self) -> String {
    match self.0 {
      1..=9 => format!("{} milliseconds", self.interval().as_millis()),
      10 => "1 second".into(),
      _ => format!("{} seconds", f32::from(self.0) / 10.0),
    }
  }
}

impl Default for Redraw {
  fn default() -> Self {
    Self::ONE
  }
}

impl fmt::Display for Redraw {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    let steps = self.0;
    match (steps / 10, steps % 10) {
      (0, _) => write!(formatter, "{steps}00ms"),
      (seconds, 0) => write!(formatter, "{seconds}s"),
      (seconds, tenth) => write!(formatter, "{seconds}.{tenth}s"),
    }
  }
}

impl From<Redraw> for String {
  fn from(redraw: Redraw) -> Self {
    redraw.to_string()
  }
}

impl TryFrom<String> for Redraw {
  type Error = Error;

  fn try_from(text: String) -> Result<Self, Error> {
    let steps = if let Some(number) = text.strip_suffix("00ms") {
      number.parse::<u8>().ok()
    } else {
      text.strip_suffix('s').and_then(|number| {
        let (whole, part) = number.split_once('.').unwrap_or((number, "0"));
        if part.len() != 1 {
          return None;
        }
        whole
          .parse::<u8>()
          .ok()?
          .checked_mul(10)?
          .checked_add(part.parse().ok()?)
      })
    };
    match steps {
      Some(steps @ 1..=100) if !text.starts_with('+') => Ok(Self(steps)),
      _ => Err(Error::Invalid(format!(
        "{text} is not a redraw time. Use 100ms to 10s in steps of 100ms, such as 300ms or 1.5s."
      ))),
    }
  }
}

#[derive(Clone, CopyGetters, Debug, Deserialize, Getters, PartialEq, Serialize, WithSetters)]
#[getset(set_with = "pub")]
#[serde(default)]
pub struct Settings {
  /// Whether graphs shade the area under their lines.
  #[getset(get_copy = "pub")]
  #[serde(deserialize_with = "area_overlay")]
  area_overlay: bool,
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
  /// The files and folders outside the docs folder that a link in it may lead to when Mako writes.
  #[getset(get = "pub")]
  #[serde(skip_serializing_if = "Vec::is_empty")]
  docs_links: Vec<PathBuf>,
  #[getset(get = "pub")]
  #[serde(deserialize_with = "font")]
  font: Option<String>,
  /// The sizes of the rows of Overview, as the file holds them. `overview` gives a layout that has them.
  ///
  /// A file without it holds none, also when it says where the graphs are, and not the sizes of the first layout.
  #[getset(skip)]
  #[serde(default, deserialize_with = "read_sizes", skip_serializing_if = "Vec::is_empty")]
  graph_sizes: Vec<SavedSize<Metric>>,
  #[getset(get_copy = "pub")]
  graph_smoothing: GraphSmoothing,
  #[getset(get_copy = "pub")]
  #[serde(deserialize_with = "graph_titles")]
  graph_titles: bool,
  #[getset(skip)]
  #[serde(skip_serializing_if = "Option::is_none")]
  graphs: Option<Layout>,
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
  #[getset(get_copy = "pub")]
  #[serde(deserialize_with = "orb")]
  orb: Option<Gem>,
  /// Kept as it was for versions that know only the original metrics.
  #[getset(skip)]
  overview: Layout,
  /// The order of the panels in a host view. Panels it leaves out come last, but for `Panel::LATER`, which follow
  /// Network.
  // shortcut: a place that somebody gave Latency or Load here by hand gets lost when an import writes the order, until
  // no Mako in use is as old as 26.12.4.
  #[getset(get = "pub")]
  #[serde(serialize_with = "write_order")]
  panel_order: Vec<Panel>,
  #[getset(get_copy = "pub")]
  redraw: Redraw,
  #[getset(get_copy = "pub")]
  temperature: Temperature,
  #[getset(get_copy = "pub")]
  #[serde(deserialize_with = "text_size")]
  text_size: TextSize,
  /// The name of the theme for the dark mode, if the user picked one. `theme` gives the one that counts.
  #[serde(deserialize_with = "theme")]
  theme_dark: Option<String>,
  #[serde(deserialize_with = "theme")]
  theme_light: Option<String>,
  #[getset(get_copy = "pub")]
  units: Units,
  #[getset(get_copy = "pub")]
  vim_keys: bool,
  #[getset(get = "pub")]
  #[serde(deserialize_with = "waiting")]
  waiting: Waiting,
}

impl Settings {
  /// Puts panels in the order the user chose, each once.
  pub fn arranged(&self, panels: &[Panel]) -> Vec<Panel> {
    let mut arranged = Vec::new();
    let rest = Panel::ALL.iter().filter(|panel| !Panel::LATER.contains(panel));
    for panel in self.panel_order.iter().chain(rest) {
      if !arranged.contains(panel) {
        arranged.push(*panel);
      }
    }
    for (panel, before) in Panel::LATER.into_iter().zip([Panel::Network, Panel::Latency]) {
      if !arranged.contains(&panel)
        && let Some(at) = arranged.iter().position(|other| *other == before)
      {
        arranged.insert(at + 1, panel);
      }
    }
    arranged.retain(|panel| panels.contains(panel));
    arranged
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

  pub fn overview(&self) -> &Layout {
    self.graphs.as_ref().unwrap_or(&self.overview)
  }

  /// The name of the theme for the dark or the light mode.
  pub fn theme(&self, is_dark: bool) -> &str {
    let (picked, own) = if is_dark {
      (&self.theme_dark, OwnTheme::Dark)
    } else {
      (&self.theme_light, OwnTheme::Light)
    };
    picked.as_deref().unwrap_or(own.name())
  }

  pub fn validate(&self) -> Result<(), Error> {
    let mut ids: HashMap<ItemId, &Host> = HashMap::new();
    let mut names = HashSet::new();
    for host in &self.hosts {
      host.validate()?;
      if !names.insert(host.name()) {
        return Err(Error::Invalid(format!(
          "There is already a host named {}.",
          host.name()
        )));
      }
      if let Some(first) = ids.insert(host.id(), host) {
        // One with no ID in the file has one made from its name, and the other may have had that name before.
        let (wrong, other) = if first.id.is_none() {
          (first, host)
        } else {
          (host, first)
        };
        return Err(Error::Invalid(format!(
          "{} has the same ID as {}. Give {} an id of its own in the settings file: 16 digits, each 0 to 9 or a to f.",
          wrong.name(),
          other.name(),
          wrong.name()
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

  /// Puts another host in the place of the one with this name. What the new one leaves out stays as it was, but another
  /// source has another key. The ID stays.
  pub fn with_changed_host(mut self, name: &str, host: Host) -> Result<Self, Error> {
    let old = self
      .hosts
      .iter_mut()
      .find(|old| old.name() == name)
      .ok_or_else(|| Error::Invalid(format!("There is no host named {name}.")))?;
    let color = host.color.or(old.color);
    let (cpu_name, interface) = (old.cpu_name.take(), old.interface.take());
    let (hidden_panels, panels) = (std::mem::take(&mut old.hidden_panels), old.panels.take());
    let (layout, sizes) = (old.layout.take(), std::mem::take(&mut old.sizes));
    let (docs_tab, shows_docs) = (old.docs_tab, old.shows_docs);
    let id = old.id();
    let (key_name, key_owner) = if old.source() == host.source() {
      (old.key_name.take(), old.key_owner.take())
    } else {
      (None, None)
    };
    let approval = old.approval().cloned().filter(|_| host.source() == SourceType::Agent);
    *old = host;
    old.key_name = old.key_name.take().or(key_name);
    old.key_owner = old.key_owner.take().or(key_owner);
    old.color = color;
    old.cpu_name = old.cpu_name.take().or(cpu_name);
    old.interface = old.interface.take().or(interface);
    old.layout = layout;
    old.sizes = sizes;
    if old.panels.is_none() {
      old.hidden_panels = hidden_panels;
      old.panels = panels;
    }
    old.docs_tab = old.docs_tab.or(docs_tab);
    old.id = Some(id);
    old.shows_docs |= shows_docs;
    old.approval = old.approval.take().or(approval);
    if old.approval.is_some() {
      self.waiting.approvals.retain(|item| *item != id);
    }
    self.validate()?;
    Ok(self)
  }

  /// Changes the host with this name, if there is one.
  pub fn with_changed_host_by(mut self, name: &str, change: impl FnOnce(Host) -> Host) -> Self {
    if let Some(host) = self.hosts.iter_mut().find(|host| host.name() == name) {
      *host = change(host.clone());
      if host.approval().is_some() {
        self.waiting.approvals.retain(|id| *id != host.id());
      }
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

  /// Marks every host when the marks in the file are damaged, so that Mako reads no key that an import left behind.
  pub fn with_marks(mut self) -> Self {
    if std::mem::take(&mut self.waiting.lost_keys) {
      self.waiting.keys = self.hosts.iter().map(Host::id).collect();
    }
    self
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

  pub fn with_overview(mut self, layout: Layout) -> Self {
    if *self.overview() == layout {
      return self;
    }
    let sizes = layout.sizes();
    // New sizes alone leave the rows where the file has them. It may have none, which stands for the first layout, or for
    // one box when there are sizes of that. So the rows go into the file with any other sizes.
    let is_first = self.overview.rows() == Layout::default().rows();
    if self.graphs.is_none() && self.overview.rows() == layout.rows() && !is_first && !sizes.is_empty() {
      self.overview = layout;
    } else {
      self.overview = self.overview.with_sizes(&[]);
      self.graphs = Some(layout);
    }
    self.graph_sizes = sizes;
    self
  }

  /// Gives the layouts from a file the sizes beside them, as far as they still fit.
  pub(crate) fn with_sizes(mut self) -> Self {
    if self.graphs.is_some() {
      self.overview = self.overview.with_sizes(&[]);
    }
    let layout = self.graphs.as_mut().unwrap_or(&mut self.overview);
    if *layout == Layout::default() {
      // Rows from a file have no sizes yet, so these are not from there. Sizes with no rows are those of the one box that
      // Mako started with before, or come from a variable.
      let sized = [Layout::in_one_box(), Layout::default()].map(|layout| layout.with_sizes(&self.graph_sizes));
      if let Some(sized) = sized.into_iter().find(|layout| !layout.sizes().is_empty()) {
        *layout = sized;
      }
    } else {
      *layout = std::mem::take(layout).with_sizes(&self.graph_sizes);
    }
    self.graph_sizes = layout.sizes();
    for host in &mut self.hosts {
      let layout = host.layout.take().map(|layout| layout.with_sizes(&host.sizes));
      *host = host.clone().with_layout(layout);
    }
    self
  }

  /// Forgets the approval of a host, and leaves the host.
  pub fn without_approval(self, name: &str) -> Self {
    self.with_changed_host_by(name, |host| host.with_approval(None))
  }

  pub fn without_host(mut self, name: &str) -> Self {
    if let Some(host) = self.hosts.iter().find(|host| host.name() == name) {
      self.waiting.keys.retain(|id| *id != host.id());
      self.waiting.approvals.retain(|id| *id != host.id());
    }
    self.hosts.retain(|host| host.name() != name);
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

  pub fn without_left_approval(mut self, address: &str, id: ApprovalId) -> Self {
    self
      .left_approvals
      .retain(|left| left.address != address || left.id != id);
    self
  }

  /// Forgets the notices that are settled, now that the agent at this address says that it lists this approval.
  pub fn without_settled_approvals(mut self, address: &str, known: &KnownAgent) -> Self {
    self.left_approvals.retain(|left| !left.is_settled(address, known));
    self
  }
}

impl Default for Settings {
  fn default() -> Self {
    Self {
      area_overlay: true,
      background_update: true,
      check_for_updates: true,
      clock: Clock::default(),
      disk_scale: DiskScale::default(),
      docs: None,
      docs_links: Vec::new(),
      font: None,
      graph_sizes: Layout::default().sizes(),
      graph_smoothing: GraphSmoothing::default(),
      graph_titles: true,
      graphs: None,
      history: History::default(),
      hosts: Vec::new(),
      install_updates: InstallUpdates::default(),
      left_approvals: Vec::new(),
      log_level: log::LevelFilter::Warn,
      mode: Mode::default(),
      network_maximum: 1000,
      network_scale: NetworkScale::default(),
      network_units: NetworkUnits::default(),
      orb: None,
      overview: Layout::default(),
      panel_order: Panel::FIRST.to_vec(),
      redraw: Redraw::default(),
      temperature: Temperature::default(),
      text_size: TextSize::default(),
      theme_dark: None,
      theme_light: None,
      units: Units::default(),
      vim_keys: false,
      waiting: Waiting::default(),
    }
  }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum TextSize {
  #[serde(rename = "115%")]
  Large = 115,
  #[serde(rename = "150%")]
  Largest = 150,
  #[default]
  #[serde(rename = "100%")]
  Normal = 100,
  #[serde(rename = "85%")]
  Small = 85,
  #[serde(rename = "130%")]
  VeryLarge = 130,
}

impl TextSize {
  pub fn scale(self) -> f32 {
    f32::from(self as u8) / 100.0
  }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Units {
  #[default]
  Binary,
  Decimal,
}

fn area_overlay<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
  Ok(bool::deserialize(deserializer).unwrap_or_else(|_| {
    log::warn!("Invalid area_overlay. Mako shades the area under the lines of graphs.");
    true
  }))
}

fn font<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
  Ok(match Option::<Lenient<String>>::deserialize(deserializer)? {
    Some(Lenient::Known(name)) if name == OLD_FONT => None,
    Some(Lenient::Known(name)) if !name.trim().is_empty() && !name.contains(char::is_control) => Some(name),
    Some(_) => {
      log::warn!("Invalid font. Mako uses its own.");
      None
    }
    None => None,
  })
}

fn graph_titles<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
  Ok(bool::deserialize(deserializer).unwrap_or_else(|_| {
    log::warn!("Invalid graph_titles. Mako shows the titles of graphs.");
    true
  }))
}

fn orb<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Gem>, D::Error> {
  Ok(match Option::<Lenient<Gem>>::deserialize(deserializer)? {
    Some(Lenient::Known(color)) => Some(color),
    Some(_) => {
      log::warn!("Invalid orb color. Mako uses its own green.");
      None
    }
    None => None,
  })
}

fn text_size<'de, D: Deserializer<'de>>(deserializer: D) -> Result<TextSize, D::Error> {
  Ok(match Lenient::<TextSize>::deserialize(deserializer)? {
    Lenient::Known(value) => value,
    _ => {
      log::warn!("Invalid text_size. Mako uses 100%.");
      TextSize::default()
    }
  })
}

/// Reads the name of a theme. The watcher reads the settings too, so a value that is no name stops nothing.
fn theme<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
  Ok(match Option::<Lenient<String>>::deserialize(deserializer)? {
    Some(Lenient::Known(name)) if !name.is_empty() => Some(name),
    Some(_) => {
      log::warn!("the settings name a theme with a value that is no name, so Mako's own counts");
      None
    }
    None => None,
  })
}

/// Reads each part alone, so that damage to one loses no other.
fn waiting<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Waiting, D::Error> {
  fn part<T: Default>(value: Option<Lenient<T>>) -> (T, bool) {
    match value {
      Some(Lenient::Known(value)) => (value, false),
      Some(Lenient::Other(_)) => {
        log::warn!("the list of what waits after an import is damaged");
        (T::default(), true)
      }
      None => (T::default(), false),
    }
  }

  #[derive(Default, Deserialize)]
  #[serde(default)]
  struct Parts {
    approvals: Option<Lenient<Vec<ItemId>>>,
    destinations: Option<Lenient<Vec<Item<Destination>>>>,
    keys: Option<Lenient<Vec<ItemId>>>,
    outside: Option<Lenient<bool>>,
    /// Lets this read only a table. Without it, an empty list would count as sound.
    #[serde(flatten)]
    _rest: HashMap<String, serde::de::IgnoredAny>,
  }

  let (parts, is_damaged) = part(Some(Lenient::<Parts>::deserialize(deserializer)?));
  let (keys, lost_keys) = part(parts.keys);
  Ok(Waiting {
    approvals: part(parts.approvals).0,
    destinations: part(parts.destinations).0,
    keys,
    lost_keys: lost_keys || is_damaged,
    outside: part(parts.outside).0,
  })
}

/// Writes out the two codes that Mako took up to 26.12.3 and no longer knows. `%%` is no start of a code.
fn with_new_codes(format: &str) -> String {
  let parts = format
    .split("%%")
    .map(|part| part.replace("%v", "%e-%b-%Y").replace("%+", "%Y-%m-%dT%H:%M:%S%.f%:z"));
  parts.collect::<Vec<_>>().join("%%")
}

fn write_order<S: Serializer>(order: &[Panel], serializer: S) -> Result<S::Ok, S::Error> {
  serializer.collect_seq(order.iter().filter(|panel| !Panel::LATER.contains(panel)))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod clock {
    use super::*;

    mod try_from {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_takes_a_format_that_works_and_refuses_others() {
        for name in ["12h", "24h", "%H.%M"] {
          assert_eq!(Clock::try_from(name.to_owned()).unwrap().to_string(), name);
        }
        for wrong in ["", "noon", "%E", "%H:%"] {
          assert!(Clock::try_from(wrong.to_owned()).is_err(), "{wrong}");
        }
      }

      #[test]
      fn it_writes_out_the_codes_of_an_older_version() {
        for (old, new) in [
          ("%v", "%e-%b-%Y"),
          ("%+", "%Y-%m-%dT%H:%M:%S%.f%:z"),
          ("%H:%M %v %v", "%H:%M %e-%b-%Y %e-%b-%Y"),
          ("%%v %%%v %%+", "%%v %%%e-%b-%Y %%+"),
        ] {
          let clock = Clock::try_from(old.to_owned()).unwrap();
          assert_eq!(clock.to_string(), new);
          assert_eq!(Clock::try_from(clock.to_string()).unwrap(), clock);
        }
      }
    }
  }

  mod redraw {
    use super::*;

    mod try_from {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_writes_each_step_in_its_short_form() {
        for step in 1..=100 {
          let time = Redraw::try_from(format!("{step}00ms")).unwrap();
          assert_eq!(time.interval(), Duration::from_millis(step * 100));
          assert_eq!(Redraw::try_from(time.to_string()).unwrap(), time);
        }
        for (text, short) in [("0.5s", "500ms"), ("1000ms", "1s"), ("1500ms", "1.5s"), ("10s", "10s")] {
          assert_eq!(Redraw::try_from(text.to_owned()).unwrap().to_string(), short);
        }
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
      fn it_gives_a_panel_once_that_the_order_names_twice() {
        let order = [Panel::Memory, Panel::Cpu, Panel::Memory, Panel::Cpu];
        let settings = Settings::default().with_panel_order(order.into());
        let panels = settings.arranged(&[Panel::Cpu, Panel::Gpu, Panel::Memory]);
        assert_eq!(panels, [Panel::Memory, Panel::Cpu, Panel::Gpu]);
      }

      #[test]
      fn it_puts_latency_and_load_after_network_when_the_order_leaves_them_out() {
        use Panel::{Cpu, Gpu, Latency, Load, Memory, Network, Storage, Tasks};

        let arranged = |order: &[Panel]| {
          let settings = Settings::default().with_panel_order(order.into());
          settings.arranged(&Panel::ALL)
        };
        assert_eq!(Settings::default().arranged(&Panel::ALL), Panel::FIRST);
        // The order that an older Mako writes, and one that names only some.
        assert_eq!(arranged(&Panel::ALL[..6]), Panel::FIRST);
        assert_eq!(
          arranged(&[Network, Tasks, Cpu]),
          [Network, Latency, Load, Tasks, Cpu, Gpu, Memory, Storage]
        );
        assert_eq!(
          arranged(&[Latency, Tasks]),
          [Latency, Load, Tasks, Cpu, Gpu, Memory, Storage, Network]
        );
      }

      #[test]
      fn it_puts_panels_the_order_leaves_out_last() {
        let settings = Settings::default().with_panel_order(vec![Panel::Memory, Panel::Tasks]);
        let panels = settings.arranged(&[Panel::Cpu, Panel::Network, Panel::Tasks]);
        assert_eq!(panels, [Panel::Tasks, Panel::Cpu, Panel::Network]);
      }
    }

    mod validate {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_refuses_a_copied_host_that_kept_its_id() {
        let mut settings = settings(&["pi", "box", "nas"]);
        assert!(settings.validate().is_ok());
        settings.hosts[2].id = settings.hosts[0].id;
        assert_eq!(
          settings.validate().unwrap_err().to_string(),
          "nas has the same ID as pi. Give nas an id of its own in the settings file: 16 digits, each 0 to 9 or a to f."
        );
      }

      #[test]
      fn it_refuses_a_name_that_gives_the_id_of_another_host() {
        let mut settings = settings(&["pi", "berry"]);
        settings.hosts[0].id = None;
        // Mako gave it a new name after it was called pi.
        settings.hosts[1].id = Some(settings.hosts[0].id());
        for _ in 0..2 {
          let error = settings.validate().unwrap_err().to_string();
          assert!(error.starts_with("pi has the same ID as berry."), "{error}");
          settings.hosts.reverse();
        }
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
        let new = Host::new("d", "d.lan", SourceType::Ssh).unwrap();
        let settings = settings.with_host(new).unwrap();
        assert_eq!(settings.hosts()[2].color, Some(Gem::Gold));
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
  }
}
