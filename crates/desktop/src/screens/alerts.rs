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
  App, Context, ElementId, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Rgba, Role,
  SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, div, px,
};
use mako_model::Delivery;
use mako_monitor::{Monitor, Watcher, WatcherState};

use self::{
  destinations::DestinationsPart,
  form::{Form, Part},
  open::OpenAlerts,
  outside::OutsidePart,
  rules::RulesPart,
};
use crate::{app::Mako, widget::heading};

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
      form.follow(watcher.state());
      if let Some(shown) = watcher.shown() {
        form.see(&shown.watching, cx);
      }
    }
    self.watcher = watcher;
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
    let title = heading("Alerts", 18.0, &self.palette)
      .id("alerts-title")
      .aria_label("Alerts")
      .role(Role::Heading)
      .test_support()
      .track_focus(&alerts.title);
    let page = div()
      .flex()
      .flex_col()
      .gap(px(24.0))
      .child(title)
      .child(self.watcher_panel());
    let Some(shown) = alerts.watcher.shown() else {
      // A form stays when the setup leaves, since it says what became of it.
      let part = alerts.form.as_ref().map(Form::part);
      let form = part.and_then(|part| self.render_form(part, window, cx));
      if form.is_none() && alerts.setup.contains_focused(window, cx) {
        window.focus(&alerts.watcher_title, cx);
      }
      return page.child(div().track_focus(&alerts.setup).children(form));
    };
    page.child(
      div()
        .flex()
        .flex_col()
        .gap(px(24.0))
        .track_focus(&alerts.setup)
        .child(self.open_alerts(shown, window, cx))
        .child(self.hosts_part(shown, cx))
        .child(self.rules_part(shown, window, cx))
        .child(self.destinations_part(shown, window, cx))
        .child(self.outside_part(shown, window, cx)),
    )
  }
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
