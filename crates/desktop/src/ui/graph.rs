//! The graph that fills its box, and the strip of times under it.

use std::rc::Rc;

use gpui_kit::{
  App, Bounds, Div, ElementId, InteractiveElement, ParentElement, PathBuilder, Pixels, Rgba, SharedString, Stateful,
  Styled, TextAlign, Window, canvas, div, fill, point, px, relative, rems, size,
};

use super::{corner, gap, text};
use crate::{
  chart::{Area, Frame, Line, chart},
  palette::Palette,
};

/// From a line of the grid to the value under it.
const BELOW: Pixels = px(5.0);
/// How far the edge round a letter of the scale reaches, and the circles of copies that fill it with no hole.
const EDGE: [(f32, usize); 2] = [(1.25, 6), (2.5, 12)];

/// What a graph shows beside its lines.
pub struct Look {
  /// The color behind the box, for a graph that ends at the round corners at the foot of a section.
  pub corners: Option<Rgba>,
  pub frame: Frame,
  /// Where the line at the pointer is, as a share of the width. Another graph can give it.
  pub pointer: Option<f32>,
  /// How far the lines moved to the left since they were placed, as a share of the width.
  pub slide: f32,
  /// The values of the scale to show, each with its share of the height. One at 0 has no room under its line.
  pub values: Vec<(f32, String)>,
}

/// A graph as wide as its box. The caller gives it a height. It records in `area` where it was drawn.
pub fn graph(
  id: impl Into<ElementId>,
  lines: Vec<Line>,
  look: Look,
  area: Rc<Area>,
  palette: &Palette,
) -> Stateful<Div> {
  let (panel, mark) = (
    palette.panel,
    Rgba {
      a: palette.text.a * 0.7,
      ..palette.text
    },
  );
  let chart = chart(lines, look.frame, look.slide, area);
  let over = canvas(
    |_, _, _| (),
    move |bounds, (), window, cx| {
      let frame = look.frame.fitted(bounds.size.height);
      for (share, value) in &look.values {
        let top = frame.grid_top(*share) + BELOW;
        draw_value(value, bounds.origin + point(gap::EDGE, top), panel, window, cx);
      }
      if let Some(share) = look.pointer {
        let left = (bounds.size.width * share - px(1.0)).clamp(px(0.0), bounds.size.width - px(2.0));
        let line = Bounds::new(bounds.origin + point(left, px(0.0)), size(px(2.0), bounds.size.height));
        window.paint_quad(fill(line, mark));
      }
      if let Some(behind) = look.corners {
        cover_corners(bounds, behind, window);
      }
    },
  );
  div().id(id).cursor_crosshair().relative().child(chart).child(
    div()
      .absolute()
      .inset_0()
      .text_color(palette.muted)
      .text_size(text::BADGE)
      .child(over.size_full()),
  )
}

/// The dot before a name in the box at the pointer. A line with no reading there has a dashed one.
pub fn key(color: Option<Rgba>, palette: &Palette) -> Div {
  let dot = div().flex_none().rounded(corner::FULL).size(px(10.0));
  match color {
    Some(color) => dot.bg(color),
    None => dot.border_1().border_color(palette.muted).border_dashed(),
  }
}

/// The dot on a line at the pointer, in the color of the line. The nearest one is larger. The caller puts its middle on
/// the line.
pub fn mark(color: Rgba, is_nearest: bool, palette: &Palette) -> Div {
  div()
    .absolute()
    .bg(color)
    .border_1()
    .border_color(if is_nearest { palette.strong } else { palette.panel })
    .rounded(corner::FULL)
    .size(px(if is_nearest { 14.0 } else { 10.0 }))
}

/// The time at the top of the box at the pointer, with a line under it.
pub fn moment(time: impl Into<SharedString>, palette: &Palette) -> Div {
  text::strong(div())
    .border_b_1()
    .border_color(palette.grid)
    .mb(gap::TIGHT)
    .pb(px(6.0))
    .text_color(palette.strong)
    .text_size(text::BADGE)
    .child(time.into())
}

/// The times under a graph, at even steps from its left edge to its right edge.
pub fn times(labels: Vec<String>, palette: &Palette) -> Div {
  let last = labels.len().saturating_sub(1);
  let labels = labels.into_iter().enumerate().map(|(index, label)| {
    let place = div().absolute().child(label);
    if index == 0 {
      place.left(gap::EDGE)
    } else if index == last {
      place.right(gap::EDGE)
    } else {
      let step = 1.0 / last as f32;
      let left = step * (index as f32 - 0.5);
      place.left(relative(left)).text_center().w(relative(step))
    }
  });
  div()
    .flex_none()
    .h(rems(1.0))
    .line_height(relative(1.0))
    .relative()
    .text_color(palette.muted)
    .text_size(text::BADGE)
    .whitespace_nowrap()
    .children(labels)
}

/// Draws what is behind the box over its two corners at the foot, since gpui cuts to a rectangle only.
fn cover_corners(bounds: Bounds<Pixels>, behind: Rgba, window: &mut Window) {
  let (radius, out) = (corner::SECTION, px(1.0));
  for (side, inward) in [(bounds.left(), 1.0), (bounds.right(), -1.0)] {
    // A pixel more on the outside, so that nothing shows there when the box ends inside a pixel.
    let at = |x: Pixels, y: Pixels| point(side + x * inward, bounds.bottom() + y);
    let mut path = PathBuilder::fill();
    path.move_to(at(-out, out));
    path.line_to(at(-out, -radius));
    path.line_to(at(px(0.0), -radius));
    path.arc_to(point(radius, radius), px(0.0), false, inward < 0.0, at(radius, px(0.0)));
    path.line_to(at(radius, out));
    path.close();
    if let Ok(path) = path.build() {
      window.paint_path(path, behind);
    }
  }
}

/// Draws a value of the scale with an edge round its letters. gpui has none, so copies in that color lie under it.
fn draw_value(value: &str, at: gpui_kit::Point<Pixels>, edge: Rgba, window: &mut Window, cx: &mut App) {
  let style = window.text_style();
  let size = style.font_size.to_pixels(window.rem_size());
  let value = SharedString::from(value.to_owned());
  let run = style.to_run(value.len());
  let under = gpui_kit::TextRun {
    color: edge.into(),
    ..run.clone()
  };
  let [under, value] = [under, run].map(|run| window.text_system().shape_line(value.clone(), size, &[run], None));
  let copies = EDGE.iter().flat_map(|&(away, count)| {
    (0..count).map(move |index| {
      let (y, x) = (std::f32::consts::TAU * index as f32 / count as f32).sin_cos();
      point(px(x * away), px(y * away))
    })
  });
  // A letter that the font cannot draw leaves only a gap.
  for copy in copies {
    let _ = under.paint(at + copy, size, TextAlign::Left, None, window, cx);
  }
  let _ = value.paint(at, size, TextAlign::Left, None, window, cx);
}
