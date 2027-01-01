//! The form of a rule.

use std::sync::Arc;

use gpui_kit::{
  AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
  ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
  base::A11yDisabledExt,
  component::input::{InputEvent, InputState},
  div,
  prelude::FluentBuilder,
  px,
};
use mako_config::Temperature;
use mako_model::{
  CheckError, Condition, Edit, Field, Item, ItemEdit, ItemId, Limits, ListKind, Named, Problem, Reported, Rule,
  RuleHosts, RuleMetric, Sensor, ShownDestination, ShownHost, ShownItem, ShownSource, Watching,
};
use mako_monitor::{NameProblem, check_names, propose_names};

use super::{
  form::{Back, Base, Fields, Form, Part, labelled, text_box},
  said,
  ticks::{Choice, Ticks},
  words,
};
use crate::{
  app::Mako,
  format,
  palette::Palette,
  widget::{button, heading, segment},
};

/// How long a value has to stay over its limit in a new rule, in minutes.
const MINUTES: &str = "5";
/// The limit in percent that a condition starts with.
const PERCENT: &str = "90";

/// A rule while somebody edits it.
struct Draft {
  /// A destination that was saved for this rule and is not in the list yet, with its name. It is chosen once it comes.
  awaited: Option<(ItemId, String)>,
  /// What came of the destination form that this rule waited for.
  back: Option<String>,
  destinations: Ticks,
  errors: Errors,
  /// The name that Mako filled in. The field follows the condition for as long as this stays there.
  filled: String,
  hosts: Ticks,
  id: Option<ItemId>,
  /// Whether the rule covers every host, whatever is ticked.
  is_every: bool,
  is_locked: bool,
  kind: Kind,
  limit: Entity<InputState>,
  /// What the text in the field of the limit counts.
  measure: Measure,
  metric: RuleMetric,
  minutes: Entity<InputState>,
  name: Entity<InputState>,
  sensor: Sensor,
  /// The exact limit in °C, and the whole number that shows for it. It holds for as long as that number stays there.
  typed: Option<(f64, String)>,
  unit: Temperature,
  /// The rule that the form started with.
  was: Rule,
  watching: Arc<Watching>,
}

impl Draft {
  fn new(
    item: Option<&Item<Rule>>,
    watching: Arc<Watching>,
    unit: Temperature,
    window: &mut Window,
    cx: &mut App,
  ) -> Self {
    let start = Rule::new(
      "",
      Condition::Metric {
        limit: 90.0,
        metric: RuleMetric::Cpu,
        minutes: 5,
      },
      RuleHosts::Every,
      Vec::new(),
      None,
    );
    let was = item.map_or(start, |item| item.value().clone());
    let destinations = &watching.setup.destinations;
    let chosen = match (item, destinations.as_slice()) {
      // With only one place to send to, that is where a new rule sends.
      (None, [only]) => vec![only.id()],
      _ => was.destinations().clone(),
    };
    let destinations = Ticks::new(chosen, destinations, window, cx);
    let hosts = match was.hosts() {
      RuleHosts::Every => Vec::new(),
      RuleHosts::Some(hosts) => hosts.clone(),
    };
    let hosts = Ticks::new(hosts, &watching.setup.hosts, window, cx);
    let mut field = |text: &str| cx.new(|cx| InputState::new(window, cx).default_value(text.to_owned()));
    let mut draft = Self {
      awaited: None,
      back: None,
      destinations,
      errors: Errors::default(),
      filled: String::new(),
      hosts,
      id: item.map(Item::id),
      is_every: *was.hosts() == RuleHosts::Every,
      is_locked: false,
      kind: Kind::Metric,
      limit: field(PERCENT),
      measure: Measure::Percent,
      metric: RuleMetric::Cpu,
      minutes: field(MINUTES),
      name: field(was.name()),
      sensor: Sensor::Cpu,
      typed: None,
      unit,
      was,
      watching,
    };
    draft.take(window, cx);
    if draft.id.is_none() {
      draft.fill_name(window, cx);
      draft.was = draft.rule(cx).unwrap_or(draft.was);
    }
    draft
  }

  /// Changes what the rule alerts on. The numbers stay where the new condition counts the same.
  fn choose(&mut self, (kind, metric, sensor): (Kind, RuleMetric, Sensor), window: &mut Window, cx: &mut App) {
    if self.is_locked {
      return;
    }
    (self.kind, self.metric, self.sensor) = (kind, metric, sensor);
    self.errors = Errors::default();
    if let Some(measure) = self.counts().filter(|measure| *measure != self.measure) {
      self.measure = measure;
      self.typed = None;
      let start = match measure {
        Measure::Latency | Measure::Load | Measure::Network => String::new(),
        Measure::Percent => PERCENT.to_owned(),
        Measure::Temperature => self.unit.starting_limit().to_string(),
      };
      self.limit.update(cx, |limit, cx| limit.set_value(start, window, cx));
    }
    self.fill_name(window, cx);
  }

  /// Chooses a destination that was saved for this rule, and gives the words for it.
  fn choose_saved(&mut self, id: ItemId, name: &str) -> String {
    if !self.destinations.chosen.contains(&id) {
      self.destinations.toggle(id);
    }
    format!("“{name}” was saved and is chosen for this rule.")
  }

  /// The condition, or what is wrong with its numbers.
  fn condition(&self, cx: &App) -> Result<Condition, Errors> {
    let limit = self.limit(cx);
    let minutes = Limits::MINUTES.parse(&self.minutes.read(cx).value());
    let errors = Errors {
      limit: (self.counts().is_some())
        .then(|| limit.as_ref().err().map(|problem| self.limit_problem(problem, cx)))
        .flatten(),
      minutes: self
        .kind
        .has_minutes()
        .then(|| {
          let text = self.minutes.read(cx).value();
          minutes.as_ref().err().map(|problem| minutes_problem(problem, &text))
        })
        .flatten(),
      name: None,
    };
    if errors != Errors::default() {
      return Err(errors);
    }
    // A number that the condition has no field for does not get into it.
    Ok(self.condition_with(limit.unwrap_or_default(), minutes.unwrap_or_default() as u32))
  }

  /// The condition that the user chose, with these numbers.
  const fn condition_with(&self, limit: f64, minutes: u32) -> Condition {
    match self.kind {
      Kind::AppTrouble => Condition::AppTrouble,
      Kind::Disk => Condition::Disk {
        limit,
      },
      Kind::HostDown => Condition::HostDown {
        minutes,
      },
      Kind::Metric => Condition::Metric {
        limit,
        metric: self.metric,
        minutes,
      },
      Kind::Temperature => Condition::Temperature {
        limit,
        minutes,
        sensor: self.sensor,
      },
      Kind::Update => Condition::Update,
    }
  }

  /// What the limit of the condition counts, if it has one.
  const fn counts(&self) -> Option<Measure> {
    match self.kind {
      Kind::AppTrouble | Kind::HostDown | Kind::Update => None,
      Kind::Disk => Some(Measure::Percent),
      Kind::Metric => Some(match self.metric {
        RuleMetric::Cpu | RuleMetric::Gpu | RuleMetric::Memory => Measure::Percent,
        RuleMetric::Download | RuleMetric::Upload => Measure::Network,
        RuleMetric::Latency => Measure::Latency,
        RuleMetric::Load => Measure::Load,
      }),
      Kind::Temperature => Some(Measure::Temperature),
    }
  }

  /// Which hosts the rule covers.
  fn covers(&self) -> RuleHosts {
    if self.is_every {
      RuleHosts::Every
    } else {
      RuleHosts::Some(self.hosts.chosen.clone())
    }
  }

  /// Whether a TrueNAS host says which app crashed, and not which one needs action.
  fn crashes_only(&self, id: ItemId) -> bool {
    let health = self.watching.hosts.iter().find(|health| health.host == id);
    self.kind == Kind::AppTrouble && health.is_some_and(|host| host.health.reports.needs_action == Reported::No)
  }

  /// The destinations to tick.
  fn destination_choices(&self) -> Vec<Choice> {
    let choice = |item: &Item<ShownDestination>| {
      let is_bad = self.watching.is_failing(item.id());
      let kind = words::service(item.value().service());
      Choice {
        id: item.id(),
        is_bad,
        name: item.value().name().clone(),
        note: if is_bad {
          format!("{kind}, fails now")
        } else {
          kind.to_owned()
        },
      }
    };
    self.watching.setup.destinations.iter().map(choice).collect()
  }

  /// What the user has to know about the ticked destinations.
  fn destination_note(&self) -> Option<(String, bool)> {
    if self.watching.setup.destinations.is_empty() {
      let note = "There is no destination yet, so this rule sends nothing until it gets one. It still saves.";
      return Some((note.into(), true));
    }
    if self.destinations.chosen.is_empty() {
      return Some((
        "No destination is chosen, so this rule sends nothing. It still saves.".into(),
        true,
      ));
    }
    let is_new = |id: &ItemId| !self.was.destinations().contains(id);
    let joins = self.id.is_some() && self.destinations.chosen.iter().any(is_new);
    let alerts = self
      .watching
      .alerts
      .iter()
      .filter(|alert| Some(alert.rule) == self.id)
      .count();
    let alerts = match alerts {
      0 => return None,
      1 => "its 1 open alert".to_owned(),
      count => format!("its {} open alerts", format::count(count)),
    };
    joins.then(|| {
      (
        format!("A destination that joins this rule hears about {alerts} at once."),
        false,
      )
    })
  }

  /// Says which open alerts a save ends.
  fn ends(&self, cx: &App) -> Option<String> {
    let rule = self.rule(cx).ok()?;
    let id = self.id?;
    let is_other = !rule.condition().is_same_trouble(self.was.condition());
    let covers = |host| match rule.hosts() {
      RuleHosts::Every => true,
      RuleHosts::Some(hosts) => hosts.contains(&host),
    };
    let ended = self.watching.alerts.iter().filter(|alert| alert.rule == id);
    let ended: Vec<_> = ended.filter(|alert| is_other || !covers(alert.host)).collect();
    let mut hosts: Vec<_> = ended.iter().map(|alert| alert.host_name.as_str()).collect();
    hosts.sort_unstable();
    hosts.dedup();
    let count = match ended.len() {
      0 => return None,
      1 => "1 open alert".to_owned(),
      count => format!("{} open alerts", format::count(count)),
    };
    let why = if is_other {
      "will alert on something else".to_owned()
    } else {
      format!("will no longer cover {}", words::listed(&hosts))
    };
    Some(format!(
      "Saving ends {count}, since the rule {why}. Each destination hears that."
    ))
  }

  /// Names the rule after its condition, until the user types a name.
  fn fill_name(&mut self, window: &mut Window, cx: &mut App) {
    let now = self.name.read(cx).value();
    if !now.trim().is_empty() && now.as_str() != self.filled {
      return;
    }
    let taken: Vec<_> = self.others().map(|rule| rule.name().as_str()).collect();
    let name = own_name(self.kind, self.metric, self.sensor).to_owned();
    self.filled = propose_names(&[name], &taken).remove(0);
    let filled = self.filled.clone();
    self.name.update(cx, |name, cx| name.set_value(filled, window, cx));
  }

  /// Takes in what the watcher has now. It gives the version of the rule if nobody changed it, but for what left it with
  /// an item that went.
  fn follow(&mut self, watching: &Arc<Watching>, cx: &App) -> Option<u64> {
    let old = std::mem::replace(&mut self.watching, watching.clone());
    let now = watching.setup.rules.iter().find(|rule| Some(rule.id()) == self.id);
    let kept = match now.map(|rule| rule.value().hosts()) {
      Some(RuleHosts::Some(ids)) => ids.as_slice(),
      _ => &[],
    };
    self.hosts.follow(&old.setup.hosts, &watching.setup.hosts, kept, cx);
    let destinations = now.map_or(&[][..], |rule| rule.value().destinations().as_slice());
    self
      .destinations
      .follow(&old.setup.destinations, &watching.setup.destinations, destinations, cx);
    if let Some((id, name)) = self.awaited.take_if(|(id, _)| watching.setup.version_of(*id).is_some()) {
      self.back = Some(self.choose_saved(id, &name));
    }
    let now = now?;
    let hosts = match self.was.hosts() {
      RuleHosts::Every => RuleHosts::Every,
      RuleHosts::Some(hosts) => RuleHosts::Some(still(hosts, &watching.setup.hosts, kept)),
    };
    let was = Rule::new(
      self.was.name(),
      self.was.condition(),
      hosts,
      still(self.was.destinations(), &watching.setup.destinations, destinations),
      self.was.starter(),
    );
    (*now.value() == was).then(|| {
      self.was = was;
      now.version()
    })
  }

  /// Shows the same temperature in another unit.
  fn follow_unit(&mut self, unit: Temperature, window: &mut Window, cx: &mut App) {
    if self.unit == unit {
      return;
    }
    let limit = self.limit(cx).ok().filter(|_| self.measure == Measure::Temperature);
    self.unit = unit;
    if let Some(limit) = limit {
      self.show_temperature(limit, window, cx);
    }
  }

  /// What the user has to know about the condition.
  fn hint(&self) -> String {
    match (self.kind, self.metric, self.sensor) {
      (Kind::AppTrouble, ..) => {
        "Each app counts by itself, when it crashed or needs action. “Needs action” exists from TrueNAS 27.".into()
      }
      (Kind::Disk, ..) => {
        "Each disk or pool counts by itself, so one full disk alerts though the others are empty. The \
                           alert ends after five minutes at or under the limit."
          .into()
      }
      (Kind::HostDown, ..) => "The watcher had no reading from the host for that time. A refused login or a changed \
                               certificate counts at once. A restart after an agent update does not count."
        .into(),
      (Kind::Metric, RuleMetric::Cpu | RuleMetric::Memory, _) => {
        "The value has to stay over the limit for the whole time. The alert ends once it stayed at or under it for the \
         same time."
          .into()
      }
      (Kind::Metric, RuleMetric::Gpu, _) => {
        "The busiest GPU counts. It has to stay over the limit for the whole time.".into()
      }
      (Kind::Metric, RuleMetric::Latency, _) => {
        "The round trip from the computer that the watcher runs on. It has to stay over the limit for the whole time. \
         A good limit depends on the link: look at the Latency graph on Overview first. A host that does not answer \
         makes no latency alert. That is what “Host down” is for."
          .into()
      }
      (Kind::Metric, RuleMetric::Load, _) => "The 1 minute average. A host with 8 cores is busy at about 8.".into(),
      (Kind::Metric, RuleMetric::Download | RuleMetric::Upload, _) => {
        "The number on Overview: the network interfaces of a host together, without loopback and most virtual ones. \
         Always in Mbit/s here, whatever Options says about rates."
          .into()
      }
      (Kind::Temperature, _, sensor) => {
        let (range, sign) = (self.unit.limits(), words::sign(self.unit));
        let hottest = if sensor == Sensor::Gpu {
          "The hottest GPU counts. "
        } else {
          ""
        };
        format!(
          "{hottest}The value has to stay over the limit for the whole time. The limit is in {sign}, the unit from \
           Options, from {} to {}.",
          range.start(),
          range.end()
        )
      }
      (Kind::Update, ..) => {
        "An agent or a TrueNAS app has a newer version. Agents that refuse updates make no alert.".into()
      }
    }
  }

  /// The hosts to tick, each with whether it can report what the condition needs.
  fn host_choices(&self) -> Vec<Choice> {
    let condition = self.shape();
    let choice = |item: &Item<ShownHost>| {
      let host = item.value();
      let (note, is_bad) = match self.watching.reports(item.id(), condition) {
        Reported::No => (
          format!("cannot report this: {}", words::cannot_report(host.source(), condition)),
          true,
        ),
        Reported::Unknown => ("not known yet".to_owned(), false),
        Reported::Yes if self.crashes_only(item.id()) => {
          ("crashes only: “needs action” starts with TrueNAS 27".to_owned(), false)
        }
        Reported::Yes => (String::new(), false),
      };
      let source = match host.source() {
        ShownSource::Agent => "Agent",
        ShownSource::Local => "This computer",
        ShownSource::Ssh => "SSH",
        ShownSource::TrueNas {
          ..
        } => "TrueNAS API",
      };
      Choice {
        id: item.id(),
        is_bad,
        name: host.name().clone(),
        note: if note.is_empty() {
          source.to_owned()
        } else {
          format!("{source}, {note}")
        },
      }
    };
    self.watching.setup.hosts.iter().map(choice).collect()
  }

  /// What the user has to know about the hosts that the rule covers.
  fn host_note(&self) -> Option<(String, bool)> {
    let all = &self.watching.setup.hosts;
    if all.is_empty() {
      let note = "This Mako has no host yet. “Every host” still works: the rule covers hosts as they are added. Add \
                  them on Servers.";
      return Some((note.into(), false));
    }
    if !self.is_every && self.hosts.chosen.is_empty() {
      return Some((
        "No host is chosen, so this rule sends nothing. It still saves.".into(),
        true,
      ));
    }
    let covered = all
      .iter()
      .filter(|host| self.is_every || self.hosts.chosen.contains(&host.id()));
    let covered: Vec<_> = covered.collect();
    let cannot: Vec<_> = covered
      .iter()
      .filter(|host| self.watching.reports(host.id(), self.shape()) == Reported::No)
      .map(|host| host.value().name().as_str())
      .collect();
    if cannot.is_empty() {
      return None;
    }
    if cannot.len() == covered.len() {
      let which = if self.is_every { "hosts" } else { "chosen hosts" };
      if self.counts() == Some(Measure::Latency) {
        let note =
          format!("None of the {which} can report this now, so the rule alerts on nothing: the watcher runs on it.");
        return Some((note, true));
      }
      let note = format!("None of the {which} can report this, so the rule sends nothing. It still saves.");
      return Some((note, true));
    }
    let count = words::counted(cannot.len(), "host");
    let note = format!(
      "{count} cannot report this: {}. The rule works for the others.",
      words::listed(&cannot)
    );
    Some((note, false))
  }

  /// The limit as the watcher keeps it, which is in °C for a temperature.
  fn limit(&self, cx: &App) -> Result<f64, Problem> {
    let text = self.limit.read(cx).value();
    if self.measure == Measure::Temperature {
      if let Some((celsius, _)) = self.typed.as_ref().filter(|(_, shown)| shown == text.trim()) {
        return Ok(*celsius);
      }
      let typed = self.limits().parse(&text)?;
      return Ok(self.unit.limit_to_celsius(typed as u16));
    }
    self.limits().parse(&text)
  }

  fn limit_problem(&self, problem: &Problem, cx: &App) -> String {
    let sign = match self.measure {
      Measure::Latency => " ms".into(),
      Measure::Load => String::new(),
      Measure::Network => " Mbit/s".into(),
      Measure::Percent => " %".into(),
      Measure::Temperature => format!(" {}", words::sign(self.unit)),
    };
    let text = self.limit.read(cx).value();
    match problem {
      Problem::Missing => "Type a limit.".into(),
      Problem::NotANumber => format!("“{}” is not a number.", text.trim()),
      Problem::TooHigh {
        highest,
      } => format!("The highest is {}{sign}.", number(*highest)),
      Problem::TooLow {
        lowest,
      } => format!("The lowest is {}{sign}.", number(*lowest)),
      Problem::TooManyDecimals {
        most: 0,
      } => {
        let near = text.trim().parse::<f64>().unwrap_or_default().round();
        format!("Only whole numbers work here, such as {}.", number(near))
      }
      Problem::TooManyDecimals {
        ..
      } => "A load takes one decimal at most, such as 8.5.".into(),
      problem => format!("This limit does not work: {problem}."),
    }
  }

  /// The numbers that the field of the limit takes, in the unit that shows.
  fn limits(&self) -> Limits {
    match self.measure {
      Measure::Latency => RuleMetric::Latency.limits(),
      Measure::Load => RuleMetric::Load.limits(),
      Measure::Network => RuleMetric::Download.limits(),
      Measure::Percent => Limits::PERCENT,
      Measure::Temperature => {
        let range = self.unit.limits();
        Limits::whole(f64::from(*range.start()), f64::from(*range.end()))
      }
    }
  }

  fn name_problem(&self, cx: &App) -> Option<String> {
    let name = self.name.read(cx).value().trim().to_owned();
    let taken: Vec<_> = self.others().map(|rule| rule.name().as_str()).collect();
    let problem = check_names(std::slice::from_ref(&name), &taken).remove(0)?;
    Some(match problem {
      NameProblem::Missing => "A rule needs a name.".into(),
      NameProblem::Taken | NameProblem::Twice => format!("Another rule is named “{name}”. Pick another name."),
      NameProblem::TooLong {
        length,
      } => format!(
        "A name has 100 characters at most. This one has {}.",
        format::count(length)
      ),
    })
  }

  /// The other rules of the watcher.
  fn others(&self) -> impl Iterator<Item = &Rule> {
    let rules = self.watching.setup.rules.iter();
    rules.filter(|rule| Some(rule.id()) != self.id).map(Item::value)
  }

  /// The rule as the form has it, or what is wrong with it.
  fn rule(&self, cx: &App) -> Result<Rule, Errors> {
    let name = self.name_problem(cx);
    let condition = match (self.condition(cx), name) {
      (Ok(condition), None) => condition,
      (Ok(_), name) => {
        return Err(Errors {
          name,
          ..Errors::default()
        });
      }
      (Err(errors), name) => {
        return Err(Errors {
          name,
          ..errors
        });
      }
    };
    Ok(Rule::new(
      &self.name.read(cx).value(),
      condition,
      self.covers(),
      self.destinations.chosen.clone(),
      self.was.starter(),
    ))
  }

  /// Reads the rule back as a sentence.
  fn sentence(&self, mako: &Mako, cx: &App) -> String {
    let condition = match self.condition(cx) {
      Ok(condition) => words::condition(condition, self.unit),
      Err(_) if self.counts() == Some(Measure::Latency) && self.limit.read(cx).value().trim().is_empty() => {
        let Ok(minutes) = Limits::MINUTES.parse(&self.minutes.read(cx).value()) else {
          return "This rule is not complete yet. Type each number.".into();
        };
        format!("Latency over … ms for {}", words::minutes(minutes as u32))
      }
      Err(_) => return "This rule is not complete yet. Type each number.".into(),
    };
    let hosts = match self.covers() {
      RuleHosts::Every => "every host".to_owned(),
      RuleHosts::Some(hosts) => {
        let mut shown = names(&hosts, &self.watching.setup.hosts);
        shown.extend(
          super::hosts::waiting_hosts(&mako.settings, &self.watching)
            .filter(|h| hosts.contains(&h.id()))
            .map(|h| h.name().as_str()),
        );
        words::listed_or(&shown, "no host")
      }
    };
    let mut destinations = names(&self.destinations.chosen, &self.watching.setup.destinations);
    destinations.extend(
      mako
        .settings
        .waiting()
        .destinations
        .iter()
        .filter(|item| self.destinations.chosen.contains(&item.id()))
        .map(|item| item.value().name.as_str()),
    );
    let destinations = words::listed_or(&destinations, "no destination");
    format!("This rule says: {condition}, on {hosts}, to {destinations}.")
  }

  /// The condition with made-up numbers, for what does not follow from them.
  const fn shape(&self) -> Condition {
    self.condition_with(50.0, 5)
  }

  fn show_temperature(&mut self, celsius: f64, window: &mut Window, cx: &mut App) {
    let shown = self.unit.limit(celsius).to_string();
    self.typed = Some((celsius, shown.clone()));
    self.limit.update(cx, |limit, cx| limit.set_value(shown, window, cx));
  }

  /// Puts the condition of the rule into the fields.
  fn take(&mut self, window: &mut Window, cx: &mut App) {
    let (limit, minutes) = match self.was.condition() {
      Condition::AppTrouble => {
        self.kind = Kind::AppTrouble;
        (None, None)
      }
      Condition::Disk {
        limit,
      } => {
        self.kind = Kind::Disk;
        (Some(limit), None)
      }
      Condition::HostDown {
        minutes,
      } => {
        self.kind = Kind::HostDown;
        (None, Some(minutes))
      }
      Condition::Metric {
        limit,
        metric,
        minutes,
      } => {
        (self.kind, self.metric) = (Kind::Metric, metric);
        (Some(limit), Some(minutes))
      }
      Condition::Temperature {
        limit,
        minutes,
        sensor,
      } => {
        (self.kind, self.sensor) = (Kind::Temperature, sensor);
        (Some(limit), Some(minutes))
      }
      Condition::Update => {
        self.kind = Kind::Update;
        (None, None)
      }
    };
    self.measure = self.counts().unwrap_or(self.measure);
    match limit {
      Some(limit) if self.measure == Measure::Temperature => self.show_temperature(limit, window, cx),
      Some(limit) => {
        let limit = limit.to_string();
        self.limit.update(cx, |field, cx| field.set_value(limit, window, cx));
      }
      None => {}
    }
    if let Some(minutes) = minutes {
      let minutes = minutes.to_string();
      self
        .minutes
        .update(cx, |field, cx| field.set_value(minutes, window, cx));
    }
  }

  /// Says in which unit somebody typed a temperature that this one can only show rounded.
  fn typed_elsewhere(&self, cx: &App) -> Option<String> {
    let shown = self.limit.read(cx).value();
    let (celsius, _) = self
      .typed
      .as_ref()
      .filter(|(_, text)| self.kind == Kind::Temperature && text == shown.trim())?;
    let gives = |unit: Temperature| (unit.limit_to_celsius(unit.limit(*celsius)) - celsius).abs() < 1e-6;
    let units = [
      Temperature::Celsius,
      Temperature::Fahrenheit,
      Temperature::Kelvin,
      Temperature::Rankine,
    ];
    let unit = units
      .into_iter()
      .find(|unit| gives(*unit))
      .filter(|_| !gives(self.unit))?;
    Some(format!(
      "This limit was typed as {} and shows as the nearest whole number. Saving does not change it unless you type a \
       new one.",
      words::temperature(*celsius, unit)
    ))
  }
}

/// What is wrong with each field.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Errors {
  limit: Option<String>,
  minutes: Option<String>,
  name: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
  AppTrouble,
  Disk,
  HostDown,
  Metric,
  Temperature,
  Update,
}

impl Kind {
  /// In the order in which the form shows them.
  const ALL: [(Self, &str); 6] = [
    (Self::HostDown, "Host down"),
    (Self::Metric, "A metric"),
    (Self::Disk, "Disk nearly full"),
    (Self::Temperature, "Temperature"),
    (Self::AppTrouble, "App trouble"),
    (Self::Update, "Update"),
  ];

  const fn has_minutes(self) -> bool {
    matches!(self, Self::HostDown | Self::Metric | Self::Temperature)
  }
}

impl Mako {
  pub(super) fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let opener = self.alerts.rules.add.clone();
    self.open_rule_form(None, &opener, window, cx);
  }

  pub(super) fn edit_rule(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
    let row = self.alerts.rules.rows.get(id);
    if let Some(opener) = row.map(|row| row.main.clone()) {
      self.open_rule_form(Some(id), &opener, window, cx);
    }
  }

  fn open_rule_form(&mut self, id: Option<ItemId>, opener: &FocusHandle, window: &mut Window, cx: &mut Context<Self>) {
    let Some(watching) = self.alerts.watcher.shown().as_ref().map(|shown| shown.watching.clone()) else {
      return;
    };
    let item = id.and_then(|id| watching.setup.rules.iter().find(|rule| rule.id() == id));
    let base = item.map(|item| (item.id(), item.version()));
    let unit = self.settings.temperature();
    let draft = Draft::new(item, watching.clone(), unit, window, cx);
    let fields = [draft.limit.clone(), draft.minutes.clone(), draft.name.clone()];
    for filter in [draft.hosts.filter(), draft.destinations.filter()] {
      cx.observe(filter, |_, _, cx| cx.notify()).detach();
    }
    let draft = cx.new(|_| draft);
    for (index, field) in fields.iter().enumerate() {
      let draft = draft.clone();
      // An error goes as soon as its field changes.
      cx.subscribe(field, move |_, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
          draft.update(cx, |draft, _| {
            let errors = &mut draft.errors;
            *[&mut errors.limit, &mut errors.minutes, &mut errors.name][index] = None;
          });
          cx.notify();
        }
      })
      .detach();
    }
    let form = Form::new(Part::Rules, base, RuleFields(draft), opener, cx);
    self.open_alert_form(form, window, cx);
  }
}

/// What the number of a limit counts. A limit stays when the condition changes to one that counts the same.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Measure {
  Latency,
  Load,
  Network,
  Percent,
  Temperature,
}

/// Finds one of the two lists in the form.
type Of = fn(&mut Draft) -> &mut Ticks;

/// The form of one rule.
struct RuleFields(Entity<Draft>);

impl RuleFields {
  /// A row of joined buttons, each of which changes the rule.
  fn choices<T: Copy + 'static, const COUNT: usize>(
    &self,
    title: &'static str,
    choices: [(&'static str, bool, T); COUNT],
    choose: fn(&mut Draft, T, &mut Window, &mut App),
    draft: &Draft,
    palette: &Palette,
    cx: &Context<Mako>,
  ) -> Div {
    let is_locked = draft.is_locked;
    let buttons = choices
      .into_iter()
      .enumerate()
      .map(|(index, (label, is_chosen, choice))| {
        let form = self.0.clone();
        let id = SharedString::from(format!("{title}: {label}"));
        segment(id, label, is_chosen, index + 1 == COUNT, palette)
          .when(is_locked, |button| palette.disabled(button.cursor_default(), 0.6))
          .on_click(cx.listener(move |_, _, window, cx| {
            form.update(cx, |draft, cx| choose(draft, choice, window, cx));
            cx.notify();
          }))
          .test_support()
      });
    labelled(title, palette).child(
      div().flex().child(
        div()
          .border_2()
          .border_color(palette.line)
          .flex()
          .flex_wrap()
          .children(buttons),
      ),
    )
  }

  fn destinations(&self, draft: &Draft, mako: &Mako, cx: &Context<Mako>) -> Div {
    let palette = &mako.palette;
    let add = &mako.alerts.rules.add_destination;
    let (mut choices, owner) = (
      draft.destination_choices(),
      (&self.0, (|draft| &mut draft.destinations) as Of),
    );
    let missing = &mako.settings.waiting().destinations;
    choices.extend(
      missing
        .iter()
        .filter(|item| draft.was.destinations().contains(&item.id()))
        .map(|item| Choice {
          id: item.id(),
          is_bad: true,
          name: item.value().name.clone(),
          note: format!(
            "{}, not complete",
            super::destinations::details(&item.value().service).0
          ),
        }),
    );
    let list = draft
      .destinations
      .render("destination", &choices, owner, draft.is_locked, palette, cx);
    let can_add = !draft.is_locked && draft.watching.setup.destinations.len() < ListKind::Destinations.most();
    let add = button("rule-add-destination", "Add a destination for this rule", palette)
      .max_w_full()
      .whitespace_normal()
      .h_auto()
      .min_h(px(44.0 * mako.text_scale.max(1.0)))
      .when(!can_add, |button| button.text_color(palette.muted))
      .when(can_add, |button| {
        button.on_click(cx.listener(|this, _, window, cx| this.add_destination_for_rule(window, cx)))
      })
      .child("+ Add a destination")
      .test_support()
      .track_focus(add)
      .a11y_disabled(!can_add);
    labelled("Destinations", palette)
      .child(list)
      .child(div().flex().child(add))
      .children(
        draft
          .back
          .clone()
          .map(|back| said("rule-back", back, palette.text, Role::Status)),
      )
      .children(
        (if !missing.is_empty() && draft.watching.setup.destinations.is_empty() {
          Some((
            "No destination is complete yet. Complete one on Destinations.".to_owned(),
            true,
          ))
        } else {
          draft.destination_note()
        })
        .map(|(note, is_bad)| {
          let color = if is_bad { palette.warn } else { palette.muted };
          said("rule-destinations-note", note, color, Role::Status)
        }),
      )
  }

  fn hosts(&self, draft: &Draft, mako: &Mako, cx: &Context<Mako>) -> Div {
    let palette = &mako.palette;
    let every = [
      ("Every host", draft.is_every, true),
      ("Some hosts", !draft.is_every, false),
    ];
    let choose = |draft: &mut Draft, is_every, _: &mut Window, _: &mut App| {
      if !draft.is_locked {
        draft.is_every = is_every;
      }
    };
    let mut choices = draft.host_choices();
    let available = choices.len();
    if let RuleHosts::Some(ids) = draft.was.hosts() {
      choices.extend(
        super::hosts::waiting_hosts(&mako.settings, &draft.watching)
          .filter(|host| ids.contains(&host.id()))
          .map(|host| Choice {
            id: host.id(),
            is_bad: true,
            name: host.name().clone(),
            note: "waits for its key".into(),
          }),
      );
    }
    let list = (!draft.is_every).then(|| {
      let owner = (&self.0, (|draft| &mut draft.hosts) as Of);
      draft
        .hosts
        .render("host", &choices, owner, draft.is_locked, palette, cx)
    });
    let later = "Also covers hosts that are added on Servers later.";
    self
      .choices("Hosts", every, choose, draft, palette, cx)
      .when(draft.is_every, |hosts| {
        hosts.child(said("rule-hosts-later", later, palette.muted, Role::Label))
      })
      .children(list)
      .children(
        draft
          .host_note()
          .filter(|_| available > 0 || choices.is_empty())
          .map(|(note, is_bad)| {
            let color = if is_bad { palette.warn } else { palette.muted };
            said("rule-hosts-note", note, color, Role::Status)
          }),
      )
  }
}

impl Fields for RuleFields {
  fn came_back(&mut self, back: Back, cx: &mut App) {
    self.0.update(cx, |draft, _| {
      draft.back = Some(match back {
        Back::Saved(ListKind::Destinations, id, name) => {
          if draft.watching.setup.version_of(id).is_some() {
            draft.choose_saved(id, &name)
          } else {
            let text = format!("“{name}” was saved. Mako chooses it for this rule once the watcher shows it.");
            draft.awaited = Some((id, name));
            text
          }
        }
        Back::Saved(..) | Back::Cancelled => "You are back from Destinations. Nothing changed.".into(),
        Back::NotSaved => {
          "The destination could not be saved, so it is not here. What you typed in this rule is as you left it.".into()
        }
      });
    });
  }

  fn can_save(&self, cx: &App) -> bool {
    self.0.read(cx).id.is_none() || self.has_changed(cx)
  }

  fn compare(&self, theirs: &ShownItem, cx: &App) -> Option<[String; 2]> {
    let ShownItem::Rule(theirs) = theirs else {
      return None;
    };
    let draft = self.0.read(cx);
    let lines = |rule: &Rule| {
      let hosts = match rule.hosts() {
        RuleHosts::Every => "every host".to_owned(),
        RuleHosts::Some(_) => {
          let hosts = draft.watching.hosts_of(rule).map(|host| host.value().name().as_str());
          words::listed_or(&hosts.collect::<Vec<_>>(), "no host")
        }
      };
      let all = draft.watching.setup.destinations.iter();
      let destinations = all.filter(|item| rule.destinations().contains(&item.id()));
      let destinations: Vec<_> = destinations.map(|item| item.value().name().as_str()).collect();
      format!(
        "{}\n{}\nOn {hosts}\nTo {}",
        rule.name(),
        words::condition(rule.condition(), draft.unit),
        words::listed_or(&destinations, "no destination")
      )
    };
    Some([lines(&draft.rule(cx).ok()?), lines(theirs.value())])
  }

  fn edit(&mut self, base: Base, cx: &mut App) -> Option<Edit> {
    let rule = self.0.read(cx).rule(cx);
    self.0.update(cx, |draft, cx| {
      draft.errors = rule.as_ref().err().cloned().unwrap_or_default();
      cx.notify();
    });
    let value = rule.ok()?;
    Some(Edit::Rule(match base {
      None => ItemEdit::Add(value),
      Some((id, version)) => ItemEdit::Replace {
        id,
        value,
        version,
      },
    }))
  }

  fn follow(&mut self, watching: &Arc<Watching>, cx: &mut App) -> Option<u64> {
    self.0.update(cx, |draft, cx| draft.follow(watching, cx))
  }

  fn forget_gone(&mut self, list: ListKind, id: ItemId, cx: &mut App) {
    self.0.update(cx, |draft, _| {
      let (ticks, what) = match list {
        ListKind::Destinations => (&mut draft.destinations, "destinations"),
        ListKind::Hosts => (&mut draft.hosts, "hosts"),
        ListKind::Rules => return,
      };
      ticks.chosen.retain(|chosen| *chosen != id);
      ticks.error = Some(format!(
        "One of the chosen {what} is gone from the watcher. It is no longer part of the rule. Save again if that is \
         fine."
      ));
    });
  }

  fn forget_secret(&mut self, _: &mut App) {}

  fn has_changed(&self, cx: &App) -> bool {
    let draft = self.0.read(cx);
    draft.rule(cx).is_ok_and(|rule| !is_same(&rule, &draft.was)) || draft.rule(cx).is_err()
  }

  fn item(&self) -> String {
    // The name can be another one by now than the one that was typed, and this says which rule it is about.
    "the rule".into()
  }

  fn render(&self, mako: &Mako, window: &mut Window, cx: &mut Context<Mako>) -> AnyElement {
    let unit = mako.settings.temperature();
    self.0.update(cx, |draft, cx| {
      draft.follow_unit(unit, window, cx);
      let choices = draft.host_choices();
      draft.hosts.look(&choices, window, cx);
      let choices = draft.destination_choices();
      draft.destinations.look(&choices, window, cx);
    });
    let (palette, draft) = (&mako.palette, self.0.read(cx));
    let (kind, metric, sensor) = (draft.kind, draft.metric, draft.sensor);
    let kinds = Kind::ALL.map(|(choice, label)| (label, choice == kind, (choice, metric, sensor)));
    let metrics = [
      RuleMetric::Cpu,
      RuleMetric::Gpu,
      RuleMetric::Memory,
      RuleMetric::Load,
      RuleMetric::Download,
      RuleMetric::Upload,
      RuleMetric::Latency,
    ]
    .map(|choice| (words::metric(choice), choice == metric, (kind, choice, sensor)));
    let sensors = [(Sensor::Cpu, "CPU"), (Sensor::Gpu, "GPU")]
      .map(|(choice, label)| (label, choice == sensor, (kind, metric, choice)));
    let limit = draft.counts().map(|measure| {
      let (label, after) = match measure {
        Measure::Latency => ("Over", "ms"),
        Measure::Load => ("Over", "(the 1 minute average)"),
        Measure::Network => ("Over", "Mbit/s"),
        Measure::Percent if kind == Kind::Disk => ("Full over", "%"),
        Measure::Percent => ("Over", "%"),
        Measure::Temperature => ("Over", words::sign(unit)),
      };
      number_field(
        "rule-limit",
        label,
        after,
        &draft.limit,
        draft,
        draft.errors.limit.as_ref(),
        palette,
      )
    });
    let minutes = kind.has_minutes().then(|| {
      let error = draft.errors.minutes.as_ref();
      number_field(
        "rule-minutes",
        "For how long",
        "minutes",
        &draft.minutes,
        draft,
        error,
        palette,
      )
    });
    let title = if draft.id.is_some() {
      "Edit the rule"
    } else {
      "A new rule"
    };
    let name = draft.errors.name.as_ref();
    let name_hint = "Mako names it after what it alerts on, until you type a name.";
    let is_filled = draft.name.read(cx).value().as_str() == draft.filled;
    div()
      .flex()
      .flex_col()
      .gap(px(14.0))
      .child(heading(title, 11.0, palette))
      .child(
        div()
          .border_1()
          .border_color(palette.line)
          .border_dashed()
          .px(px(12.0))
          .py(px(8.0))
          .child(said(
            "rule-sentence",
            draft.sentence(mako, cx),
            palette.strong,
            Role::Status,
          )),
      )
      .child(self.choices("What it alerts on", kinds, Draft::choose, draft, palette, cx))
      .when(kind == Kind::Metric, |form| {
        form.child(self.choices("Which metric", metrics, Draft::choose, draft, palette, cx))
      })
      .when(kind == Kind::Temperature, |form| {
        form.child(self.choices("Whose temperature", sensors, Draft::choose, draft, palette, cx))
      })
      .when(limit.is_some() || minutes.is_some(), |form| {
        form.child(div().flex().flex_wrap().gap(px(24.0)).children(limit).children(minutes))
      })
      .child(said("rule-hint", draft.hint(), palette.muted, Role::Label))
      .children(
        draft
          .typed_elsewhere(cx)
          .map(|note| said("rule-typed", note, palette.muted, Role::Label)),
      )
      .child(
        labelled("Name", palette)
          .child(
            text_box(
              "rule-name",
              &draft.name,
              "Name of the rule",
              name.is_some(),
              draft.is_locked,
              palette,
            )
            .max_w(palette.text_width(560.0)),
          )
          .children(name.map(|error| said("rule-name-error", error.clone(), palette.warn, Role::Alert)))
          .when(is_filled && draft.id.is_none(), |field| {
            field.child(said("rule-name-hint", name_hint, palette.muted, Role::Label))
          }),
      )
      .child(self.hosts(draft, mako, cx))
      .child(self.destinations(draft, mako, cx))
      .children(
        draft
          .ends(cx)
          .map(|note| said("rule-ends", note, palette.warn, Role::Status)),
      )
      .into_any_element()
  }

  fn set_locked(&mut self, is_locked: bool, cx: &mut App) {
    self.0.update(cx, |draft, _| draft.is_locked = is_locked);
  }

  fn show_error(&mut self, error: CheckError, cx: &mut App) {
    self.0.update(cx, |draft, cx| {
      let text = Some(match (error.field, error.problem) {
        (Field::Limit, problem) => draft.limit_problem(&problem, cx),
        (Field::Name, Problem::Taken) => "Another rule has this name. Pick another name.".into(),
        (_, problem) => format!("The watcher says: {problem}."),
      });
      match error.field {
        Field::Limit => draft.errors.limit = text,
        Field::Minutes => draft.errors.minutes = text,
        Field::Name => draft.errors.name = text,
        _ => {}
      }
    });
  }

  fn start(&self, cx: &App) -> FocusHandle {
    let draft = self.0.read(cx);
    if draft.hosts.error.is_some() && !draft.is_every {
      return draft.hosts.start(&draft.host_choices(), cx);
    }
    if draft.destinations.error.is_some() {
      return draft.destinations.start(&draft.destination_choices(), cx);
    }
    let field = if draft.errors.limit.is_some() {
      &draft.limit
    } else if draft.errors.minutes.is_some() {
      &draft.minutes
    } else if draft.errors.name.is_some() || draft.counts().is_none() {
      &draft.name
    } else {
      &draft.limit
    };
    field.focus_handle(cx)
  }

  fn typed_name(&self, cx: &App) -> Option<String> {
    let draft = self.0.read(cx);
    Some(draft.name.read(cx).value().trim().to_owned())
  }
}

/// Whether two rules say the same, in whatever order they name things.
fn is_same(one: &Rule, other: &Rule) -> bool {
  let is_same = |one: &[ItemId], other: &[ItemId]| one.len() == other.len() && one.iter().all(|id| other.contains(id));
  let has_same_hosts = match (one.hosts(), other.hosts()) {
    (RuleHosts::Some(one), RuleHosts::Some(other)) => is_same(one, other),
    (one, other) => one == other,
  };
  has_same_hosts
    && one.name() == other.name()
    && one.condition() == other.condition()
    && is_same(one.destinations(), other.destinations())
}

fn minutes_problem(problem: &Problem, text: &str) -> String {
  match problem {
    Problem::Missing => "Type how many minutes.".into(),
    Problem::NotANumber => format!("“{}” is not a number.", text.trim()),
    Problem::TooHigh {
      ..
    } => "The longest is 1,440 minutes, which is a day.".into(),
    Problem::TooLow {
      ..
    } => "The shortest is 1 minute.".into(),
    Problem::TooManyDecimals {
      ..
    } => "Only whole minutes work here.".into(),
    problem => format!("This time does not work: {problem}."),
  }
}

/// The names of these items, in the order of the watcher.
fn names<'a, T: Named>(ids: &[ItemId], items: &'a [Item<T>]) -> Vec<&'a str> {
  let named = items.iter().filter(|item| ids.contains(&item.id()));
  named.map(|item| item.value().name()).collect()
}

/// A number with commas between the thousands.
fn number(number: f64) -> String {
  if number.fract() == 0.0 && number >= 0.0 {
    format::count(number as usize)
  } else {
    number.to_string()
  }
}

fn number_field(
  id: &'static str,
  label: &'static str,
  after: &'static str,
  field: &Entity<InputState>,
  draft: &Draft,
  error: Option<&String>,
  palette: &Palette,
) -> Div {
  let spoken = if id == "rule-limit" && draft.measure == Measure::Latency {
    Some(match error {
      Some(error) => format!("{label}, invalid, {error}"),
      None => format!("{label}, ms"),
    })
  } else {
    None
  };
  labelled(label, palette)
    .child(
      div()
        .flex()
        .gap(px(10.0))
        .items_center()
        .flex_wrap()
        .child(
          text_box(
            id,
            field,
            spoken.as_deref().unwrap_or(label),
            error.is_some(),
            draft.is_locked,
            palette,
          )
          .w(palette.text_width(120.0)),
        )
        .child(div().text_color(palette.muted).child(after)),
    )
    .children(error.map(|error| {
      let id = SharedString::from(format!("{id}-error"));
      said(id, error.clone(), palette.warn, Role::Alert)
    }))
}

/// The name that a rule gets until the user types one.
const fn own_name(kind: Kind, metric: RuleMetric, sensor: Sensor) -> &'static str {
  match (kind, metric, sensor) {
    (Kind::AppTrouble, ..) => "App trouble",
    (Kind::Disk, ..) => "Disk nearly full",
    (Kind::HostDown, ..) => "Host down",
    (Kind::Metric, RuleMetric::Cpu, _) => "High CPU",
    (Kind::Metric, RuleMetric::Download, _) => "High download",
    (Kind::Metric, RuleMetric::Gpu, _) => "High GPU",
    (Kind::Metric, RuleMetric::Latency, _) => "High latency",
    (Kind::Metric, RuleMetric::Load, _) => "High load",
    (Kind::Metric, RuleMetric::Memory, _) => "High memory",
    (Kind::Metric, RuleMetric::Upload, _) => "High upload",
    (Kind::Temperature, _, Sensor::Cpu) => "High CPU temperature",
    (Kind::Temperature, _, Sensor::Gpu) => "High GPU temperature",
    (Kind::Update, ..) => "Updates",
  }
}

/// Those of the items that are still there.
fn still<T>(ids: &[ItemId], items: &[Item<T>], kept: &[ItemId]) -> Vec<ItemId> {
  let is_there = |id: &&ItemId| kept.contains(id) || items.iter().any(|item| item.id() == **id);
  ids.iter().filter(is_there).copied().collect()
}
