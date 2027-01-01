//! The list of hosts on Changes.

use gpui_kit::{Anchor, KeyDownEvent, ScrollHandle, anchored, deferred};
use mako_model::ItemId;

use super::*;
use crate::{
  scroll,
  ui::{self, marked},
  widget::panel,
};

impl LogScreen {
  pub(super) fn picker_mut(&mut self, about: bool) -> &mut Picker {
    if about { &mut self.about } else { &mut self.picker }
  }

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
  pub(in crate::screens::docs) fn host_picker(&self, about: bool, cx: &Context<Self>) -> Div {
    let log = &self.docs.changes;
    let picker = if about { &log.about } else { &log.picker };
    let palette = &self.palette;
    let default = if about { "Pick what it is about" } else { "All hosts" };
    let name = picker.of.as_ref().map_or(default.into(), changes::name);
    let id = if about { "changes-about" } else { "changes-host" };
    let label = if about { "About" } else { "Show changes" };
    let toggle = button(id, format!("{label}: {name}"), palette)
      .track_focus(&picker.button)
      .aria_expanded(picker.open)
      .when(picker.of.is_some(), |button| marked(button, palette))
      .on_click(cx.listener(move |this, _, window, cx| this.toggle_hosts(about, window, cx)))
      .h_auto()
      .min_h(crate::widget::scaled(44.0))
      .whitespace_normal()
      .child(div().max_w(palette.text_width(240.0)).child(name))
      .child(arrows("▾", palette.muted))
      .test_support();
    div()
      .relative()
      .flex_none()
      .child(toggle)
      .capture_key_down(cx.listener(move |this, event, window, cx| this.picker_key(about, event, window, cx)))
      .when(picker.open, |anchor| {
        let items = self.host_choices(about, cx).into_iter().enumerate().map(|(index, of)| {
          let name = of.as_ref().map_or("All hosts".into(), changes::name);
          let selected = of == picker.of;
          let active = index == picker.active;
          let why = if about {
            of.as_ref().and_then(|of| self.cannot_write(of))
          } else {
            (of == Some(LogOf::Lab) && self.settings.docs().is_none()).then(|| "Needs a docs folder.".into())
          };
          let disabled = why.is_some();
          let label = if let Some(why) = why {
            format!("{name}. {why}")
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
                .on_click(cx.listener(move |this, _, window, cx| this.pick_host(about, of.clone(), window, cx)))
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
          .border_1()
          .border_color(palette.line)
          .rounded_none()
          .shadow(ui::shadow::soft(palette.shadow))
          .w(palette.text_width(340.0))
          .max_w(px(512.0))
          .max_h(px(280.0))
          .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
            this.docs.changes.picker_mut(about).open = false;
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
            .top(relative(1.0))
            .child(deferred(anchored().anchor(Anchor::TopLeft).snap_to_window().child(list)).with_priority(1)),
        )
      })
  }

  pub(in crate::screens::docs) fn pick_host(
    &mut self,
    about: bool,
    of: Option<LogOf>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    if about && of.as_ref().is_none_or(|of| self.cannot_write(of).is_some()) {
      return;
    }
    let log = &mut self.docs.changes;
    let picker = log.picker_mut(about);
    picker.select(of.clone(), self.settings.hosts());
    picker.open = false;
    window.focus(&picker.button, cx);
    if about {
      if let (Some(writing), Some(of)) = (&mut log.writing, of) {
        writing.choose(of);
      }
    } else {
      log.reset_filter();
    }
    cx.notify();
  }

  fn host_choices(&self, about: bool, cx: &App) -> Vec<Option<LogOf>> {
    let picker = if about {
      &self.docs.changes.about
    } else {
      &self.docs.changes.picker
    };
    let words = picker.narrow.read(cx).value().trim().to_lowercase();
    [None, Some(LogOf::Lab)]
      .into_iter()
      .skip(usize::from(about))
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

  fn picker_key(&mut self, about: bool, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
    let key = event.keystroke.key.as_str();
    if !self.docs.changes.picker_mut(about).open {
      if key == "down" {
        self.toggle_hosts(about, window, cx);
        cx.stop_propagation();
      }
      return;
    }
    let choices = self.host_choices(about, cx);
    let picker = self.docs.changes.picker_mut(about);
    let last = choices.len().saturating_sub(1);
    match key {
      "tab" => {
        picker.open = false;
        cx.notify();
        return;
      }
      "escape" => self.toggle_hosts(about, window, cx),
      "enter" => {
        if let Some(of) = choices.get(picker.active)
          && (of != &Some(LogOf::Lab) || self.settings.docs().is_some())
        {
          self.pick_host(about, of.clone(), window, cx);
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

  fn toggle_hosts(&mut self, about: bool, window: &mut Window, cx: &mut Context<Self>) {
    if about
      && !self
        .docs
        .changes
        .writing
        .as_ref()
        .is_some_and(|writing| writing.can_choose())
    {
      return;
    }
    let picker = self.docs.changes.picker_mut(about);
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
      picker.active = picker.active.saturating_sub(usize::from(about));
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

pub(in crate::screens::docs) struct Picker {
  active: usize,
  button: FocusHandle,
  id: Option<ItemId>,
  narrow: Entity<InputState>,
  pub(in crate::screens::docs) of: Option<LogOf>,
  pub(super) open: bool,
  scroll: ScrollHandle,
}

impl Picker {
  pub(super) fn new(about: bool, window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let narrow = cx.new(|cx| InputState::new(window, cx).placeholder("Narrow by name"));
    cx.subscribe(&narrow, move |this, _, _: &InputEvent, cx| {
      this.docs.changes.picker_mut(about).active = 0;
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

  pub(in crate::screens::docs) fn select(&mut self, of: Option<LogOf>, hosts: &[mako_config::Host]) {
    self.id = match &of {
      Some(LogOf::Host(name)) => hosts.iter().find(|host| host.name() == name).map(mako_config::Host::id),
      _ => None,
    };
    self.of = of;
  }
}
