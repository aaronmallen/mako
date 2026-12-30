//! The list of hosts on Changes.

use gpui_kit::{Anchor, KeyDownEvent, ScrollHandle, anchored, deferred};
use mako_model::ItemId;

use super::*;
use crate::{scroll, widget::panel};

impl LogScreen {
  pub(super) fn reset_filter(&mut self) {
    self.count = STEP;
    self.current = None;
    self.found = None;
    self.gap = None;
    self.news_label = None;
    self.page.reset();
  }
}

impl Mako {
  pub(super) fn host_picker(&self, cx: &Context<Self>) -> Div {
    let picker = &self.docs.changes.picker;
    let palette = &self.palette;
    let name = picker.of.as_ref().map_or("All hosts".into(), changes::name);
    let toggle = button("changes-host", format!("Show changes: {name}"), palette)
      .track_focus(&picker.button)
      .aria_expanded(picker.open)
      .when(picker.of.is_some(), |button| button.border_color(palette.accent))
      .on_click(cx.listener(|this, _, window, cx| this.toggle_hosts(window, cx)))
      .child(div().max_w(px(240.0)).truncate().child(name))
      .child(arrows("▾", palette.muted))
      .test_support();
    div()
      .relative()
      .flex_none()
      .child(toggle)
      .capture_key_down(cx.listener(Self::picker_key))
      .when(picker.open, |anchor| {
        let items = self.host_choices(cx).into_iter().enumerate().map(|(index, of)| {
          let name = of.as_ref().map_or("All hosts".into(), changes::name);
          let selected = of == picker.of;
          let active = index == picker.active;
          let disabled = of == Some(LogOf::Lab) && self.settings.docs().is_none();
          let label = if disabled {
            format!("{name}. Needs a docs folder.")
          } else {
            name.to_string()
          };
          div()
            .id(SharedString::from(format!("changes-choice-{index}")))
            .aria_label(label.clone())
            .aria_selected(selected)
            .role(Role::ListBoxOption)
            .border_2()
            .border_color(if active { palette.strong } else { palette.panel })
            .when(selected, |row| row.bg(palette.wash))
            .flex_none()
            .min_h(px(44.0))
            .px(px(10.0))
            .py(px(8.0))
            .when(!disabled, |row| {
              row
                .cursor_pointer()
                .hover(move |style| style.underline())
                .on_click(cx.listener(move |this, _, window, cx| this.pick_host(of.clone(), window, cx)))
            })
            .child(label)
            .test_support()
        });
        let rows = div()
          .id("changes-choices")
          .role(Role::ListBox)
          .aria_label("Hosts")
          .flex()
          .flex_col()
          .children(items);
        let list = panel(palette)
          .id("changes-hosts")
          .occlude()
          .w(px(340.0))
          .max_h(px(280.0))
          .on_mouse_down_out(cx.listener(|this, _, _, cx| {
            this.docs.changes.picker.open = false;
            cx.notify();
          }))
          .when(self.settings.hosts().len() >= 9, |list| {
            list.child(field(&picker.narrow, "Narrow by name", palette))
          })
          .child(scroll::upright("changes-hosts-bar", rows, &picker.scroll))
          .test_support();
        anchor.child(
          div()
            .absolute()
            .left_0()
            .top(px(46.0))
            .child(deferred(anchored().anchor(Anchor::TopLeft).snap_to_window().child(list)).with_priority(1)),
        )
      })
  }

  pub(super) fn pick_host(&mut self, of: Option<LogOf>, window: &mut Window, cx: &mut Context<Self>) {
    let log = &mut self.docs.changes;
    log.picker.id = match &of {
      Some(LogOf::Host(name)) => self
        .settings
        .hosts()
        .iter()
        .find(|host| host.name() == name)
        .map(mako_config::Host::id),
      _ => None,
    };
    log.picker.of = of;
    log.picker.open = false;
    window.focus(&log.picker.button, cx);
    log.reset_filter();
    cx.notify();
  }

  fn host_choices(&self, cx: &App) -> Vec<Option<LogOf>> {
    let words = self.docs.changes.picker.narrow.read(cx).value().trim().to_lowercase();
    [None, Some(LogOf::Lab)]
      .into_iter()
      .chain(
        self
          .settings
          .hosts()
          .iter()
          .map(|host| Some(LogOf::Host(host.name().clone()))),
      )
      .filter(|of| {
        of.as_ref()
          .map_or("All hosts".into(), changes::name)
          .to_lowercase()
          .contains(&words)
      })
      .collect()
  }

  fn picker_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
    let key = event.keystroke.key.as_str();
    if !self.docs.changes.picker.open {
      if key == "down" {
        self.toggle_hosts(window, cx);
        cx.stop_propagation();
      }
      return;
    }
    let choices = self.host_choices(cx);
    let picker = &mut self.docs.changes.picker;
    let last = choices.len().saturating_sub(1);
    match key {
      "tab" => {
        picker.open = false;
        cx.notify();
        return;
      }
      "escape" => self.toggle_hosts(window, cx),
      "enter" => {
        if let Some(of) = choices.get(picker.active)
          && (of != &Some(LogOf::Lab) || self.settings.docs().is_some())
        {
          self.pick_host(of.clone(), window, cx);
        }
      }
      "down" | "end" | "home" | "up" => {
        picker.active = match key {
          "down" => (picker.active + 1).min(last),
          "end" => last,
          "home" => 0,
          _ => picker.active.saturating_sub(1),
        };
        picker.scroll.scroll_to_item(picker.active);
      }
      _ => return,
    }
    cx.stop_propagation();
    cx.notify();
  }

  fn toggle_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let picker = &mut self.docs.changes.picker;
    picker.open = !picker.open;
    if picker.open {
      picker.narrow.update(cx, |field, cx| field.set_value("", window, cx));
      picker.active = match &picker.of {
        Some(LogOf::Host(name)) => {
          2 + self
            .settings
            .hosts()
            .iter()
            .position(|host| host.name() == name)
            .unwrap_or_default()
        }
        Some(LogOf::Lab) => 1,
        None => 0,
      };
      picker.scroll.scroll_to_item(picker.active);
    }
    if picker.open && self.settings.hosts().len() >= 9 {
      picker.narrow.update(cx, |field, cx| field.focus(window, cx));
    } else {
      window.focus(&picker.button, cx);
    }
    cx.notify();
  }
}

pub(super) struct Picker {
  active: usize,
  button: FocusHandle,
  id: Option<ItemId>,
  narrow: Entity<InputState>,
  pub(super) of: Option<LogOf>,
  pub(super) open: bool,
  scroll: ScrollHandle,
}

impl Picker {
  pub(super) fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let narrow = cx.new(|cx| InputState::new(window, cx).placeholder("Narrow by name"));
    cx.subscribe(&narrow, |this, _, _: &InputEvent, cx| {
      this.docs.changes.picker.active = 0;
      cx.notify();
    })
    .detach();
    Self {
      active: 0,
      button: cx.focus_handle().tab_index(0).tab_stop(true),
      id: None,
      narrow,
      of: None,
      open: false,
      scroll: ScrollHandle::new(),
    }
  }

  pub(super) fn follow(&mut self, hosts: &[mako_config::Host]) {
    if let Some(id) = &self.id {
      self.of = hosts
        .iter()
        .find(|host| host.id() == *id)
        .map(|host| LogOf::Host(host.name().clone()));
      if self.of.is_none() {
        self.id = None;
      }
    }
  }

  pub(super) fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.narrow.focus_handle(cx).is_focused(window)
  }
}
