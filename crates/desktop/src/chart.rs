use std::{borrow::Cow, cell::Cell, rc::Rc};

use gpui_kit::{
  Bounds, ContentMask, IntoElement, PathBuilder, Pixels, Point, Rgba, Styled, Window, canvas, fill, point, px, size,
};
use mako_config::GraphStyle;

/// The length of a dash of a 16-bit line, and of the space after it.
const DASH: f32 = 6.0;
/// The width of a 16-bit line.
const PEN: f32 = 3.0;

/// The least height of a graph with more than one line inside it.
const LEAST_FULL: f32 = 200.0;
/// The most space between two lines of the grid.
const WIDEST_ROW: f32 = 120.0;

/// The look of a graph, apart from its lines.
#[derive(Clone, Copy)]
pub struct Frame {
  pub grid: Rgba,
  /// The normal height of the graph, or its real one after [`Frame::fitted`].
  pub height: f32,
  pub rows: usize,
  /// How many heights a line can have in 16-bit.
  pub steps: f32,
  pub style: GraphStyle,
}

impl Frame {
  /// The same look on a graph of this height. A step of a 16-bit line keeps its size, and the grid has more lines when
  /// they would be too far apart and fewer in a low graph. A graph that was not drawn yet has its normal height.
  pub fn fitted(self, height: Pixels) -> Self {
    let height = if height > px(0.0) {
      f32::from(height)
    } else {
      self.height
    };
    let mut rows = if height < LEAST_FULL {
      self.rows.min(2)
    } else {
      self.rows
    };
    while height / rows as f32 > WIDEST_ROW {
      rows *= 2;
    }
    Self {
      height,
      rows,
      steps: (self.steps * height / self.height).round(),
      ..self
    }
  }

  /// How far below the top of the graph the middle of a line is at this share of its height.
  pub fn top(self, share: f32) -> Pixels {
    let (share, edge) = match self.style {
      GraphStyle::SixteenBit => ((share * self.steps).round() / self.steps, PEN / 2.0),
      GraphStyle::Smooth => (share, 1.0),
    };
    px(self.height - edge - (self.height - PEN) * share)
  }

  fn draw_grid(self, bounds: Bounds<Pixels>, window: &mut Window) {
    let row = (bounds.size.height - px(1.0)) / self.rows as f32;
    for index in 0..self.rows {
      let y = bounds.top() + (row * index as f32).round();
      let mut x = bounds.left();
      while x < bounds.right() {
        let width = px(2.0).min(bounds.right() - x);
        window.paint_quad(fill(Bounds::new(point(x, y), size(width, px(2.0))), self.grid));
        x += px(8.0);
      }
    }
    let bottom = point(bounds.left(), bounds.bottom() - px(1.0));
    window.paint_quad(fill(Bounds::new(bottom, size(bounds.size.width, px(1.0))), self.grid));
  }

  fn draw_smooth(self, part: &[Spot], line: &Line, bounds: Bounds<Pixels>, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(2.0));
    if line.dashed {
      path = path.dash_array(&[px(6.0), px(4.0)]);
    }
    for (index, spot) in part.iter().enumerate() {
      let spot = self.place(*spot, bounds);
      if index == 0 {
        path.move_to(spot);
      } else {
        path.line_to(spot);
      }
    }
    if let Ok(path) = path.build() {
      window.paint_path(path, line.color);
    }
  }

  /// Draws a line of level and upright runs with a square pen, on whole pixels of the screen.
  fn draw_steps(self, corners: &[Spot], line: &Line, bounds: Bounds<Pixels>, window: &mut Window) {
    let scale = window.scale_factor();
    let whole = |at: Pixels| px((f32::from(at) * scale).round() / scale);
    let half = px(PEN / 2.0);
    let mut stamp = |from: Point<Pixels>, to: Point<Pixels>| {
      let (low, high) = (from.min(&to), from.max(&to));
      let corner = point(whole(low.x - half), whole(low.y - half));
      let run = size(high.x - low.x + px(PEN), high.y - low.y + px(PEN));
      let run = size(whole(run.width), whole(run.height));
      window.paint_quad(fill(Bounds::new(corner, run), line.color));
    };
    if let [only] = corners {
      let spot = self.place(*only, bounds);
      let inside = spot.y.clamp(bounds.top() + half, bounds.bottom() - half);
      stamp(point(spot.x, inside), point(spot.x, inside));
      return;
    }
    // How far the pen is into a dash and the space after it.
    let mut walked = 0.0;
    for pair in corners.windows(2) {
      let (from, to) = (self.place(pair[0], bounds), self.place(pair[1], bounds));
      let length = f32::from((to.x - from.x).abs() + (to.y - from.y).abs());
      if !line.dashed {
        stamp(from, to);
        continue;
      }
      for (start, end) in dashes(walked, length) {
        let along = |at: f32| from + (to - from) * (at / length);
        stamp(along(start), along(end));
      }
      walked += length;
    }
  }

  /// Where a point of a line is on the screen, by the middle of the line.
  fn place(self, spot: Spot, bounds: Bounds<Pixels>) -> Point<Pixels> {
    point(
      bounds.left() + bounds.size.width * spot.0,
      bounds.top() + self.top(spot.1),
    )
  }
}

/// One line of a chart. Each part of the line stands on its own, with a gap between.
#[derive(Clone)]
pub struct Line {
  color: Rgba,
  dashed: bool,
  parts: Vec<Vec<Spot>>,
}

impl Line {
  /// Missing replies break the line, even when two measurements are close together.
  pub fn latency(values: &[(i64, Option<f64>)], span: (i64, i64), top: f64, gap: i64, color: Rgba, live: bool) -> Self {
    let mut parts: Vec<_> = values
      .split(|(_, value)| value.is_none())
      .filter(|run| !run.is_empty())
      .flat_map(|run| Self::new(run.iter().copied(), span, top, gap, color).parts)
      .collect();
    let step = values
      .windows(2)
      .map(|pair| pair[1].0 - pair[0].0)
      .filter(|step| *step > 0)
      .min()
      .unwrap_or(1000)
      .min(gap);
    let half = 0.5 * step as f32 / (span.1 - span.0).max(1) as f32;
    for part in &mut parts {
      if let [(x, y)] = part[..] {
        part[0] = (x - half, y);
        part.push((x + half, y));
      }
    }
    let line = Self {
      color,
      dashed: false,
      parts,
    };
    if live && values.last().is_some_and(|(_, value)| value.is_some()) {
      line.live()
    } else {
      line
    }
  }

  /// Places readings between two times. A pause longer than `gap` breaks the line.
  pub fn new(
    values: impl Iterator<Item = (i64, Option<f64>)>,
    (from, to): (i64, i64),
    top: f64,
    gap: i64,
    color: Rgba,
  ) -> Self {
    let mut parts: Vec<Vec<Spot>> = Vec::new();
    let mut before = None;
    for (at, value) in values {
      let Some(value) = value.filter(|_| (from - gap..=to + gap).contains(&at)) else {
        continue;
      };
      if before.is_none_or(|before| at - before > gap) {
        parts.push(Vec::new());
      }
      before = Some(at);
      if let Some(part) = parts.last_mut() {
        part.push(spot(at, value, (from, to), top));
      }
    }
    Self {
      color,
      dashed: false,
      parts,
    }
  }

  pub fn dashed(mut self) -> Self {
    self.dashed = true;
    self
  }

  /// Carry the last live value to now without filling a gap in history.
  pub fn live(mut self) -> Self {
    if let Some(part) = self.parts.last_mut()
      && let Some(&(x, y)) = part.last()
      && (0.0..1.0).contains(&x)
    {
      part.push((1.0, y));
    }
    self
  }

  #[cfg(test)]
  pub fn parts(&self) -> &[Vec<Spot>] {
    &self.parts
  }
}

/// An automatic scale grows at once. A smaller value must last five seconds.
#[derive(Default)]
pub struct Scale {
  lower_since: Cell<Option<i64>>,
  top: Cell<f64>,
}

impl Scale {
  pub fn fit(&self, at: i64, needed: f64) -> f64 {
    if needed < self.top.get() {
      let since = self.lower_since.get().unwrap_or(at);
      if at - since < 5000 {
        self.lower_since.set(Some(since));
        return self.top.get();
      }
    }
    self.lower_since.set(None);
    self.top.set(needed);
    needed
  }
}

/// A point of a line, as shares of the width of its graph from the left and of its height from the bottom.
pub type Spot = (f32, f32);

/// Draws lines over a grid in all the room of its parent, and records where it was drawn so a pointer can be matched to
/// a time.
pub fn chart(lines: Vec<Line>, frame: Frame, area: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
  canvas(
    move |bounds, window, _| {
      // The labels and the values at the pointer were laid out for the place it had before.
      if area.replace(bounds) != bounds {
        window.request_animation_frame();
      }
    },
    move |bounds, (), window, _| {
      let frame = frame.fitted(bounds.size.height);
      frame.draw_grid(bounds, window);
      window.with_content_mask(
        Some(ContentMask {
          bounds,
        }),
        |window| {
          let width = f32::from(bounds.size.width) * window.scale_factor();
          for line in &lines {
            for part in &line.parts {
              let points = columns(part, width);
              match (&points[..], frame.style) {
                ([only], _) => frame.draw_steps(&[*only], line, bounds, window),
                (part, GraphStyle::SixteenBit) => frame.draw_steps(&stairs(part), line, bounds, window),
                (part, GraphStyle::Smooth) => frame.draw_smooth(part, line, bounds, window),
              }
            }
          }
        },
      );
    },
  )
  .absolute()
  .size_full()
}

/// Places a reading between two times and below the top of its graph.
pub fn spot(at: i64, value: f64, (from, to): (i64, i64), top: f64) -> Spot {
  let x = (at - from) as f64 / (to - from).max(1) as f64;
  (x as f32, (value / top).clamp(0.0, 1.0) as f32)
}

/// Keep the ends and both extremes of each pixel in time order. Only the drawing drops points.
fn columns(part: &[Spot], width: f32) -> Cow<'_, [Spot]> {
  if width <= 0.0 || part.len() <= width as usize {
    return Cow::Borrowed(part);
  }
  let pixel = |spot: &Spot| (spot.0 * width).floor();
  let mut points = Vec::with_capacity(part.len());
  for group in part.chunk_by(|a, b| pixel(a) == pixel(b)) {
    let (mut low, mut high) = (0, 0);
    for (index, point) in group.iter().enumerate().skip(1) {
      if point.1 < group[low].1 {
        low = index;
      }
      if point.1 > group[high].1 {
        high = index;
      }
    }
    points.push(group[0]);
    let last = group.len() - 1;
    for index in [low.min(high), low.max(high)] {
      if index > 0 && index < last {
        points.push(group[index]);
      }
    }
    if last > 0 {
      points.push(group[last]);
    }
  }
  Cow::Owned(points)
}

/// The parts of a run that a dashed 16-bit line draws, when the line is already this long.
fn dashes(walked: f32, length: f32) -> Vec<(f32, f32)> {
  let mut parts = Vec::new();
  let mut start = -(walked % (DASH * 2.0));
  while start < length {
    // The square pen adds half its width at both ends.
    let (from, to) = (start.max(0.0), (start + DASH - PEN).min(length));
    if from <= to {
      parts.push((from, to));
    }
    start += DASH * 2.0;
  }
  parts
}

/// Holds each value until the next reading, then goes straight up or down to it.
fn stairs(part: &[Spot]) -> Vec<Spot> {
  let held = part.windows(2).flat_map(|pair| [pair[0], (pair[1].0, pair[0].1)]);
  held.chain(part.last().copied()).collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  mod columns {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_both_extremes_in_order_between_the_ends() {
      let part = [(0.0, 0.3), (0.1, 1.0), (0.2, 0.4), (0.3, 0.0), (0.4, 0.5)];
      assert_eq!(&*columns(&part, 1.0), &[part[0], part[1], part[3], part[4]]);
      for width in [0.0, 6.0, 12.0] {
        assert!(matches!(columns(&part, width), Cow::Borrowed(_)));
      }
    }

    #[test]
    fn it_keeps_the_full_height_of_a_moving_spike_in_both_styles() {
      for start in 0..50 {
        let span = (start * 100, start * 100 + 120_000);
        let points: Vec<_> = (start..start + 1200)
          .map(|i| spot(i * 100, if i == 600 { 100.0 } else { 0.0 }, span, 100.0))
          .collect();
        let peak = spot(60_000, 100.0, span, 100.0);
        for width in [100.0, 200.0, 900.0] {
          let smooth = columns(&points, width);
          assert!(smooth.len() <= 4 * width as usize);
          assert!(smooth.contains(&peak));
          assert!(stairs(&smooth).contains(&peak));
        }
      }
    }
  }

  mod dashes {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_goes_on_with_the_dash_where_the_last_run_ended() {
      assert_eq!(dashes(0.0, 20.0), [(0.0, 3.0), (12.0, 15.0)]);
      assert_eq!(dashes(8.0, 10.0), [(4.0, 7.0)]);
      assert_eq!(dashes(14.0, 2.0), [(0.0, 1.0)]);
    }
  }

  mod frame {
    use super::*;

    mod fitted {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_lines_and_steps_as_the_graph_grows() {
        let normal = Frame {
          grid: gpui_kit::rgb(0),
          height: 120.0,
          rows: 2,
          steps: 39.0,
          style: GraphStyle::SixteenBit,
        };
        let fitted = |height: f32| {
          let frame = normal.fitted(px(height));
          (frame.height, frame.rows, frame.steps)
        };
        assert_eq!(fitted(0.0), (120.0, 2, 39.0));
        assert_eq!(fitted(240.0), (240.0, 2, 78.0));
        assert_eq!(fitted(241.0), (241.0, 4, 78.0));
        assert_eq!(fitted(1000.0), (1000.0, 16, 325.0));
      }

      #[test]
      fn it_leaves_out_lines_and_steps_in_a_low_graph() {
        let normal = Frame {
          grid: gpui_kit::rgb(0),
          height: 240.0,
          rows: 4,
          steps: 70.0,
          style: GraphStyle::SixteenBit,
        };
        for (height, rows, steps) in [(240.0, 4, 70.0), (200.0, 4, 58.0), (199.0, 2, 58.0), (120.0, 2, 35.0)] {
          let frame = normal.fitted(px(height));
          assert_eq!((frame.height, frame.rows, frame.steps), (height, rows, steps));
          // The highest line and the lowest one stay inside.
          assert!(frame.top(1.0) >= px(1.0) && frame.top(0.0) <= px(height - 1.0));
        }
      }
    }
  }

  mod line {
    use super::*;

    mod latency {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_breaks_at_each_gap_and_leaves_a_dash_for_one_reply() {
        let values = [(0, Some(10.0)), (10, None), (20, Some(20.0)), (30, None)];
        let line = Line::latency(&values, (0, 100), 100.0, 50, gpui_kit::rgb(0), true);
        assert_eq!(line.parts().len(), 2);
        assert_eq!(line.parts()[1], [(0.15, 0.2), (0.25, 0.2)]);
      }
    }

    mod live {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_holds_only_the_last_reading_to_the_edge() {
        let values = [(10, Some(10.0)), (90, Some(30.0))];
        let line = Line::new(values.into_iter(), (0, 100), 100.0, 20, gpui_kit::rgb(0)).live();
        assert_eq!(line.parts(), &[vec![(0.1, 0.1)], vec![(0.9, 0.3), (1.0, 0.3)]]);
      }
    }

    mod new {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_breaks_where_readings_stop_and_leaves_out_missing_values() {
        let values = [
          (0, Some(50.0)),
          (10, Some(100.0)),
          (15, None),
          (80, Some(400.0)),
          (900, Some(1.0)),
        ];
        let line = Line::new(values.into_iter(), (0, 100), 100.0, 20, gpui_kit::rgb(0));
        assert_eq!(line.parts(), &[vec![(0.0, 0.5), (0.1, 1.0)], vec![(0.8, 1.0)]]);
      }
    }
  }

  mod scale {
    use super::*;

    mod fit {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_waits_for_five_seconds_of_lower_values() {
        let scale = Scale::default();
        for (at, need, top) in [
          (0, 2., 2.),
          (1, 1., 2.),
          (3000, 3., 3.),
          (3100, 1., 3.),
          (8099, 2., 3.),
          (8100, 1., 1.),
        ] {
          assert_eq!(scale.fit(at, need), top);
        }
      }
    }
  }

  mod stairs {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_holds_a_value_until_the_next_reading() {
      let part = [(0.0, 0.5), (0.25, 1.0), (0.5, 1.0), (1.0, 0.0)];
      let corners = [
        (0.0, 0.5),
        (0.25, 0.5),
        (0.25, 1.0),
        (0.5, 1.0),
        (0.5, 1.0),
        (1.0, 1.0),
        (1.0, 0.0),
      ];
      assert_eq!(stairs(&part), corners);
    }

    #[test]
    fn it_keeps_a_gap_and_a_reading_that_stands_alone() {
      let values = [(0, Some(50.0)), (10, Some(100.0)), (80, Some(25.0))];
      let line = Line::new(values.into_iter(), (0, 100), 100.0, 20, gpui_kit::rgb(0));
      let parts = line.parts().iter().map(|part| stairs(part)).collect::<Vec<_>>();
      assert_eq!(parts, [vec![(0.0, 0.5), (0.1, 0.5), (0.1, 1.0)], vec![(0.8, 0.25)]]);
    }
  }
}
