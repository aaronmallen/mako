use std::{cell::Cell, rc::Rc};

use gpui_kit::{Bounds, IntoElement, PathBuilder, Pixels, Rgba, Styled, canvas, fill, point, px, size};

/// One line of a chart, as points between 0 and 1. Each part of the line stands on its own, with a gap between.
#[derive(Clone)]
pub struct Line {
  color: Rgba,
  dashed: bool,
  parts: Vec<Vec<(f32, f32)>>,
}

impl Line {
  /// Places readings between two times. A pause longer than `gap` breaks the line.
  pub fn new(
    values: impl Iterator<Item = (i64, Option<f64>)>,
    (from, to): (i64, i64),
    top: f64,
    gap: i64,
    color: Rgba,
  ) -> Self {
    let mut parts: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut before = None;
    let span = (to - from).max(1) as f64;
    for (at, value) in values {
      let Some(value) = value.filter(|_| (from - gap..=to + gap).contains(&at)) else {
        continue;
      };
      if before.is_none_or(|before| at - before > gap) {
        parts.push(Vec::new());
      }
      before = Some(at);
      if let Some(part) = parts.last_mut() {
        let x = (at - from) as f64 / span;
        part.push((x as f32, (value / top).clamp(0.0, 1.0) as f32));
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

  #[cfg(test)]
  pub fn parts(&self) -> &[Vec<(f32, f32)>] {
    &self.parts
  }
}

/// Draws lines over a grid with this many rows, and records where it was drawn so a pointer can be matched to a time.
pub fn chart(
  lines: Vec<Line>,
  rows: usize,
  height: f32,
  grid: Rgba,
  area: Rc<Cell<Bounds<Pixels>>>,
) -> impl IntoElement {
  canvas(
    move |bounds, _, _| area.set(bounds),
    move |bounds, (), window, _| {
      let row = (bounds.size.height - px(1.0)) / rows as f32;
      for index in 0..=rows {
        let y = bounds.top() + row * index as f32;
        if index == rows {
          window.paint_quad(fill(
            Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.0))),
            grid,
          ));
          continue;
        }
        let mut x = bounds.left();
        while x < bounds.right() {
          let width = px(4.0).min(bounds.right() - x);
          window.paint_quad(fill(Bounds::new(point(x, y), size(width, px(1.0))), grid));
          x += px(10.0);
        }
      }
      window.with_content_mask(
        Some(gpui_kit::ContentMask {
          bounds,
        }),
        |window| {
          for line in &lines {
            for part in &line.parts {
              let place = |(x, y): (f32, f32)| {
                point(
                  bounds.left() + bounds.size.width * x,
                  bounds.bottom() - px(1.0) - (bounds.size.height - px(3.0)) * y,
                )
              };
              if let [only] = part[..] {
                let dot = Bounds::centered_at(place(only), size(px(3.0), px(3.0)));
                window.paint_quad(fill(dot, line.color));
                continue;
              }
              let mut path = PathBuilder::stroke(px(2.0));
              if line.dashed {
                path = path.dash_array(&[px(6.0), px(4.0)]);
              }
              for (index, spot) in part.iter().enumerate() {
                if index == 0 {
                  path.move_to(place(*spot));
                } else {
                  path.line_to(place(*spot));
                }
              }
              if let Ok(path) = path.build() {
                window.paint_path(path, line.color);
              }
            }
          }
        },
      );
    },
  )
  .h(px(height))
  .w_full()
}

#[cfg(test)]
mod tests {
  use super::*;

  mod line {
    use super::*;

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
}
