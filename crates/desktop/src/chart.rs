use std::{borrow::Cow, cell::Cell, rc::Rc};

use gpui_kit::{
  App, Bounds, ContentMask, Global, IntoElement, LineJoin, PathBuilder, PathStyle, Pixels, Point, Rgba, StrokeOptions,
  Styled, Window, canvas, fill, point, px, size,
};
use mako_config::GraphSmoothing;

/// The space between two readings, in pixels, from which a line has bends and round corners.
const CLOSE: f32 = 3.0;
/// How strong the fill under a line is, next to the line.
const FILL: f32 = 0.18;
/// The least height of a graph with more than one line inside it.
const LEAST_FULL: f32 = 200.0;
/// From an edge of the graph to the middle of the lowest or the highest line, so that neither is cut off.
const MARGIN: f32 = 2.0;
/// The most space between two lines of the grid.
const WIDEST_ROW: f32 = 120.0;
/// The normal width of a line.
const WIDTH: f32 = 2.0;

/// Whether a line that asks for a fill gets it, in every graph. On until `shade` says otherwise.
struct AreaOverlay(bool);

impl Global for AreaOverlay {}

/// The look of a graph, apart from its lines.
#[derive(Clone, Copy)]
pub struct Frame {
  pub grid: Rgba,
  /// The normal height of the graph, or its real one after [`Frame::fitted`].
  pub height: f32,
  pub rows: usize,
}

impl Frame {
  /// The same look on a graph of this height. The grid has more lines when they would be too far apart and fewer in a low
  /// graph. A graph that was not drawn yet has its normal height.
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
      ..self
    }
  }

  /// How far below the top of the graph the line of the grid for this share of the scale is.
  pub fn grid_top(self, share: f32) -> Pixels {
    px(((self.height - 1.0) * (1.0 - share)).round())
  }

  /// How far below the top of the graph the middle of a line is at this share of its height.
  pub fn top(self, share: f32) -> Pixels {
    px(self.height - MARGIN - (self.height - 2.0 * MARGIN) * share)
  }

  /// Marks a reading that stands alone, inside the graph.
  fn draw_dot(self, spot: Spot, line: &Line, bounds: Bounds<Pixels>, window: &mut Window) {
    let side = px(line.width + 1.0);
    let corner = self.place(spot, bounds) - point(side / 2.0, side / 2.0);
    window.paint_quad(fill(Bounds::new(corner, size(side, side)), line.color));
  }

  /// Fills the room between a line and the foot of the graph.
  fn draw_fill(self, part: &[Spot], line: &Line, bounds: Bounds<Pixels>, window: &mut Window) {
    let mut path = PathBuilder::fill();
    self.trace(&mut path, part, line, bounds);
    for spot in [part[part.len() - 1], part[0]] {
      path.line_to(point(self.place(spot, bounds).x, bounds.bottom()));
    }
    path.close();
    if let Ok(path) = path.build() {
      let color = Rgba {
        a: line.color.a * FILL,
        ..line.color
      };
      window.paint_path(path, color);
    }
  }

  fn draw_grid(self, bounds: Bounds<Pixels>, window: &mut Window) {
    for step in 0..=self.rows {
      let y = bounds.top() + self.grid_top(step as f32 / self.rows as f32);
      let line = Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.0)));
      window.paint_quad(fill(line, self.grid));
    }
  }

  fn draw_line(self, part: &[Spot], line: &Line, bounds: Bounds<Pixels>, window: &mut Window) {
    // Nobody can see a round corner where the readings are this close, and it takes longer to draw. A pointed one there
    // stays so short that it ends inside the graph.
    let is_close = bounds.size.width < px(CLOSE) * part.len();
    let mut path = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
      line_join: if is_close { LineJoin::Miter } else { LineJoin::Round },
      line_width: line.width,
      miter_limit: 1.3,
      ..StrokeOptions::default()
    }));
    if line.dashed {
      path = path.dash_array(&[px(6.0), px(4.0)]);
    }
    self.trace(&mut path, part, line, bounds);
    if let Ok(path) = path.build() {
      window.paint_path(path, line.color);
    }
  }

  /// Where a point of a line is on the screen, by the middle of the line.
  fn place(self, spot: Spot, bounds: Bounds<Pixels>) -> Point<Pixels> {
    point(
      bounds.left() + bounds.size.width * spot.0,
      bounds.top() + self.top(spot.1),
    )
  }

  /// Takes a path along a line.
  fn trace(self, path: &mut PathBuilder, part: &[Spot], line: &Line, bounds: Bounds<Pixels>) {
    path.move_to(self.place(part[0], bounds));
    for (index, pair) in part.windows(2).enumerate() {
      let to = self.place(pair[1], bounds);
      // Nobody can see so short a bend, and straight pieces draw faster.
      if line.bends && bounds.size.width * (pair[1].0 - pair[0].0) > px(CLOSE) {
        let [first, second] = handles(part, index).map(|spot| self.place(spot, bounds));
        path.cubic_bezier_to(to, first, second);
      } else {
        path.line_to(to);
      }
    }
  }
}

/// One line of a chart. Each part of the line stands on its own, with a gap between.
#[derive(Clone)]
pub struct Line {
  /// Whether the line bends through its points. Otherwise it has straight pieces.
  bends: bool,
  color: Rgba,
  dashed: bool,
  has_fill: bool,
  parts: Vec<Vec<Spot>>,
  width: f32,
}

impl Line {
  /// Missing replies break the line, even when two measurements are close together.
  pub fn latency(
    values: &[(i64, Option<f64>)],
    span: (i64, i64),
    top: f64,
    gap: i64,
    color: Rgba,
    smoothing: GraphSmoothing,
    live: bool,
  ) -> Self {
    let mut parts: Vec<_> = values
      .split(|(_, value)| value.is_none())
      .filter(|run| !run.is_empty())
      .flat_map(|run| Self::new(run.iter().copied(), span, top, gap, color, smoothing).parts)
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
      bends: smoothing != GraphSmoothing::Off,
      color,
      dashed: false,
      has_fill: false,
      parts,
      width: WIDTH,
    };
    if live && values.last().is_some_and(|(_, value)| value.is_some()) {
      line.live()
    } else {
      line
    }
  }

  /// Smooths readings and places them between two times. A pause longer than `gap` breaks the line.
  pub fn new(
    values: impl Iterator<Item = (i64, Option<f64>)>,
    (from, to): (i64, i64),
    top: f64,
    gap: i64,
    color: Rgba,
    smoothing: GraphSmoothing,
  ) -> Self {
    let mut parts: Vec<Vec<(i64, f64)>> = Vec::new();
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
        part.push((at, value));
      }
    }
    let parts = parts.into_iter().map(|mut part| {
      smooth(&mut part, smoothing.passes());
      let spots = part.into_iter().map(|(at, value)| spot(at, value, (from, to), top));
      spots.collect()
    });
    Self {
      bends: smoothing != GraphSmoothing::Off,
      color,
      dashed: false,
      has_fill: false,
      parts: parts.collect(),
      width: WIDTH,
    }
  }

  /// The point of the drawn line at this time, or the end nearest to it. It stays inside the span.
  pub fn at(&self, at: i64, span: (i64, i64)) -> Option<Spot> {
    let x = spot(at, 0.0, span, 1.0).0.clamp(0.0, 1.0);
    let away = |part: &&Vec<Spot>| (part[0].0 - x).max(x - part[part.len() - 1].0).max(0.0);
    let part = self.parts.iter().min_by(|a, b| away(a).total_cmp(&away(b)))?;
    let next = part.partition_point(|spot| spot.0 < x);
    if next == 0 || next == part.len() {
      return Some(part[next.min(part.len() - 1)]);
    }
    let (from, to) = (part[next - 1], part[next]);
    let t = (x - from.0) / (to.0 - from.0);
    let y = if self.bends {
      let [first, second] = handles(part, next - 1);
      let back = 1.0 - t;
      back.powi(3) * from.1 + 3.0 * back * t * (back * first.1 + t * second.1) + t.powi(3) * to.1
    } else {
      from.1 + (to.1 - from.1) * t
    };
    Some((x, y))
  }

  pub fn dashed(mut self) -> Self {
    self.dashed = true;
    self
  }

  /// Makes the line and its fill weaker, down to this share of their strength.
  pub fn faded(mut self, strength: f32) -> Self {
    self.color.a *= strength;
    self
  }

  /// Asks for a fill between the line and the foot of the graph.
  pub fn filled(mut self) -> Self {
    self.has_fill = true;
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

  /// Draws straight pieces between the smoothed readings.
  pub fn straight(mut self) -> Self {
    self.bends = false;
    self
  }

  /// Draws the line this wide. The graph has room for 4 pixels at its top and its foot.
  pub fn wide(mut self, width: f32) -> Self {
    self.width = width;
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

/// Draws lines over a grid in all the room of its parent, each over the ones before it, and records where it was drawn so
/// a pointer can be matched to a time. A screen takes `ui::graph` instead.
pub fn chart(lines: Vec<Line>, frame: Frame, area: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
  canvas(
    move |bounds, window, _| {
      // The labels and the values at the pointer were laid out for the place it had before.
      if area.replace(bounds) != bounds {
        window.request_animation_frame();
      }
    },
    move |bounds, (), window, cx| {
      let frame = frame.fitted(bounds.size.height);
      frame.draw_grid(bounds, window);
      window.with_content_mask(
        Some(ContentMask {
          bounds,
        }),
        |window| {
          let width = f32::from(bounds.size.width) * window.scale_factor();
          let parts = lines
            .iter()
            .flat_map(|line| line.parts.iter().map(move |part| (line, part)));
          let parts: Vec<_> = parts.map(|(line, part)| (line, columns(part, width))).collect();
          // Nothing else decides whether a line gets its fill.
          let has_overlay = cx.try_global::<AreaOverlay>().is_none_or(|overlay| overlay.0);
          for (line, part) in parts
            .iter()
            .filter(|(line, part)| has_overlay && line.has_fill && part.len() > 1)
          {
            frame.draw_fill(part, line, bounds, window);
          }
          for (line, part) in &parts {
            match &part[..] {
              [only] => frame.draw_dot(*only, line, bounds, window),
              part => frame.draw_line(part, line, bounds, window),
            }
          }
        },
      );
    },
  )
  .absolute()
  .size_full()
}

/// Turns the fill under the lines of every graph on or off.
pub fn shade(is_on: bool, cx: &mut App) {
  cx.set_global(AreaOverlay(is_on));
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

/// The two points that bend the piece of a line after this point, by the rule of Catmull and Rom. They stand at thirds of
/// its width, so a line never turns back where readings are far apart, and inside the graph.
fn handles(part: &[Spot], index: usize) -> [Spot; 2] {
  let (from, to) = (part[index], part[index + 1]);
  let before = part[index.saturating_sub(1)];
  let after = part[(index + 2).min(part.len() - 1)];
  let third = (to.0 - from.0) / 3.0;
  let rise = |a: Spot, b: Spot| (b.1 - a.1) / (b.0 - a.0) * third;
  [
    (from.0 + third, (from.1 + rise(before, to)).clamp(0.0, 1.0)),
    (to.0 - third, (to.1 - rise(from, after)).clamp(0.0, 1.0)),
  ]
}

/// Makes each reading the mean of itself, counted twice, and its two neighbors, this many times. At an end the reading
/// stands in for the neighbor that is missing.
fn smooth(part: &mut [(i64, f64)], passes: usize) {
  for _ in 0..passes {
    let mut before = part[0].1;
    for index in 0..part.len() {
      let now = part[index].1;
      let after = part.get(index + 1).map_or(now, |next| next.1);
      part[index].1 = (before + now * 2.0 + after) / 4.0;
      before = now;
    }
  }
}

/// Places a reading between two times and below the top of its graph.
fn spot(at: i64, value: f64, (from, to): (i64, i64), top: f64) -> Spot {
  let x = (at - from) as f64 / (to - from).max(1) as f64;
  (x as f32, (value / top).clamp(0.0, 1.0) as f32)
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
    fn it_keeps_the_full_height_of_a_moving_spike() {
      for start in 0..50 {
        let span = (start * 100, start * 100 + 120_000);
        let points: Vec<_> = (start..start + 1200)
          .map(|i| spot(i * 100, if i == 600 { 100.0 } else { 0.0 }, span, 100.0))
          .collect();
        let peak = spot(60_000, 100.0, span, 100.0);
        for width in [100.0, 200.0, 900.0] {
          let kept = columns(&points, width);
          assert!(kept.len() <= 4 * width as usize);
          assert!(kept.contains(&peak));
        }
      }
    }
  }

  mod frame {
    use super::*;

    mod fitted {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_lines_as_the_graph_grows() {
        let normal = Frame {
          grid: gpui_kit::rgb(0),
          height: 120.0,
          rows: 2,
        };
        let fitted = |height: f32| {
          let frame = normal.fitted(px(height));
          (frame.height, frame.rows)
        };
        assert_eq!(fitted(0.0), (120.0, 2));
        assert_eq!(fitted(240.0), (240.0, 2));
        assert_eq!(fitted(241.0), (241.0, 4));
        assert_eq!(fitted(1000.0), (1000.0, 16));
      }

      #[test]
      fn it_leaves_out_lines_in_a_low_graph() {
        let normal = Frame {
          grid: gpui_kit::rgb(0),
          height: 240.0,
          rows: 4,
        };
        for (height, rows) in [(240.0, 4), (200.0, 4), (199.0, 2), (120.0, 2)] {
          let frame = normal.fitted(px(height));
          assert_eq!((frame.height, frame.rows), (height, rows));
          // The highest line and the lowest one stay inside, also when they are 3 pixels wide.
          assert!(frame.top(1.0) >= px(1.5) && frame.top(0.0) <= px(height - 1.5));
        }
      }
    }
  }

  mod handles {
    use super::*;

    #[test]
    fn it_keeps_the_bend_between_its_points_and_inside_the_graph() {
      // Readings at uneven times, next to both ends of the graph.
      let part = [(0.0, 0.0), (0.5, 0.0), (0.51, 1.0), (0.9, 1.0), (1.0, 0.2)];
      for (index, pair) in part.windows(2).enumerate() {
        let [first, second] = handles(&part, index);
        assert!(pair[0].0 < first.0 && first.0 < second.0 && second.0 < pair[1].0);
        assert!([first, second].iter().all(|spot| (0.0..=1.0).contains(&spot.1)));
      }
    }
  }

  mod line {
    use super::*;

    mod at {
      use pretty_assertions::assert_eq;

      use super::*;

      fn line(smoothing: GraphSmoothing) -> Line {
        let values = [(0, 0.0), (10, 0.0), (20, 80.0), (30, 80.0), (70, 50.0)];
        let values = values.into_iter().map(|(at, value)| (at, Some(value)));
        Line::new(values, (0, 100), 100.0, 20, gpui_kit::rgb(0), smoothing)
      }

      #[test]
      fn it_follows_the_bend_or_the_straight_piece() {
        let smoothed = line(GraphSmoothing::Low);
        for (at, spot) in [0, 10, 20, 30].into_iter().zip(&smoothed.parts()[0]) {
          assert_eq!(smoothed.at(at, (0, 100)), Some(*spot));
        }
        // The heights are 0, 20, 60 and 80 after one pass.
        assert!((smoothed.at(5, (0, 100)).unwrap().1 - 0.0875).abs() < 1e-6);
        assert!((smoothed.straight().at(5, (0, 100)).unwrap().1 - 0.1).abs() < 1e-6);
        assert!((line(GraphSmoothing::Off).at(15, (0, 100)).unwrap().1 - 0.4).abs() < 1e-6);
      }

      #[test]
      fn it_takes_the_nearest_end_beside_the_line_and_none_without_one() {
        let line = line(GraphSmoothing::Off);
        assert_eq!(line.at(35, (0, 100)), Some((0.3, 0.8)));
        assert_eq!(line.at(65, (0, 100)), Some((0.7, 0.5)));
        assert_eq!(line.at(900, (0, 100)), Some((0.7, 0.5)));
        let none = Line::new([].into_iter(), (0, 1), 1.0, 1, gpui_kit::rgb(0), GraphSmoothing::Off);
        assert_eq!(none.at(0, (0, 1)), None);
      }
    }

    mod latency {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_breaks_at_each_gap_and_leaves_a_dash_for_one_reply() {
        let values = [(0, Some(10.0)), (10, None), (20, Some(20.0)), (30, None)];
        let line = Line::latency(
          &values,
          (0, 100),
          100.0,
          50,
          gpui_kit::rgb(0),
          GraphSmoothing::Medium,
          true,
        );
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
        let line = Line::new(
          values.into_iter(),
          (0, 100),
          100.0,
          20,
          gpui_kit::rgb(0),
          GraphSmoothing::Off,
        )
        .live();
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
        let line = Line::new(
          values.into_iter(),
          (0, 100),
          100.0,
          20,
          gpui_kit::rgb(0),
          GraphSmoothing::Off,
        );
        assert_eq!(line.parts(), &[vec![(0.0, 0.5), (0.1, 1.0)], vec![(0.8, 1.0)]]);
      }

      #[test]
      fn it_smooths_each_part_alone_and_before_the_top_cuts_it() {
        let values = [(0, 0.0), (10, 400.0), (50, 20.0), (60, 60.0)].map(|(at, value)| (at, Some(value)));
        let line = Line::new(
          values.into_iter(),
          (0, 100),
          100.0,
          20,
          gpui_kit::rgb(0),
          GraphSmoothing::Low,
        );
        assert_eq!(
          line.parts(),
          &[vec![(0.0, 1.0), (0.1, 1.0)], vec![(0.5, 0.3), (0.6, 0.5)]]
        );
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

  mod smooth {
    use pretty_assertions::assert_eq;

    use super::*;

    fn smoothed(values: &[f64], smoothing: GraphSmoothing) -> Vec<f64> {
      let mut part: Vec<_> = (0..).zip(values.iter().copied()).collect();
      smooth(&mut part, smoothing.passes());
      part.into_iter().map(|(_, value)| value).collect()
    }

    #[test]
    fn it_goes_over_the_readings_more_often_at_each_level() {
      let mut spike = [0.0; 31];
      spike[15] = 100.0;
      let peak = |smoothing| smoothed(&spike, smoothing)[15];
      assert_eq!(peak(GraphSmoothing::Off), 100.0);
      assert_eq!(peak(GraphSmoothing::Low), 50.0);
      // The middle one of the binomial numbers: C(8, 4) / 2^8 and C(24, 12) / 2^24.
      assert_eq!(peak(GraphSmoothing::Medium), 27.34375);
      assert!((peak(GraphSmoothing::High) - 16.118_025_779_724_12).abs() < 1e-9);
    }

    #[test]
    fn it_leaves_one_reading_alone() {
      for smoothing in [GraphSmoothing::Off, GraphSmoothing::Low, GraphSmoothing::High] {
        assert_eq!(smoothed(&[40.0], smoothing), [40.0]);
      }
    }

    #[test]
    fn it_lets_a_reading_at_an_end_stand_in_for_its_neighbor() {
      assert_eq!(smoothed(&[0.0, 80.0], GraphSmoothing::Low), [20.0, 60.0]);
      assert_eq!(
        smoothed(&[80.0, 0.0, 0.0, 40.0], GraphSmoothing::Low),
        [60.0, 20.0, 10.0, 30.0]
      );
    }
  }
}
