//! How a person makes a row of graphs or panels taller or lower.

use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

use gpui_kit::{
  AnyElement, Context, CursorStyle, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
  MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement,
  Styled, Task, TestSupportExt, Window, canvas, deferred, div, prelude::FluentBuilder, px, relative,
};
use mako_config::Layout;

use super::Screen;
use crate::{app::Mako, widget::button};

/// The greatest height of a row, unless its contents need more.
const GREATEST: f32 = 1200.0;
/// How far a key moves an edge, and how far it does with Shift.
const STEP: (f32, f32) = (10.0, 50.0);
/// How long after the last key Mako saves the size.
const WAIT: Duration = Duration::from_millis(500);

/// A size that shows and may not be saved yet.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Change {
  height: Option<f32>,
  limit: Option<Limit>,
  row: usize,
}

impl Change {
  fn apply<T: Copy + Eq>(self, layout: Layout<T>) -> Layout<T> {
    layout.with_height(self.row, self.height)
  }
}

/// An edge under the pointer with the button down.
struct Drag {
  /// The row and the box in it.
  at: (usize, usize),
  from: f32,
  least: f32,
  start: Pixels,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Limit {
  Greatest,
  Least,
}

/// What a person does with the edges of the shown page.
#[derive(Default)]
pub struct Sizing {
  /// The height of each box in the last frame, by its row and its place there.
  pub boxes: Rc<RefCell<HashMap<(usize, usize), Pixels>>>,
  change: Option<Change>,
  drag: Option<Drag>,
  /// Why the last size was not saved.
  error: Option<SharedString>,
  /// The keyboard focus of the edge of each row.
  focus: Vec<FocusHandle>,
  /// The row whose edge the pointer is over.
  over: Option<usize>,
  save: Option<Task<()>>,
  /// The height from before the first key on the edge that has the keyboard.
  was: Option<Option<f32>>,
}

impl Sizing {
  /// The layout with the size that the person is choosing.
  pub fn apply<T: Copy + Eq>(&self, layout: Layout<T>) -> Layout<T> {
    match self.change {
      Some(change) => change.apply(layout),
      None => layout,
    }
  }

  /// Puts the size from before a drag back.
  pub fn cancel_drag(&mut self) -> bool {
    let was_held = self.drag.take().is_some();
    if was_held {
      self.change = None;
    }
    was_held
  }

  #[cfg(test)]
  pub fn edge_focus(&self, row: usize) -> FocusHandle {
    self.focus[row].clone()
  }
}

impl Mako {
  /// Makes sure that each row has a place for the keyboard, and forgets a saved size once the keyboard went elsewhere.
  pub(super) fn follow_edges(&mut self, rows: usize, window: &Window, cx: &Context<Self>) {
    while self.sizing.focus.len() < rows {
      let focus = cx.focus_handle().tab_index(0).tab_stop(true);
      self.sizing.focus.push(focus);
    }
    let is_done = self.sizing.drag.is_none() && self.sizing.save.is_none();
    let has_left = |change: Change| {
      !self
        .sizing
        .focus
        .get(change.row)
        .is_some_and(|focus| focus.is_focused(window))
    };
    if is_done && self.sizing.change.is_some_and(has_left) {
      self.sizing.change = None;
      self.sizing.was = None;
    }
  }

  /// The strip under a box that makes its row taller or lower. The one after the last box takes the keyboard.
  pub(super) fn height_edge(
    &self,
    at: (usize, usize),
    names: &[&str],
    height: Option<u32>,
    window: &Window,
    cx: &Context<Self>,
  ) -> AnyElement {
    let palette = &self.palette;
    let (row, place) = at;
    let is_stop = place + 1 == names.len();
    let focus = self.sizing.focus.get(row);
    let is_focused = focus.is_some_and(|focus| focus.is_focused(window));
    let held = self.sizing.drag.as_ref().map(|drag| drag.at);
    let change = self.sizing.change.filter(|change| change.row == row);
    let limit = change.and_then(|change| change.limit);
    let color = if limit.is_some() {
      palette.warn
    } else if change.is_some() || held.is_some_and(|held| held.0 == row) {
      palette.accent
    } else {
      palette.accent_ink
    };
    let is_lit = is_focused || self.sizing.over == Some(row) || held.is_some_and(|held| held.0 == row);
    let is_mine = held.map_or(is_focused && is_stop, |held| held == at);
    let chip = change
      .filter(|_| is_mine)
      .and_then(|change| change.height)
      .map(|height| {
        let end = match limit {
          Some(Limit::Greatest) => " · greatest",
          Some(Limit::Least) => " · least",
          None => "",
        };
        format!("{height} px{end}")
      });
    let ring = palette.strong;
    let strip = div()
      .id(SharedString::from(format!("height-{row}-{place}")))
      .absolute()
      .bottom(px(-18.0))
      .cursor(CursorStyle::ResizeUpDown)
      .flex()
      .h(px(16.0))
      .items_center()
      .left(px(-2.0))
      .occlude()
      .on_hover(cx.listener(move |this, over: &bool, _, cx| {
        if *over {
          this.sizing.over = Some(row);
        } else if this.sizing.over == Some(row) {
          this.sizing.over = None;
        }
        cx.notify();
      }))
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
          // The keyboard stays where it is.
          window.prevent_default();
          this.hold_edge(at, event, cx);
        }),
      )
      .right(px(-2.0))
      .when(is_lit, |strip| strip.child(div().bg(color).h(px(4.0)).w_full()))
      .children(chip.map(|chip| {
        let text = div()
          .id("size-chip")
          .aria_label(chip.clone())
          .bg(palette.panel)
          .border_2()
          .border_color(color)
          .flex_none()
          .line_height(relative(1.4))
          .px(px(10.0))
          .py(px(2.0))
          .text_color(palette.strong)
          .text_size(palette.text_size(18.0))
          .whitespace_nowrap()
          .child(chip)
          .test_support();
        div()
          .absolute()
          .bottom_0()
          .flex()
          .items_center()
          .justify_center()
          .left_0()
          .right_0()
          .top_0()
          .child(deferred(text))
      }));
    let Some(focus) = focus.filter(|_| is_stop) else {
      return strip.test_support().into_any_element();
    };
    let value = height.map_or_else(|| "normal".into(), |height| format!("{height} pixels"));
    let end = match limit {
      Some(Limit::Greatest) => ", the greatest",
      Some(Limit::Least) => ", the least",
      None => "",
    };
    strip
      .aria_label(format!("Height of the row with {}", listed(names)))
      .aria_orientation(gpui_kit::Orientation::Horizontal)
      .aria_value(format!("{value}{end}"))
      .focus_visible(move |strip| strip.border_2().border_color(ring))
      .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| this.press_edge(at, event, cx)))
      .role(Role::Splitter)
      .test_support()
      .track_focus(focus)
      .into_any_element()
  }

  /// Ends what a person does with the edges, for when the page goes away.
  pub(crate) fn leave_edges(&mut self, cx: &mut Context<Self>) {
    self.settle_size(cx);
    self.sizing = Sizing {
      error: self.sizing.error.take(),
      ..Sizing::default()
    };
  }

  /// Drops a drag and saves what the keys chose. False when that failed.
  pub(crate) fn settle_size(&mut self, cx: &mut Context<Self>) -> bool {
    self.sizing.cancel_drag();
    self.save_size(cx)
  }

  /// Says that the last size was not saved, until somebody closes it.
  pub(crate) fn size_notice(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    let palette = &self.palette;
    let error = self.sizing.error.clone()?;
    let notice = div()
      .id("size-error")
      .aria_label(format!("{error} The old size is back."))
      .bg(palette.panel)
      .border_2()
      .border_color(palette.warn)
      .flex()
      .flex_col()
      .flex_none()
      .gap(px(6.0))
      .items_start()
      .px(px(16.0))
      .py(px(12.0))
      .role(Role::Status)
      .child(div().max_w_full().text_color(palette.warn).child(error))
      .child("The old size is back.")
      .child(
        button("close-size-error", "Close", palette)
          .min_h(px(44.0))
          .on_click(cx.listener(|this, _, _, cx| {
            this.sizing.error = None;
            cx.notify();
          }))
          .child("Close")
          .test_support(),
      )
      .test_support();
    Some(notice)
  }

  /// Follows the pointer over the whole window while it holds an edge.
  pub(crate) fn watch_edge(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    self.sizing.drag.as_ref()?;
    let mako = cx.entity();
    let watch = canvas(
      |_, _, _| (),
      move |_, (), window, _| {
        window.set_window_cursor_style(CursorStyle::ResizeUpDown);
        let shared = mako.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
          if phase.capture() {
            shared.update(cx, |this, cx| match event.pressed_button {
              Some(MouseButton::Left) => this.pull_edge(event.position.y, cx),
              // The button came up where Mako does not hear it.
              _ => this.release_edge(cx),
            });
            cx.stop_propagation();
          }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
          if phase.capture() && event.button == MouseButton::Left {
            mako.update(cx, |this, cx| {
              this.pull_edge(event.position.y, cx);
              this.release_edge(cx);
            });
          }
        });
      },
    );
    Some(watch.absolute().size_0())
  }

  /// How tall a box is, and the least height of its row.
  fn edge_range(&self, at: (usize, usize)) -> Option<(f32, f32)> {
    let boxes = self.sizing.boxes.borrow();
    let from = f32::from(*boxes.get(&at)?);
    let least = match self.screen {
      Screen::Overview => self.least_graph_row(at.0, &boxes),
      _ => return None,
    };
    Some((from, least.ceil()))
  }

  fn hold_edge(&mut self, at: (usize, usize), event: &MouseDownEvent, cx: &mut Context<Self>) {
    self.save_size(cx);
    self.sizing.change = None;
    self.sizing.was = None;
    if event.click_count >= 2 {
      self.sizing.change = Some(Change {
        height: None,
        limit: None,
        row: at.0,
      });
      self.save_size(cx);
      self.sizing.change = None;
    } else if let Some((from, least)) = self.edge_range(at) {
      self.overview.hide_marks();
      self.sizing.drag = Some(Drag {
        at,
        from,
        least,
        start: event.position.y,
      });
    }
    cx.notify();
  }

  fn press_edge(&mut self, at: (usize, usize), event: &KeyDownEvent, cx: &mut Context<Self>) {
    let stroke = &event.keystroke;
    let modifiers = stroke.modifiers;
    if modifiers.control || modifiers.platform || modifiers.alt || modifiers.function || self.sizing.drag.is_some() {
      return;
    }
    let key = match stroke.key.as_str() {
      "j" if self.settings.vim_keys() => "down",
      "k" if self.settings.vim_keys() => "up",
      key => key,
    };
    let Some((drawn, least)) = self.edge_range(at) else {
      return;
    };
    if self.sizing.change.is_some_and(|change| change.row != at.0) {
      self.save_size(cx);
      self.sizing.change = None;
      self.sizing.was = None;
    }
    let chosen = self.sizing.change.and_then(|change| change.height);
    let from = chosen.unwrap_or(drawn);
    let step = if modifiers.shift { STEP.1 } else { STEP.0 };
    let change = match key {
      "down" => sized(at.0, from + step, least),
      "end" => sized(at.0, f32::INFINITY, least),
      "home" => sized(at.0, 0.0, least),
      "up" => sized(at.0, from - step, least),
      "enter" => Change {
        height: None,
        limit: None,
        row: at.0,
      },
      "escape" => match self.sizing.was.take() {
        Some(height) => Change {
          height,
          limit: None,
          row: at.0,
        },
        None => return,
      },
      _ => return,
    };
    cx.stop_propagation();
    if key != "escape" {
      let saved = self.settings.overview().height(at.0).map(|height| height as f32);
      self.sizing.was.get_or_insert(saved);
    }
    self.sizing.change = Some(change);
    if matches!(key, "enter" | "escape") {
      self.save_size(cx);
      self.sizing.change = None;
    } else {
      self.sizing.save = Some(cx.spawn(async move |this, cx| {
        cx.background_executor().timer(WAIT).await;
        let _ = this.update(cx, |this, cx| this.save_size(cx));
      }));
    }
    cx.notify();
  }

  fn pull_edge(&mut self, to: Pixels, cx: &mut Context<Self>) {
    let Some(drag) = &self.sizing.drag else {
      return;
    };
    let by = f32::from(to - drag.start);
    // A press that shakes a little is no drag.
    if self.sizing.change.is_none() && by.abs() < 2.0 {
      return;
    }
    let change = Some(sized(drag.at.0, drag.from + by, drag.least));
    if self.sizing.change != change {
      self.sizing.change = change;
      cx.notify();
    }
  }

  fn release_edge(&mut self, cx: &mut Context<Self>) {
    if self.sizing.drag.take().is_some() {
      self.save_size(cx);
      self.sizing.change = None;
      cx.notify();
    }
  }

  /// Saves the size that shows, if it is a new one. The old size comes back when that fails.
  fn save_size(&mut self, cx: &mut Context<Self>) -> bool {
    self.sizing.save = None;
    let Some(change) = self.sizing.change else {
      return true;
    };
    if change.apply(self.settings.overview().clone()) == *self.settings.overview() {
      return true;
    }
    let saved = self.monitor.update_settings(|settings| {
      let layout = change.apply(settings.overview().clone());
      settings.with_overview(layout)
    });
    cx.notify();
    match saved {
      Ok(settings) => {
        self.settings = settings;
        true
      }
      Err(error) => {
        self.sizing.change = None;
        self.sizing.error = Some(format!("The new size was not saved: {error}.").into());
        false
      }
    }
  }
}

/// The names in one phrase, such as "CPU, GPU and Memory".
fn listed(names: &[&str]) -> String {
  match names {
    [] => String::new(),
    [only] => (*only).to_owned(),
    [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
  }
}

/// A row at this height, or at the limit it is past.
fn sized(row: usize, height: f32, least: f32) -> Change {
  let greatest = GREATEST.max(least);
  let limit = if height <= least {
    Some(Limit::Least)
  } else if height >= greatest {
    Some(Limit::Greatest)
  } else {
    None
  };
  Change {
    height: Some(height.clamp(least, greatest).round()),
    limit,
    row,
  }
}
