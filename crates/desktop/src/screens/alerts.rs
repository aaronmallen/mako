//! The page that says whether somebody watches, and what they watch.

mod panel;

use gpui_kit::{
  App, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
  TestSupportExt, div, px,
};
use mako_monitor::{Monitor, Watcher};

use crate::{app::Mako, widget::heading};

/// What the Alerts page holds between two frames.
pub struct AlertsScreen {
  /// The watcher as the monitor gave it last.
  heard: Watcher,
  title: FocusHandle,
  pub(crate) watcher: Watcher,
}

impl AlertsScreen {
  pub fn new(monitor: &Monitor, cx: &App) -> Self {
    let watcher = monitor.watcher();
    Self {
      heard: watcher.clone(),
      title: cx.focus_handle(),
      watcher,
    }
  }

  /// Takes in how the watcher does now, and returns whether that changed anything.
  pub fn follow(&mut self, watcher: Watcher) -> bool {
    let has_changed = self.heard != watcher;
    if has_changed {
      self.watcher = watcher.clone();
      self.heard = watcher;
    }
    has_changed
  }

  /// The title of the page, where the focus goes first.
  pub const fn title(&self) -> &FocusHandle {
    &self.title
  }
}

impl Mako {
  pub(crate) fn render_alerts(&self) -> impl IntoElement + use<> {
    let title = heading("Alerts", 18.0, &self.palette)
      .id("alerts-title")
      .aria_label("Alerts")
      .role(Role::Heading)
      .track_focus(&self.alerts.title)
      .test_support();
    div()
      .flex()
      .flex_col()
      .gap(px(24.0))
      .child(title)
      .child(self.watcher_panel())
  }
}
