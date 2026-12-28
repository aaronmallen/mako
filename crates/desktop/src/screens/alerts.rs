//! The page that says whether somebody watches, and what they watch.

mod open;
mod panel;
mod words;

use gpui_kit::{
  App, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Role,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, div, px,
};
use mako_monitor::{Monitor, Watcher};

use self::open::OpenAlerts;
use crate::{app::Mako, widget::heading};

/// What the Alerts page holds between two frames.
pub struct AlertsScreen {
  /// The watcher as the monitor gave it last.
  heard: Watcher,
  open: OpenAlerts,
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
      heard: watcher.clone(),
      open: OpenAlerts::new(window, cx),
      setup: cx.focus_handle(),
      title: cx.focus_handle(),
      watcher,
      watcher_title: cx.focus_handle(),
    }
  }

  /// Takes in how the watcher does now, and returns whether that changed anything.
  pub fn follow(&mut self, watcher: Watcher, now: i64, cx: &App) -> bool {
    let has_changed = self.heard != watcher;
    if has_changed {
      self.heard = watcher.clone();
      self.show(watcher, now, cx);
    }
    self.open.tidy(now) || has_changed
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.open.filter().focus_handle(cx).is_focused(window)
  }

  #[cfg(test)]
  pub const fn filter(&self) -> &gpui_kit::Entity<gpui_kit::component::input::InputState> {
    self.open.filter()
  }

  pub(crate) fn show(&mut self, watcher: Watcher, now: i64, cx: &App) {
    self
      .open
      .follow(self.watcher.shown().as_ref(), watcher.shown().as_ref(), now, cx);
    self.watcher = watcher;
  }

  /// The title of the page, where the focus goes first.
  pub const fn title(&self) -> &FocusHandle {
    &self.title
  }
}

impl Mako {
  pub(crate) fn render_alerts(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    let alerts = &self.alerts;
    let title = heading("Alerts", 18.0, &self.palette)
      .id("alerts-title")
      .aria_label("Alerts")
      .role(Role::Heading)
      .track_focus(&alerts.title)
      .test_support();
    let page = div()
      .flex()
      .flex_col()
      .gap(px(24.0))
      .child(title)
      .child(self.watcher_panel());
    let Some(shown) = alerts.watcher.shown() else {
      if alerts.setup.contains_focused(window, cx) {
        window.focus(&alerts.watcher_title, cx);
      }
      return page;
    };
    page.child(
      div()
        .flex()
        .flex_col()
        .gap(px(24.0))
        .track_focus(&alerts.setup)
        .child(self.open_alerts(shown, window, cx)),
    )
  }
}
