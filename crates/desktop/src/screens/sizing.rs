//! How a person changes the height of a row of graphs or panels, and the width of two boxes in it.

use std::{cell::RefCell, collections::HashMap, rc::Rc, time::Duration};

use gpui_kit::{
  Along, AnyElement, Axis, Context, CursorStyle, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
  MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Orientation, ParentElement, Pixels, Point, Role,
  SharedString, Size, StatefulInteractiveElement, Styled, Task, TestSupportExt, Window, canvas, deferred, div,
  prelude::FluentBuilder, px, relative,
};
use mako_config::Layout;

use super::Screen;
use crate::{app::Mako, widget::button};

/// The greatest height of a row, unless its contents need more.
const GREATEST: f32 = 1200.0;
/// The least width of a graph on Overview and of a panel of a host, beside another. Rows wrap before they have less room
/// than this for each of their boxes.
const NARROWEST: (f32, f32) = (280.0, 320.0);
/// How many boxes fit in a row.
const ROW: usize = 3;
/// How far a key moves an edge, and how far it does with Shift.
const STEP: (f32, f32) = (10.0, 50.0);
/// How long after the last key Mako saves the size.
const WAIT: Duration = Duration::from_millis(500);

/// The size of each box in the last frame, by its row and its place there.
pub type Boxes = Rc<RefCell<HashMap<(usize, usize), Size<Pixels>>>>;

/// A size that shows and may not be saved yet.
#[derive(Clone, Debug, PartialEq)]
struct Change {
  limit: Option<Limit>,
  row: usize,
  size: RowSize,
}

impl Change {
  fn apply<T: Copy + Eq>(&self, layout: Layout<T>) -> Layout<T> {
    match &self.size {
      RowSize::Height(height) => layout.with_height(self.row, *height),
      RowSize::Shares(shares) => layout.with_shares(self.row, shares),
    }
  }
}

/// An edge under the pointer with the button down.
struct Drag {
  edge: Edge,
  from: Start,
  start: Point<Pixels>,
}

/// What a person takes hold of, by the row and the place of a box in it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Edge {
  /// Under a box.
  Height(usize, usize),
  /// Between a box and the one after it.
  Width(usize, usize),
}

impl Edge {
  const fn axis(self) -> Axis {
    match self {
      Self::Height(..) => Axis::Vertical,
      Self::Width(..) => Axis::Horizontal,
    }
  }

  fn id(self) -> SharedString {
    match self {
      Self::Height(row, place) => format!("height-{row}-{place}").into(),
      Self::Width(row, place) => format!("width-{row}-{place}").into(),
    }
  }

  const fn row(self) -> usize {
    match self {
      Self::Height(row, _) | Self::Width(row, _) => row,
    }
  }

  /// The edge that stands for it where a row has only one.
  const fn whole(self) -> Self {
    match self {
      Self::Height(row, _) => Self::Height(row, 0),
      Self::Width(..) => self,
    }
  }
}

/// A row of boxes as the page draws it.
pub struct EdgeRow<'a> {
  pub at: usize,
  pub height: Option<u32>,
  /// Whether all of its boxes stand side by side.
  pub is_flat: bool,
  pub names: &'a [&'a str],
  /// The place of the last box with an edge under it. That one takes the keyboard for the row.
  pub stop: usize,
  pub widths: &'a [f32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Limit {
  Greatest,
  /// The box before the edge is as narrow as it gets.
  Left,
  Least,
  /// The box after the edge is.
  Right,
}

#[derive(Clone, Debug, PartialEq)]
enum RowSize {
  Height(Option<f32>),
  /// None when the boxes share the width evenly.
  Shares(Vec<f32>),
}

/// What a person does with the edges of the shown page.
#[derive(Default)]
pub struct Sizing {
  /// The size of each box in the last frame, by its row and its place there.
  pub boxes: Boxes,
  change: Option<Change>,
  drag: Option<Drag>,
  /// Why the last size was not saved.
  error: Option<SharedString>,
  /// How many boxes of each row stand side by side. None in a row with no edge.
  flat: Vec<usize>,
  /// The keyboard focus of each edge. Those under the boxes of a row have one together.
  focus: HashMap<Edge, FocusHandle>,
  /// The edge that the pointer is over.
  over: Option<Edge>,
  save: Option<Task<()>>,
  /// The edge that keys move, and the size from before the first one.
  was: Option<(Edge, RowSize)>,
}

impl Sizing {
  /// The layout with the size that the person is choosing.
  pub fn apply<T: Copy + Eq>(&self, layout: Layout<T>) -> Layout<T> {
    match &self.change {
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

  /// Forgets what nobody saved yet.
  pub fn drop_change(&mut self) {
    self.change = None;
    self.drag = None;
    self.save = None;
    self.was = None;
  }

  fn exists(&self, edge: Edge) -> bool {
    let count = self.flat.get(edge.row());
    match edge {
      Edge::Height(..) => count.is_some_and(|count| *count > 0),
      Edge::Width(_, place) => count.is_some_and(|count| place + 1 < *count),
    }
  }

  fn is_focused(&self, edge: Edge, window: &Window) -> bool {
    let focus = self.focus.get(&edge.whole());
    focus.is_some_and(|focus| focus.is_focused(window))
  }

  #[cfg(test)]
  pub fn edge_focus(&self, row: usize) -> FocusHandle {
    self.focus[&Edge::Height(row, 0)].clone()
  }

  #[cfg(test)]
  pub fn width_focus(&self, row: usize, place: usize) -> FocusHandle {
    self.focus[&Edge::Width(row, place)].clone()
  }
}

/// The sizes at the start of a drag or before a key.
enum Start {
  Height {
    from: f32,
    least: f32,
  },
  Widths {
    /// The share of each box of the row that is hidden, and none for one that shows.
    hidden: Vec<Option<f32>>,
    least: f32,
    widths: Vec<f32>,
  },
}

impl Start {
  /// The row when its edge moves by this much.
  fn moved(&self, edge: Edge, by: f32) -> Change {
    match (self, edge) {
      (
        Self::Height {
          from,
          least,
        },
        _,
      ) => {
        let greatest = GREATEST.max(*least);
        let height = from + by;
        let limit = if height <= *least {
          Some(Limit::Least)
        } else if height >= greatest {
          Some(Limit::Greatest)
        } else {
          None
        };
        Change {
          limit,
          row: edge.row(),
          size: RowSize::Height(Some(height.clamp(*least, greatest).round())),
        }
      }
      (
        Self::Widths {
          hidden,
          least,
          widths,
        },
        Edge::Width(row, place) | Edge::Height(row, place),
      ) => {
        let both = widths[place] + widths[place + 1];
        // Two boxes that have less than they need keep half of it each.
        let least = least.min(both / 2.0);
        let width = widths[place] + by;
        let limit = if width <= least {
          Some(Limit::Left)
        } else if width >= both - least {
          Some(Limit::Right)
        } else {
          None
        };
        let mut widths = widths.clone();
        widths[place] = width.clamp(least, both - least);
        widths[place + 1] = both - widths[place];
        Change {
          limit,
          row,
          size: RowSize::Shares(shares(&widths, hidden)),
        }
      }
    }
  }

  /// The normal height, or the same width for the two boxes at the edge.
  fn normal(&self, edge: Edge) -> Change {
    let size = match (self, edge) {
      (
        Self::Widths {
          hidden,
          widths,
          ..
        },
        Edge::Width(_, place),
      ) => {
        let mut widths = widths.clone();
        let half = (widths[place] + widths[place + 1]) / 2.0;
        widths[place] = half;
        widths[place + 1] = half;
        let shares = shares(&widths, hidden);
        let is_even = shares.iter().all(|share| (share - shares[0]).abs() < 0.001);
        RowSize::Shares(if is_even { Vec::new() } else { shares })
      }
      _ => RowSize::Height(None),
    };
    Change {
      limit: None,
      row: edge.row(),
      size,
    }
  }
}

impl Mako {
  /// The strips at a box that change the height of its row, and the width of it and of the next box.
  pub(super) fn edges(
    &self,
    row: &EdgeRow<'_>,
    place: usize,
    window: &Window,
    cx: &Context<Self>,
  ) -> impl Iterator<Item = AnyElement> + use<> {
    let foot = self.edge(Edge::Height(row.at, place), row, window, cx);
    let has_side = row.is_flat && place + 1 < row.names.len();
    let side = has_side.then(|| self.edge(Edge::Width(row.at, place), row, window, cx));
    std::iter::once(foot).chain(side)
  }

  /// Keeps up with the edges of a page, where these numbers of boxes stand side by side in each row. A row with no edge
  /// has none. Forgets a saved size once the keyboard went elsewhere.
  pub(super) fn follow_edges(&mut self, flat: Vec<usize>, window: &mut Window, cx: &mut Context<Self>) {
    let sizing = &mut self.sizing;
    sizing.flat = flat;
    if sizing.drag.as_ref().is_some_and(|drag| !sizing.exists(drag.edge)) {
      sizing.cancel_drag();
    }
    // The next frame measures them again.
    sizing.boxes.borrow_mut().clear();
    for row in 0..sizing.flat.len() {
      let foot = sizing.focus.entry(Edge::Height(row, 0));
      foot.or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true));
      for place in 0..ROW - 1 {
        let side = sizing.focus.entry(Edge::Width(row, place));
        side.or_insert_with(|| cx.focus_handle());
      }
    }
    let mut edges = sizing.focus.iter();
    let lost = edges.find(|(edge, focus)| focus.is_focused(window) && !sizing.exists(**edge));
    if let Some((edge, _)) = lost {
      let foot = Edge::Height(edge.row(), 0);
      if sizing.exists(foot) {
        window.focus(&sizing.focus[&foot], cx);
      } else {
        self.focus_page(window, cx);
      }
    }
    let sizing = &mut self.sizing;
    let has_left = sizing
      .was
      .as_ref()
      .is_none_or(|(edge, _)| !sizing.is_focused(*edge, window));
    if sizing.drag.is_none() && sizing.save.is_none() && has_left {
      sizing.change = None;
      sizing.was = None;
    }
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
    let cursor = cursor(self.sizing.drag.as_ref()?.edge);
    let mako = cx.entity();
    let watch = canvas(
      |_, _, _| (),
      move |_, (), window, _| {
        window.set_window_cursor_style(cursor);
        let shared = mako.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
          if phase.capture() {
            shared.update(cx, |this, cx| match event.pressed_button {
              Some(MouseButton::Left) => this.pull_edge(event.position, cx),
              // The button came up where Mako does not hear it.
              _ => this.release_edge(cx),
            });
            cx.stop_propagation();
          }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
          if phase.capture() && event.button == MouseButton::Left {
            mako.update(cx, |this, cx| {
              this.pull_edge(event.position, cx);
              this.release_edge(cx);
            });
          }
        });
      },
    );
    Some(watch.absolute().size_0())
  }

  fn edge(&self, edge: Edge, row: &EdgeRow<'_>, window: &Window, cx: &Context<Self>) -> AnyElement {
    let palette = &self.palette;
    let sizing = &self.sizing;
    let (Edge::Height(_, place) | Edge::Width(_, place)) = edge;
    let is_tall = matches!(edge, Edge::Height(..));
    let is_stop = !is_tall || place == row.stop;
    let is_focused = sizing.is_focused(edge, window);
    let held = sizing.drag.as_ref().map(|drag| drag.edge);
    let is_held = held.is_some_and(|held| held.whole() == edge.whole());
    let is_mine = held.map_or(is_focused && is_stop, |held| held == edge);
    let moved = held.or_else(|| sizing.was.as_ref().map(|(edge, _)| *edge));
    let change = sizing.change.as_ref();
    let change = change.filter(|_| moved.is_some_and(|moved| moved.whole() == edge.whole()));
    let limit = change.and_then(|change| change.limit);
    let color = if limit.is_some() {
      palette.warn
    } else if change.is_some() || is_held {
      palette.accent
    } else {
      palette.accent_ink
    };
    let is_lit = is_focused || sizing.over == Some(edge.whole()) || is_held;
    let whole: f32 = row.widths.iter().sum();
    let part = |place: usize| (row.widths.get(place).copied().unwrap_or_default() / whole * 100.0).round();
    let chip = change.filter(|_| is_mine).map(|change| {
      let end = match limit {
        Some(Limit::Greatest) => " · greatest",
        Some(_) => " · least",
        None => "",
      };
      match &change.size {
        RowSize::Height(height) => format!("{} px{end}", height.unwrap_or_default()),
        RowSize::Shares(_) => format!("{}% · {}%{end}", part(place), part(place + 1)),
      }
    });
    let ring = palette.strong;
    let strip = div()
      .id(edge.id())
      .absolute()
      .bottom(px(if is_tall { -18.0 } else { -2.0 }))
      .cursor(cursor(edge))
      .flex()
      .items_center()
      .justify_center()
      .occlude()
      .on_hover(cx.listener(move |this, over: &bool, _, cx| {
        if *over {
          this.sizing.over = Some(edge.whole());
        } else if this.sizing.over == Some(edge.whole()) {
          this.sizing.over = None;
        }
        cx.notify();
      }))
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
          // The keyboard stays where it is.
          window.prevent_default();
          this.hold_edge(edge, event, cx);
        }),
      )
      .when(is_tall, |strip| strip.h(px(16.0)).left(px(-2.0)).right(px(-2.0)))
      .when(!is_tall, |strip| strip.right(px(-22.0)).top(px(-2.0)).w(px(16.0)))
      .when(is_lit, |strip| {
        let bar = div().bg(color);
        strip.child(if is_tall {
          bar.h(px(4.0)).w_full()
        } else {
          bar.h_full().w(px(4.0))
        })
      })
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
    let Some(focus) = sizing.focus.get(&edge.whole()).filter(|_| is_stop) else {
      return strip.test_support().into_any_element();
    };
    let (label, value, orientation) = if is_tall {
      let value = row
        .height
        .map_or_else(|| "normal".into(), |height| format!("{height} pixels"));
      let end = match limit {
        Some(Limit::Greatest) => ", the greatest",
        Some(_) => ", the least",
        None => "",
      };
      (
        format!("Height of the row with {}", listed(row.names)),
        format!("{value}{end}"),
        Orientation::Horizontal,
      )
    } else {
      let (left, right) = (row.names[place], row.names[place + 1]);
      let end = match limit {
        Some(Limit::Left) => format!(", {left} is as narrow as it gets"),
        Some(Limit::Right) => format!(", {right} is as narrow as it gets"),
        _ => String::new(),
      };
      (
        format!("Width of {left} and {right}"),
        format!(
          "{left} {} percent, {right} {} percent{end}",
          part(place),
          part(place + 1)
        ),
        Orientation::Vertical,
      )
    };
    strip
      .aria_label(label)
      .aria_orientation(orientation)
      .aria_value(value)
      .focus_visible(move |strip| strip.border_2().border_color(ring))
      .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| this.press_edge(edge, event, window, cx)))
      .role(Role::Splitter)
      .test_support()
      .track_focus(focus)
      .into_any_element()
  }

  /// The sizes that an edge changes, as the last frame showed them.
  fn edge_start(&self, edge: Edge) -> Option<Start> {
    let boxes = self.sizing.boxes.borrow();
    match edge {
      Edge::Height(row, place) => {
        let from = f32::from(boxes.get(&(row, place))?.height);
        let least = match self.screen {
          Screen::Overview => self.least_graph_row(row, &boxes),
          Screen::Host(_) => self.least_panel_row(row, &boxes),
          _ => return None,
        };
        Some(Start::Height {
          from,
          least: least.ceil(),
        })
      }
      Edge::Width(row, _) => {
        let widths = (0..*self.sizing.flat.get(row)?).map(|place| Some(f32::from(boxes.get(&(row, place))?.width)));
        Some(Start::Widths {
          hidden: self.hidden_shares(row),
          least: self.least_width(),
          widths: widths.collect::<Option<_>>()?,
        })
      }
    }
  }

  /// Saves what the edge before did, and starts again.
  pub(super) fn finish_edge(&mut self, cx: &mut Context<Self>) {
    self.save_size(cx);
    self.sizing.change = None;
    self.sizing.was = None;
  }

  /// The share of each box of a row that is hidden, and none for one that shows.
  fn hidden_shares(&self, row: usize) -> Vec<Option<f32>> {
    let Screen::Host(_) = self.screen else {
      let row = self.settings.overview().rows().get(row);
      return vec![None; row.map_or(0, Vec::len)];
    };
    let layout = self.host_layout();
    let boxes = layout.rows().get(row).map_or(&[][..], Vec::as_slice);
    let shares = layout.shares(row).unwrap_or_else(|| vec![1.0; boxes.len()]);
    let whole: f32 = shares.iter().sum();
    let shares = boxes.iter().zip(shares);
    let shares = shares.map(|(tabs, share)| self.host_screen.is_hidden(tabs).then_some(share / whole));
    shares.collect()
  }

  fn hold_edge(&mut self, edge: Edge, event: &MouseDownEvent, cx: &mut Context<Self>) {
    self.finish_edge(cx);
    let Some(from) = self.edge_start(edge) else {
      return;
    };
    if event.click_count >= 2 {
      self.sizing.change = Some(from.normal(edge));
      self.finish_edge(cx);
    } else {
      self.overview.hide_marks();
      self.host_screen.hide_marks();
      self.sizing.drag = Some(Drag {
        edge,
        from,
        start: event.position,
      });
    }
    cx.notify();
  }

  fn press_edge(&mut self, edge: Edge, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
    let stroke = &event.keystroke;
    let modifiers = stroke.modifiers;
    if modifiers.control || modifiers.platform || modifiers.alt || modifiers.function || self.sizing.drag.is_some() {
      return;
    }
    let key = match stroke.key.as_str() {
      "h" if self.settings.vim_keys() => "left",
      "j" if self.settings.vim_keys() => "down",
      "k" if self.settings.vim_keys() => "up",
      "l" if self.settings.vim_keys() => "right",
      key => key,
    };
    let row = edge.row();
    let next = match (edge, key) {
      (Edge::Height(..), "left") => Some(Edge::Width(row, 0)),
      (Edge::Height(..), "right") => Some(Edge::Width(row, self.sizing.flat[row].saturating_sub(2))),
      (Edge::Width(..), "down" | "up") => Some(Edge::Height(row, 0)),
      _ => None,
    };
    if let Some(next) = next {
      if let Some(focus) = self.sizing.focus.get(&next).filter(|_| self.sizing.exists(next)) {
        window.focus(focus, cx);
      }
      cx.stop_propagation();
      cx.notify();
      return;
    }
    if self.sizing.was.as_ref().is_some_and(|(before, _)| *before != edge) {
      self.finish_edge(cx);
    }
    let Some(mut from) = self.edge_start(edge) else {
      return;
    };
    // Keys can come faster than frames.
    match (&mut from, self.sizing.change.as_ref().map(|change| &change.size)) {
      (
        Start::Height {
          from, ..
        },
        Some(RowSize::Height(Some(height))),
      ) => *from = *height,
      (
        Start::Widths {
          hidden,
          widths,
          ..
        },
        Some(RowSize::Shares(shares)),
      ) if shares.len() == hidden.len() => {
        let shown = shares.iter().zip(&*hidden).filter(|(_, hidden)| hidden.is_none());
        let shown: Vec<_> = shown.map(|(share, _)| *share).collect();
        let (room, whole): (f32, f32) = (widths.iter().sum(), shown.iter().sum());
        *widths = shown.iter().map(|share| share / whole * room).collect();
      }
      _ => {}
    }
    let step = if modifiers.shift { STEP.1 } else { STEP.0 };
    let change = match key {
      "down" | "right" => from.moved(edge, step),
      "end" => from.moved(edge, f32::INFINITY),
      "enter" => from.normal(edge),
      "escape" => match self.sizing.was.take() {
        Some((_, size)) => Change {
          limit: None,
          row,
          size,
        },
        None => return,
      },
      "home" => from.moved(edge, f32::NEG_INFINITY),
      "left" | "up" => from.moved(edge, -step),
      _ => return,
    };
    cx.stop_propagation();
    if key != "escape" && self.sizing.was.is_none() {
      self.sizing.was = Some((edge, self.saved_size(edge)));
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

  fn pull_edge(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
    let Some(drag) = &self.sizing.drag else {
      return;
    };
    let by = f32::from((to - drag.start).along(drag.edge.axis()));
    // A press that shakes a little is no drag.
    if self.sizing.change.is_none() && by.abs() < 2.0 {
      return;
    }
    let change = Some(drag.from.moved(drag.edge, by));
    if self.sizing.change != change {
      self.sizing.change = change;
      cx.notify();
    }
  }

  fn release_edge(&mut self, cx: &mut Context<Self>) {
    if self.sizing.drag.take().is_some() {
      self.finish_edge(cx);
      cx.notify();
    }
  }

  /// The least width of a box beside another.
  pub(super) fn least_width(&self) -> f32 {
    let least = match self.screen {
      Screen::Host(_) => NARROWEST.1,
      _ => NARROWEST.0,
    };
    least * self.width_scale()
  }

  /// The size of a row as the settings have it.
  fn saved_size(&self, edge: Edge) -> RowSize {
    let (row, panels) = (edge.row(), self.host_layout());
    let graphs = self.settings.overview();
    let (height, shares) = match self.screen {
      Screen::Host(_) => (panels.height(row), panels.shares(row)),
      _ => (graphs.height(row), graphs.shares(row)),
    };
    match edge {
      Edge::Height(..) => RowSize::Height(height.map(|height| height as f32)),
      Edge::Width(..) => RowSize::Shares(shares.unwrap_or_default()),
    }
  }

  /// Saves the size that shows, if it is a new one. The old size comes back when that fails.
  fn save_size(&mut self, cx: &mut Context<Self>) -> bool {
    self.sizing.save = None;
    let Some(change) = self.sizing.change.clone() else {
      return true;
    };
    let saved = if let Screen::Host(name) = self.screen.clone() {
      let layout = self.host_layout();
      if change.apply(layout.clone()) == layout {
        return true;
      }
      self.save_host_layout(&name, |layout| change.apply(layout))
    } else {
      let layout = self.settings.overview();
      if change.apply(layout.clone()) == *layout {
        return true;
      }
      let saved = self.monitor.update_settings(|settings| {
        let layout = change.apply(settings.overview().clone());
        settings.with_overview(layout)
      });
      saved.map(|settings| self.settings = settings)
    };
    cx.notify();
    match saved {
      Ok(()) => true,
      Err(error) => {
        self.sizing.change = None;
        self.sizing.error = Some(format!("The new size was not saved: {error}.").into());
        false
      }
    }
  }
}

/// The widths of boxes side by side: these shares of the room, with no box under the least. The others give way, and each
/// has an even part of a room that is too small.
pub fn widths(shares: &[f32], room: f32, least: f32) -> Vec<f32> {
  let whole: f32 = shares.iter().sum();
  let least = least.min(room / shares.len() as f32);
  let mut widths: Vec<_> = shares.iter().map(|share| share / whole * room).collect();
  let lack: f32 = widths.iter().map(|width| (least - width).max(0.0)).sum();
  let spare: f32 = widths.iter().map(|width| (width - least).max(0.0)).sum();
  if lack > 0.0 {
    for width in &mut widths {
      *width = least + (*width - least).max(0.0) * (1.0 - lack / spare.max(lack));
    }
  }
  widths
}

const fn cursor(edge: Edge) -> CursorStyle {
  match edge {
    Edge::Height(..) => CursorStyle::ResizeUpDown,
    Edge::Width(..) => CursorStyle::ResizeLeftRight,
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

/// The share of each box of a row, where those that show have these widths and the others keep what they had.
fn shares(widths: &[f32], hidden: &[Option<f32>]) -> Vec<f32> {
  let whole: f32 = widths.iter().sum();
  let left = 1.0 - hidden.iter().flatten().sum::<f32>();
  let mut widths = widths.iter();
  let shares = hidden.iter().map(|hidden| match hidden {
    Some(share) => *share,
    None => widths.next().map_or(0.0, |width| width / whole * left),
  });
  shares.collect()
}
