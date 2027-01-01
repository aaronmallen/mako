//! The page that says whether somebody watches, and what they watch.

mod destination_form;
pub(crate) mod destinations;
pub(crate) mod form;
mod hosts;
mod old_places;
mod open;
mod outside;
mod panel;
mod rows;
mod rule_form;
mod rules;
mod starters;
mod ticks;
mod trial;
mod words;

use gpui_kit::{
  App, Context, Div, ElementId, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Rgba, Role,
  SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, div, prelude::FluentBuilder,
};
use mako_model::Delivery;
use mako_monitor::{Monitor, Shown, Watcher, WatcherState};

use self::{
  destinations::DestinationsPart,
  form::{Form, Part},
  open::OpenAlerts,
  outside::OutsidePart,
  rules::RulesPart,
};
use crate::{
  app::Mako,
  ui::{
    self,
    section::page_title,
    tabs::{Tab, Tabs},
  },
};

/// The tabs of the page, in their order.
const TABS: [Page; 5] = [Page::Open, Page::Rules, Page::Destinations, Page::Hosts, Page::Watcher];

/// What the Alerts page holds between two frames.
pub struct AlertsScreen {
  destinations: DestinationsPart,
  pub(crate) form: Option<Form>,
  /// The watcher as the monitor gave it last.
  heard: Watcher,
  open: OpenAlerts,
  outside: OutsidePart,
  rules: RulesPart,
  /// The part that was saved a moment ago, and when.
  saved: Option<(Part, i64)>,
  /// Everything on the page that comes from the setup.
  setup: FocusHandle,
  pub(crate) tabs: Tabs<Page>,
  title: FocusHandle,
  watcher: Watcher,
  watcher_title: FocusHandle,
}

impl AlertsScreen {
  pub fn new(monitor: &Monitor, window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let watcher = monitor.watcher();
    Self {
      destinations: DestinationsPart::new(cx),
      form: None,
      heard: watcher.clone(),
      open: OpenAlerts::new(window, cx),
      outside: OutsidePart::new(cx),
      rules: RulesPart::new(cx),
      saved: None,
      setup: cx.focus_handle(),
      tabs: Tabs::new(Page::Open, cx),
      title: cx.focus_handle(),
      watcher,
      watcher_title: cx.focus_handle(),
    }
  }

  /// Takes in how the watcher does now, and returns whether that changed anything.
  pub fn follow(&mut self, watcher: Watcher, now: i64, cx: &mut App) -> bool {
    let has_changed = self.heard != watcher;
    if has_changed {
      self.heard = watcher.clone();
      self.show(watcher, now, cx);
    }
    let was_saved = self.saved.is_some();
    self.saved = self.saved.filter(|(_, at)| !form::is_saved_over(*at, now));
    let was_added = self.rules.starters.tidy(now);
    let has_paused = self.destinations.trials.tidy(now);
    self.open.tidy(now) || was_added || has_paused || has_changed || was_saved != self.saved.is_some()
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    let is_in_form = self.form.as_ref().is_some_and(|form| form.is_typing(window, cx));
    is_in_form || self.open.filter().focus_handle(cx).is_focused(window)
  }

  /// Forgets what the user saw on the page, as they leave it.
  pub fn leave(&mut self) {
    self.form = None;
    self.destinations.trials.leave();
  }

  /// Whether Mako cannot reach the watcher, the watcher cannot do its job, or a destination fails.
  pub fn needs_look(&self) -> bool {
    match self.watcher.state() {
      WatcherState::Connecting => false,
      WatcherState::Watching => self.watcher.shown().as_ref().is_some_and(|shown| {
        let watching = &shown.watching;
        let fails = |delivery| matches!(delivery, Delivery::Fails | Delivery::Gone | Delivery::Refused);
        !watching.can_write || watching.destinations.iter().any(|health| fails(health.delivery))
      }),
      WatcherState::CannotRead(_)
      | WatcherState::MakoTooOld
      | WatcherState::NoAnswer {
        ..
      }
      | WatcherState::Stopped => true,
    }
  }

  /// Takes a key while the tabs have the keyboard.
  pub fn press(&mut self, key: &str, window: &Window) -> bool {
    self.tabs.press(key, &TABS, window)
  }

  pub(crate) fn show(&mut self, watcher: Watcher, now: i64, cx: &mut App) {
    self
      .destinations
      .follow(self.watcher.shown().as_ref(), watcher.shown().as_ref(), cx);
    self.destinations.trials.follow(watcher.shown().as_ref(), now, cx);
    self
      .open
      .follow(self.watcher.shown().as_ref(), watcher.shown().as_ref(), now, cx);
    self
      .rules
      .follow(self.watcher.shown().as_ref(), watcher.shown().as_ref(), cx);
    if let Some(form) = &mut self.form {
      // Without a setup the form stood alone, so its tab is the one that the user was on.
      if self.watcher.shown().is_none() && watcher.shown().is_some() {
        self.tabs.open(form.part().page());
      }
      form.follow(watcher.state());
      if let Some(shown) = watcher.shown() {
        form.see(&shown.watching, cx);
      }
    }
    self.watcher = watcher;
  }

  /// Whether the open tab is the one of this form. Without a setup the form stands alone.
  pub(crate) fn shows(&self, form: &Form) -> bool {
    self.watcher.shown().is_none() || self.tabs.chosen() == form.part().page()
  }

  /// The title of the page, where the focus goes first.
  pub const fn title(&self) -> &FocusHandle {
    &self.title
  }

  pub const fn watcher(&self) -> &Watcher {
    &self.watcher
  }

  #[cfg(test)]
  pub const fn filter(&self) -> &gpui_kit::Entity<gpui_kit::component::input::InputState> {
    self.open.filter()
  }

  /// When the part that says "Saved" was saved.
  #[cfg(test)]
  pub fn saved_at(&self) -> Option<i64> {
    self.saved.map(|(_, at)| at)
  }
}

impl Mako {
  pub(crate) fn render_alerts(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    let alerts = &self.alerts;
    let title = page_title("Alerts", &self.palette)
      .id("alerts-title")
      .aria_label("Alerts")
      .role(Role::Heading)
      .test_support()
      .track_focus(&alerts.title);
    let page = div().flex().flex_col().gap(ui::gap::SECTION).child(title);
    let Some(shown) = alerts.watcher.shown() else {
      // A form stays when the setup leaves, since it says what became of it.
      let part = alerts.form.as_ref().map(Form::part);
      let form = part.and_then(|part| self.render_form(part, window, cx));
      let is_in_form = alerts.form.as_ref().is_some_and(|form| form.has_focus(window, cx));
      if !is_in_form && alerts.setup.contains_focused(window, cx) {
        window.focus(&alerts.watcher_title, cx);
      }
      return page
        .child(self.watcher_panel())
        .child(div().track_focus(&alerts.setup).children(form));
    };
    let tabs = alerts.tabs.row(
      "Alerts",
      self.alert_tabs(shown, cx),
      |mako, tab, window, cx| mako.alerts.tabs.show(tab, window, cx),
      &self.palette,
      cx,
    );
    page.child(
      div()
        .flex()
        .flex_col()
        .gap(ui::gap::SECTION)
        .track_focus(&alerts.setup)
        .when(alerts.tabs.chosen() != Page::Watcher, |page| {
          page.child(self.watcher_strip(shown, cx))
        })
        .child(tabs)
        .map(|page| match alerts.tabs.chosen() {
          Page::Destinations => page.child(self.destinations_part(shown, window, cx)),
          Page::Hosts => page.child(self.hosts_part(shown, cx)),
          Page::Open => page.child(self.open_alerts(shown, window, cx)),
          Page::Rules => page.child(self.rules_part(shown, window, cx)),
          Page::Watcher => page
            .child(self.watcher_panel())
            .child(self.outside_part(shown, window, cx)),
        }),
    )
  }

  /// What each tab says of the part behind it.
  fn alert_tabs(&self, shown: &Shown, cx: &App) -> Vec<Tab<Page>> {
    let watching = &*shown.watching;
    let settings = self.monitor.settings();
    let missing = self.settings.waiting().destinations.len();
    TABS
      .into_iter()
      .map(|page| {
        let (name, count, needs_look) = match page {
          Page::Destinations => (
            "Destinations",
            Some(watching.setup.destinations.len() + missing),
            missing > 0 || destinations::failing(watching) > 0,
          ),
          Page::Hosts => {
            let hosts = hosts::Hosts::of(&settings, watching);
            ("Hosts", Some(hosts.watched.len()), hosts.trouble().next().is_some())
          }
          Page::Open => ("Open now", Some(watching.all_alerts), false),
          Page::Rules => (
            "Rules",
            Some(watching.setup.rules.len()),
            rules::is_any_silent(watching, &self.settings),
          ),
          Page::Watcher => (
            "Watcher",
            None,
            !panel::is_well(&self.alerts.watcher) || outside::is_failing(watching, self.alerts.watcher.state()),
          ),
        };
        Tab {
          count,
          is_unsaved: self
            .alerts
            .form
            .as_ref()
            .is_some_and(|form| form.has_unsaved_on(page, cx)),
          look: needs_look.then_some("needs a look"),
          ..Tab::new(page, name)
        }
      })
      .collect()
  }
}

/// The parts of the page, each behind a tab.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
  Destinations,
  Hosts,
  Open,
  Rules,
  Watcher,
}

/// A line of text that a screen reader finds.
fn said<I: Into<ElementId>, T: Into<SharedString>>(
  id: I,
  text: T,
  color: Rgba,
  role: Role,
) -> impl IntoElement + use<I, T> {
  let (id, text): (ElementId, SharedString) = (id.into(), text.into());
  div()
    .id(id)
    .aria_label(text.clone())
    .role(role)
    .text_color(color)
    .child(text)
    .test_support()
}

/// A badge that wraps when it is long. The colors are those of its edge and its text.
fn tag(text: impl Into<SharedString>, colors: (Rgba, Rgba)) -> Div {
  ui::badge(text, colors).max_w_full().whitespace_normal()
}
