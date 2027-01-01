use std::time::Instant;

use gpui_kit::{CursorStyle, Render, canvas};
use mako_config::Place;

use super::*;
use crate::ui::corner;

#[derive(Default)]
pub(super) struct Drag {
  bars: [Rc<Cell<Bounds<Pixels>>>; 6],
  boxes: [Rc<Cell<Bounds<Pixels>>>; 6],
  last: Option<(Pixels, Instant)>,
  offset: Pixels,
  pub(super) panel: Option<Panel>,
  speed: f32,
}

impl Drag {
  pub(super) fn measure(&self, panel: Panel, bar: bool) -> impl IntoElement + use<> {
    let bounds = if bar { &self.bars } else { &self.boxes }[panel as usize].clone();
    canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
      .absolute()
      .inset_0()
  }

  pub(super) fn scroll(&mut self, page: &ScrollHandle, now: Instant, window: &mut Window) {
    let pointer = window.mouse_position();
    let bounds = page.bounds();
    self.offset = px(0.);
    let Some((previous, at)) = self.last.replace((pointer.y, now)) else {
      return;
    };
    let up = pointer.y < previous || self.speed > 0.;
    let down = pointer.y > previous || self.speed < 0.;
    let from_top = f32::from(pointer.y - bounds.top());
    let from_bottom = f32::from(bounds.bottom() - pointer.y);
    let speed = if pointer.x < bounds.left() || pointer.x > bounds.right() {
      0.
    } else if up && from_top < 48. {
      900. * (1. - from_top.max(0.) / 48.)
    } else if down && from_bottom < 48. {
      -900. * (1. - from_bottom.max(0.) / 48.)
    } else {
      0.
    };
    let mut offset = page.offset();
    let end = -page.max_offset().y;
    if self.speed * speed > 0. {
      offset.y = (offset.y + px(self.speed * now.duration_since(at).as_secs_f32())).clamp(end, px(0.));
      self.offset = offset.y - page.offset().y;
      page.set_offset(offset);
    }
    self.speed = speed;
    if (speed > 0. && offset.y < px(0.)) || (speed < 0. && offset.y > end) {
      window.request_animation_frame();
    }
  }
}

struct Dragged {
  label: &'static str,
  mako: Entity<Mako>,
  panel: Panel,
}

impl Render for Dragged {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let mako = self.mako.read(cx);
    if mako.host_screen.drag.panel != Some(self.panel) || !matches!(mako.screen, Screen::Host(_)) {
      return div();
    }
    let palette = &mako.palette;
    div()
      .bg(palette.wash)
      .border_2()
      .border_color(palette.accent)
      .flex()
      .gap(px(10.0))
      .items_center()
      .font(mako.fonts.text_font(palette.face.custom))
      .px(px(14.0))
      .py(px(8.0))
      .text_color(palette.accent_ink)
      .text_size(palette.text_size(20.0))
      .cursor(CursorStyle::ClosedHand)
      .child(icon(panel_icon(self.panel), LARGE, palette.accent_ink))
      .child(self.label)
  }
}

impl Mako {
  pub(super) fn panel_handle(
    &self,
    element: Stateful<Div>,
    panel: Panel,
    label: &'static str,
    cx: &Context<Self>,
  ) -> Stateful<Div> {
    let mako = cx.entity();
    element
      .cursor(CursorStyle::OpenHand)
      .on_drag(panel, move |_, _, _, cx| {
        mako.update(cx, |this, cx| {
          this.host_screen.drag.last = None;
          this.host_screen.drag.speed = 0.;
          this.host_screen.drag.panel = Some(panel);
          this.host_screen.hover = None;
          cx.notify();
        });
        cx.new(|_| Dragged {
          label,
          mako: mako.clone(),
          panel,
        })
      })
  }

  pub(super) fn panel_places(
    &self,
    open: Panel,
    layout: &Layout<Panel>,
    visible: &[Panel],
    columns: usize,
    snapshot: &Snapshot,
    cx: &Context<Self>,
  ) -> Div {
    let screen = &self.host_screen;
    let moving = screen.drag.panel.unwrap();
    let palette = self.palette;
    let tabs = screen.tabs(open);
    let own = open == moving || tabs.contains(&moving);
    let hidden = layout
      .rows()
      .iter()
      .find(|row| row.iter().any(|tabs| tabs.contains(&open)))
      .is_some_and(|row| row.len() > visible.len());
    let name = |panel| panel_name(panel, Some(snapshot));
    let target = name(open);
    let wrapped = visible.len() > columns;
    let row = match visible {
      [a, b] => format!("{} and {}", name(*a), name(*b)),
      [a, b, c] => format!("{}, {} and {}", name(*a), name(*b), name(*c)),
      _ => target.to_owned(),
    };
    let zone = |label: &'static str, place: Place<Panel>| {
      let accepted = !(own && (tabs.len() < 2 || place == Place::Tabs)) && layout.moved(moving, open, place).is_some();
      let text = match place {
        Place::Left | Place::Right if !accepted && hidden => "Row is full. It also holds a hidden panel".into(),
        Place::Left | Place::Right if !accepted => "Row is full".into(),
        _ if !accepted => "It is here now".into(),
        Place::Above | Place::Below if wrapped => format!("{label} {row}"),
        Place::Left if wrapped || columns == 1 => format!("Right before {target}. To its left in a wide window"),
        Place::Right if wrapped || columns == 1 => format!("Right after {target}. To its right in a wide window"),
        Place::Tabs => format!("Onto {target}, as a tab"),
        _ => label.to_owned(),
      };
      div()
        .id(SharedString::from(format!("{label}: {open:?}")))
        .aria_label(text.clone())
        .flex()
        .items_center()
        .justify_center()
        .text_center()
        .whitespace_normal()
        .min_w(px(0.0))
        .border_1()
        .border_dashed()
        .rounded(corner::BOX)
        .p(px(4.))
        .text_size(palette.text_size(19.0))
        .map(|zone| {
          if accepted {
            zone
              .border_color(palette.accent)
              .bg(palette.wash)
              .text_color(palette.accent_ink)
              .drag_over::<Panel>(move |style, _, _, _| {
                style.bg(palette.wash.blend(Rgba {
                  a: 0.3,
                  ..palette.accent
                }))
              })
              .on_drop(cx.listener(move |this, tab: &Panel, _, cx| this.drop_panel(*tab, open, place, cx)))
          } else {
            zone
              .border_color(palette.line)
              .bg(palette.ground)
              .text_color(palette.muted)
          }
        })
        .child(div().min_w(px(0.)).w_full().whitespace_normal().child(text))
    };
    let mut area = screen.drag.boxes[open as usize].get();
    // The measured box still has its position from the last frame.
    area.origin.y += screen.drag.offset;
    let page = self.scroll.bounds();
    let bar = if tabs.len() > 1 {
      screen.drag.bars[open as usize].get().size.height
    } else {
      px(0.)
    };
    let top = bar.max(page.top() + px(8.) - area.top());
    let bottom = (area.bottom() - page.bottom() + px(8.)).max(px(0.));
    let places = if own && tabs.len() < 2 {
      div()
        .absolute()
        .inset_0()
        .p(px(6.))
        .child(zone("Here", Place::Tabs).size_full().test_support())
    } else {
      overview::places(zone, true)
    };
    div()
      .absolute()
      .inset_0()
      .top(bar)
      .bg(palette.panel)
      .overflow_hidden()
      .rounded_b(corner::SECTION)
      .when(bar == px(0.), |cover| cover.rounded_t(corner::SECTION))
      .child(places.top(top - bar).bottom(bottom))
  }

  pub(super) fn tab_places(&self, tab: Panel, cx: &Context<Self>) -> [impl IntoElement + use<>; 2] {
    let accent = self.palette.accent;
    [false, true].map(|after| {
      let (label, place) = if after {
        ("After", Place::After(tab))
      } else {
        ("Before", Place::Before(tab))
      };
      div()
        .id(SharedString::from(format!("{label}: {tab:?}")))
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(0.5))
        .map(|edge| if after { edge.right_0() } else { edge.left_0() })
        .drag_over::<Panel>(move |style, _, _, _| {
          let style = style.border_color(accent);
          if after {
            style.border_r(px(4.))
          } else {
            style.border_l(px(4.))
          }
        })
        .on_drop(cx.listener(move |this, moving: &Panel, _, cx| this.drop_panel(*moving, tab, place, cx)))
        .test_support()
    })
  }

  /// Changes and saves the rows of a host, and shows them.
  pub(in crate::screens) fn save_host_layout(
    &mut self,
    name: &str,
    change: impl FnOnce(Layout<Panel>) -> Layout<Panel>,
  ) -> Result<(), mako_monitor::Error> {
    // Nobody is left to save it for when the host is gone.
    if !self.monitor.settings().hosts().iter().any(|host| host.name() == name) {
      return Ok(());
    }
    let first = self.first_host_layout();
    let is_first = self.host_screen.layout.is_none();
    let shown = &self.host_screen.panels;
    self.monitor.change_layout(name, shown, |layout| {
      let layout = layout.clone();
      let next = change(if is_first { layout.with_halves(shown) } else { layout });
      (next != first).then_some(next)
    })?;
    self.read_host_layout(name);
    Ok(())
  }

  fn drop_panel(&mut self, moving: Panel, onto: Panel, place: Place<Panel>, cx: &mut Context<Self>) {
    let Screen::Host(name) = self.screen.clone() else {
      return;
    };
    self.finish_edge(cx);
    let screen = &mut self.host_screen;
    if screen.drag.panel.take() != Some(moving)
      || self.docs.is_open
      || !screen.panels.contains(&moving)
      || !screen.panels.contains(&onto)
    {
      return;
    }
    // A refused move on a changed layout must never clear the saved rows.
    let result = self.monitor.change_layout(&name, &screen.panels, |layout| {
      Some(layout.moved(moving, onto, place).unwrap_or_else(|| layout.clone()))
    });
    match result {
      Ok(()) => {
        self.read_host_layout(&name);
        self.host_screen.open(moving);
      }
      Err(error) => self.error = Some(format!("The settings were not saved: {error}").into()),
    }
    cx.notify();
  }

  fn read_host_layout(&mut self, name: &str) {
    let settings = self.monitor.settings();
    let host = settings.hosts().iter().find(|host| host.name() == name);
    self.host_screen.layout = host.and_then(|host| host.layout().clone());
  }
}
