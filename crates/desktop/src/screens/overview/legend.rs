//! The hosts above the graphs of Overview. Those that do not fit in one row are in a list behind "+N more".

use std::{cell::Cell, collections::HashMap, rc::Rc};

use gpui_kit::{
  Anchor, Bounds, Context, Deferred, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, Length,
  MouseDownEvent, ParentElement, Pixels, Point, Role, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement,
  Styled, TestSupportExt, Window, anchored, canvas, deferred, div, prelude::FluentBuilder, px, relative,
  transparent_black,
};
use mako_config::NetworkUnits;
use mako_model::{Latency, Metric};
use mako_monitor::{HostState, Status};

use super::{GAP, Range, name};
use crate::{
  app::Mako,
  diagram::paint::shape,
  format,
  palette::Palette,
  scroll,
  ui::{
    self, button,
    icon::{SMALL, dot},
    toggled,
  },
  widget::{panel, strong},
};

/// The space between two entries.
const BETWEEN: f32 = 8.0;
/// The width of one character in the row and in the list.
const CHARACTER: f32 = 7.2;
/// The least space between a layer and the edge of the window.
const EDGE: f32 = 8.0;
/// How many characters of a name show.
const LONGEST_NAME: usize = 22;

/// Who gets the keyboard when what had it goes away.
enum Holder {
  Host(usize),
  More,
  Page,
}

pub struct Legend {
  /// Where "+N more" was drawn.
  area: Rc<Cell<Bounds<Pixels>>>,
  /// The keyboard focus of each host.
  focus: HashMap<String, FocusHandle>,
  /// What had the keyboard in the last frame.
  focused: Option<FocusHandle>,
  is_open: bool,
  more: FocusHandle,
  /// The hosts of the last frame, and how many of them were in the row.
  names: Vec<String>,
  /// The host under the pointer.
  pointed: Option<String>,
  scroll: ScrollHandle,
  shown: usize,
}

impl Legend {
  pub fn new(cx: &Context<Mako>) -> Self {
    Self {
      area: Rc::default(),
      focus: HashMap::new(),
      focused: None,
      is_open: false,
      more: stop(cx),
      names: Vec::new(),
      pointed: None,
      scroll: ScrollHandle::new(),
      shown: 0,
    }
  }

  pub fn close(&mut self) {
    self.is_open = false;
    self.pointed = None;
  }

  /// Counts the hosts in the row and in the list.
  #[cfg(test)]
  pub fn counts(&self) -> (usize, usize) {
    (self.shown, self.names.len() - self.shown)
  }

  #[cfg(test)]
  pub const fn is_open(&self) -> bool {
    self.is_open
  }
}

impl Mako {
  /// Closes the list of more hosts, and tells whether it was open.
  pub(crate) fn close_legend(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let legend = &mut self.overview.legend;
    if !legend.is_open {
      return false;
    }
    legend.close();
    let rest = legend.names.iter().skip(legend.shown);
    if rest
      .filter_map(|name| legend.focus.get(name))
      .any(|focus| focus.is_focused(window))
    {
      window.focus(&legend.more, cx);
    }
    cx.notify();
    true
  }

  /// Fills the row, and finds the keyboard a new place when what had it goes away.
  pub(super) fn follow_legend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let names: Vec<String> = self.hosts.iter().map(|host| host.host().name().clone()).collect();
    let shown = fitting(&self.legend_widths(), page_width(window), self.letter_scale());
    let count = names.len();
    let legend = &mut self.overview.legend;
    let held = legend
      .names
      .iter()
      .position(|name| legend.focus.get(name).is_some_and(|focus| focus.is_focused(window)));
    let was_listed = held.is_some_and(|at| at >= legend.shown);
    let is_on_more = legend.more.is_focused(window);
    legend.is_open &= shown < count && (was_listed || is_on_more || window.focused(cx) == legend.focused);
    let last = shown.checked_sub(1);
    let host = |at: Option<usize>| at.map_or(Holder::Page, Holder::Host);
    let holder = match held {
      Some(at) => match names.iter().position(|name| *name == legend.names[at]) {
        Some(now) if legend.is_open && was_listed || now < shown && !was_listed => None,
        Some(_) if was_listed => Some(host(last)),
        Some(_) => Some(Holder::More),
        None => {
          let place = match (was_listed, legend.is_open) {
            (false, _) => 0..shown,
            (true, true) => shown..count,
            (true, false) => 0..0,
          };
          let near = [Some(at), at.checked_sub(1)];
          Some(match near.into_iter().flatten().find(|at| place.contains(at)) {
            Some(at) => Holder::Host(at),
            None if shown < count => Holder::More,
            None => host(last),
          })
        }
      },
      None if is_on_more && shown == count => Some(host(last)),
      None => None,
    };
    let mut before = std::mem::take(&mut legend.focus);
    let focus = names
      .iter()
      .map(|name| (name.clone(), before.remove(name).unwrap_or_else(|| stop(cx))));
    legend.focus = focus.collect();
    match holder {
      Some(Holder::Host(at)) => window.focus(&legend.focus[&names[at]], cx),
      Some(Holder::More) => window.focus(&legend.more, cx),
      Some(Holder::Page) => window.focus(&self.focus, cx),
      None => {}
    }
    let focused = window.focused(cx);
    if legend.is_open && (focused != legend.focused || shown != legend.shown) {
      let mut rest = names[shown..].iter();
      if let Some(at) = rest.position(|name| legend.focus[name].is_focused(window)) {
        legend.scroll.scroll_to_item(at);
      }
    }
    let drawn = if legend.is_open { count } else { shown };
    legend.pointed.take_if(|pointed| !names[..drawn].contains(pointed));
    legend.focused = focused;
    legend.names = names;
    legend.shown = shown;
  }

  pub(super) fn legend(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
    let shown = self.overview.legend.shown;
    let widths = self.legend_widths();
    let rest = self.hosts.len() - shown;
    let taken = widths[..shown].iter().map(|width| width + BETWEEN).sum::<f32>();
    let room = page_width(window);
    let more = if rest == 0 {
      -BETWEEN
    } else {
      let least = (rest.to_string().len() + 1) as f32 * CHARACTER * self.letter_scale() + 32.0;
      more_width(rest, self.letter_scale()).min((room - taken).max(least))
    };
    let mut left = GAP + page_width(window) - taken - more;
    let entries = self.hosts[..shown].iter().zip(&widths).map(|(host, width)| {
      let entry = self.legend_entry(host, left, px(*width).into(), window, cx);
      left += width + BETWEEN;
      entry
    });
    div()
      .id("legend")
      .aria_label("Hosts in the graphs")
      .flex()
      .gap(px(BETWEEN))
      .justify_end()
      .role(Role::Group)
      .w_full()
      .children(entries)
      .when(rest > 0, |legend| {
        legend.child(self.more_hosts(&widths[shown..], more, window, cx))
      })
  }

  /// One host, whose left edge is this far from that of the window.
  fn legend_entry(
    &self,
    host: &HostState,
    left: f32,
    width: Length,
    window: &Window,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let legend = &self.overview.legend;
    let name = host.host().name().clone();
    let is_hidden = self.overview.hidden.contains(&name);
    let is_up = host.is_up();
    let (value, mut spoken) = self.legend_value(host);
    let reason = if self.legend_metric() == Metric::Latency
      && is_up
      && self.overview.hover.is_none()
      && self.overview.range == Range::Live
    {
      format::latency_reason(
        host
          .snapshot()
          .as_ref()
          .map_or(Latency::Pending, |snapshot| snapshot.latency()),
      )
    } else {
      None
    };
    if let Some(reason) = reason {
      spoken.push_str(&format!(", {reason}"));
    }
    let line = if is_hidden { "hidden" } else { "shown" };
    let has_ring = legend.focus.get(&name).is_some_and(|focus| has_ring(focus, window));
    let is_named = has_ring || legend.pointed.as_ref() == Some(&name);
    let is_cut = name.chars().count() > LONGEST_NAME;
    let short = if is_cut {
      let start: String = name.chars().take(LONGEST_NAME - 1).collect();
      format!("{start}…")
    } else {
      name.clone()
    };
    let color = if is_up {
      palette.gem(host.host().color())
    } else {
      palette.muted
    };
    let needs_name = is_cut || self.is_too_wide(&name, window);
    let pointed = name.clone();
    legend_button(
      SharedString::from(format!("legend-{name}")),
      format!("{name}, {spoken}, line {line}"),
      has_ring,
      palette,
    )
    .aria_toggled(toggled(!is_hidden))
    .flex_shrink_1()
    .justify_start()
    .min_w(px(0.0))
    .on_click({
      let name = name.clone();
      cx.listener(move |this, _, _, cx| {
        if !this.overview.hidden.remove(&name) {
          this.overview.hidden.insert(name.clone());
        }
        cx.notify();
      })
    })
    .on_hover(cx.listener(move |this, is_over: &bool, _, cx| {
      let legend = &mut this.overview.legend;
      if *is_over {
        legend.pointed = Some(pointed.clone());
      } else {
        legend.pointed.take_if(|name| *name == pointed);
      }
      cx.notify();
    }))
    .px(px(12.0))
    .w(width)
    .when(!is_up, |entry| {
      entry.bg(transparent_black()).border_color(palette.line).border_dashed()
    })
    .when(is_hidden || !is_up, |entry| entry.text_color(palette.muted))
    .child(
      div()
        .flex_none()
        .when(is_hidden, |dot| dot.opacity(0.3))
        .child(dot(SMALL, color)),
    )
    .child(
      div()
        .flex_1()
        .min_w(px(0.0))
        .truncate()
        .when(is_hidden, |name| name.line_through())
        .child(short),
    )
    .child(
      strong(div())
        .flex_none()
        .min_w(palette.text_width(self.value_room() * CHARACTER))
        .text_right()
        .child(value),
    )
    .when((needs_name || reason.is_some()) && is_named, |entry| {
      let text = match reason {
        Some(reason) if needs_name => format!("{name}. {reason}"),
        Some(reason) => reason.to_owned(),
        None => name.clone(),
      };
      entry.child(full_name(text, left, window, palette))
    })
    .test_support()
    .when_some(legend.focus.get(&name), |entry, focus| entry.track_focus(focus))
  }

  /// Whether a name needs more than the room of its entry, as one with many wide letters does.
  fn is_too_wide(&self, name: &str, window: &Window) -> bool {
    let size = self.palette.text_size(18.0).to_pixels(window.rem_size());
    let font = self.fonts.text_font(self.palette.face.custom);
    let width = shape(window.text_system(), name, font, size.into()).width;
    f32::from(width) > name.chars().count() as f32 * CHARACTER * self.letter_scale()
  }

  fn letter_scale(&self) -> f32 {
    self.text_scale * self.palette.face.width()
  }

  /// What a host says now or at the pointer, as it shows and as a screen reader says it.
  fn legend_value(&self, host: &HostState) -> (String, String) {
    let metric = self.legend_metric();
    let value = |text: String| (text.clone(), format!("{} {text}", name(metric)));
    let state = |word: &str| (word.to_owned(), word.to_owned());
    match (self.value_at_cursor(host, metric), host.status()) {
      (Some(number), _) => value(format::value(metric, number, self.settings.network_units())),
      (
        None,
        Status::CertificateChanged {
          ..
        }
        | Status::Offline(_)
        | Status::Stopped {
          ..
        },
      ) => state("offline"),
      (None, Status::Pending) => state("pending"),
      (None, Status::Restarting(_)) => state("restarting"),
      (None, Status::Connected) if host.is_slow() => state("slow"),
      (None, Status::Connected) => value("n/a".to_owned()),
    }
  }

  /// The width of the entry of each host. No value and no state changes it.
  fn legend_widths(&self) -> Vec<f32> {
    let width = |host: &HostState| {
      let name = host.host().name().chars().count().min(LONGEST_NAME);
      // The edges, the space inside them, the dot and the space around the name.
      ((name as f32 + self.value_room()) * CHARACTER * self.letter_scale()).ceil() + 58.0
    };
    self.hosts.iter().map(width).collect()
  }

  /// The button for the hosts that do not fit, and their list. The list is a layer over the whole window.
  fn more_hosts(&self, widths: &[f32], width: f32, window: &Window, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let legend = &self.overview.legend;
    let rest = &self.hosts[legend.shown..];
    let hidden = rest
      .iter()
      .filter(|host| self.overview.hidden.contains(host.host().name()))
      .count();
    let count = rest.len();
    let hosts = if count == 1 { "host" } else { "hosts" };
    let (label, spoken) = match hidden {
      0 => (format!("+{count} more"), format!("{count} more {hosts}")),
      hidden => (
        format!("+{count} more · {hidden} hidden"),
        format!("{count} more {hosts}, {hidden} hidden"),
      ),
    };
    let area = legend.area.clone();
    let more = legend_button("more-hosts", spoken, has_ring(&legend.more, window), palette)
      .aria_expanded(legend.is_open)
      .on_click(cx.listener(|this, _, _, cx| {
        let legend = &mut this.overview.legend;
        legend.is_open = !legend.is_open;
        legend.scroll.set_offset(Point::default());
        cx.notify();
      }))
      .w(px(width))
      .when(legend.is_open, |button| {
        button.bg(palette.wash).text_color(palette.accent_ink)
      })
      .child(
        if width < (count.to_string().len() + 6) as f32 * CHARACTER * self.letter_scale() + 32.0 {
          format!("+{count}")
        } else if width < more_width(count, self.letter_scale()) {
          format!("+{count} more")
        } else {
          label
        },
      )
      .child(
        canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| ())
          .absolute()
          .size_full(),
      )
      .test_support()
      .track_focus(&legend.more);
    div().flex_none().relative().child(more).when(legend.is_open, |anchor| {
      anchor.child(self.more_hosts_list(rest, widths, window, cx))
    })
  }

  fn more_hosts_list(&self, rest: &[HostState], widths: &[f32], window: &Window, cx: &Context<Self>) -> Div {
    let (legend, palette) = (&self.overview.legend, &self.palette);
    let height = f32::from(window.viewport_size().height);
    // The edges, the space inside them and the room of the scroll bar.
    let widest = widths.iter().copied().fold(0.0, f32::max) + 36.0;
    let width = widest.max(300.0).min(page_width(window));
    let left = GAP + page_width(window) - width + 10.0;
    let entries = rest.iter().map(|host| {
      let entry = self.legend_entry(host, left, relative(1.0).into(), window, cx);
      div().flex_none().mr(px(4.0)).py(px(3.0)).child(entry)
    });
    let entries = div()
      .id("more-hosts-scroll")
      .flex()
      .flex_col()
      .pl(px(8.0))
      .py(px(5.0))
      .children(entries);
    let list = panel(palette)
      .id("more-hosts-list")
      .aria_label("More hosts")
      .max_h(px((height - 2.0 * EDGE).min(320.0)))
      .occlude()
      .border_1()
      .border_color(palette.line)
      .rounded_none()
      .shadow(ui::shadow::soft(palette.shadow))
      .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
        // A press on the button closes the list by itself.
        if !this.overview.legend.area.get().contains(&event.position) {
          this.overview.legend.close();
          cx.notify();
        }
      }))
      .role(Role::Group)
      .w(px(width))
      .child(scroll::upright("more-hosts-bar", entries, &legend.scroll))
      .test_support();
    div()
      .absolute()
      .right_0()
      .top(px(50.0 - EDGE))
      .child(layer(Anchor::TopRight, 1, div().py(px(EDGE)).child(list)))
  }

  /// How many characters the value of a host has room for.
  fn value_room(&self) -> f32 {
    match self.settings.network_units() {
      NetworkUnits::Bits => 12.0,
      NetworkUnits::Bytes => 10.0,
    }
  }
}

/// How many hosts fit in a row of this width, next to the button for the rest. The first one always shows.
fn fitting(widths: &[f32], room: f32, scale: f32) -> usize {
  let taken = |count: usize| widths[..count].iter().map(|width| width + BETWEEN).sum::<f32>();
  let count = widths.len();
  if taken(count) - BETWEEN <= room {
    return count;
  }
  (1..count)
    .rev()
    .find(|shown| taken(*shown) + more_width(count - shown, scale) <= room)
    .unwrap_or(1)
}

/// The whole name of a host, above an entry whose left edge is this far from that of the window.
fn full_name(name: String, left: f32, window: &Window, palette: &Palette) -> Div {
  let size = window.viewport_size();
  let letters = palette.text_width(name.chars().count() as f32 * CHARACTER);
  let wide = f32::from(letters.to_pixels(window.rem_size())).ceil() + 26.0;
  let words = div()
    .id("full-name")
    .aria_label(name.clone())
    .bg(palette.panel)
    .border_2()
    .border_color(palette.line)
    .line_height(relative(1.25))
    .px(px(10.0))
    .py(px(6.0))
    .role(Role::Tooltip)
    .shadow(ui::shadow::soft(palette.shadow))
    .text_color(palette.strong)
    .text_size(palette.text_size(18.0))
    .whitespace_normal()
    .w(px(wide.min(480.0).min(f32::from(size.width) - 2.0 * EDGE)))
    .child(name)
    .test_support();
  let words = div().pb(px(6.0)).pt(px(EDGE)).px(px(EDGE)).child(words);
  // The corner is that of the entry, which has an edge of 2 pixels.
  let corner = div().absolute().top(px(-2.0));
  if left > f32::from(size.width) / 2.0 {
    corner
      .right(px(-2.0 - EDGE))
      .child(layer(Anchor::BottomRight, 2, words))
  } else {
    corner.left(px(-2.0 - EDGE)).child(layer(Anchor::BottomLeft, 2, words))
  }
}

fn has_ring(focus: &FocusHandle, window: &Window) -> bool {
  focus.is_focused(window) && window.last_input_was_keyboard()
}

/// Something that hangs from this corner over the whole window, and moves as far as it must to stay inside.
fn layer(corner: Anchor, priority: usize, content: Div) -> Deferred {
  deferred(anchored().anchor(corner).snap_to_window().child(content)).with_priority(priority)
}

fn legend_button(
  id: impl Into<ElementId>,
  spoken: impl Into<SharedString>,
  has_ring: bool,
  palette: &Palette,
) -> Stateful<Div> {
  let grid = palette.grid;
  button(id, spoken, palette)
    .active(move |style| style.bg(grid))
    .focus_visible(|style| style)
    .bg(palette.panel)
    .relative()
    .text_size(palette.text_size(18.0))
    .when(has_ring, |button| {
      let ring = div()
        .absolute()
        .border_2()
        .border_color(palette.strong)
        .rounded(ui::corner::FULL);
      button.child(ring.bottom(px(-6.0)).left(px(-6.0)).right(px(-6.0)).top(px(-6.0)))
    })
}

/// The width of the button for this many hosts. It keeps the room to say that all of them are hidden.
fn more_width(count: usize, scale: f32) -> f32 {
  let longest = format!("+{count} more · {count} hidden").chars().count();
  (longest as f32 * CHARACTER * scale).ceil() + 32.0
}

fn page_width(window: &Window) -> f32 {
  f32::from(window.viewport_size().width) - 2.0 * GAP
}

fn stop(cx: &Context<Mako>) -> FocusHandle {
  cx.focus_handle().tab_index(0).tab_stop(true)
}
