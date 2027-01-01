use gpui_kit::{
  AnyElement, Bounds, Div, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Rgba, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, anchored, deferred, div, prelude::FluentBuilder, px, relative,
};
use mako_monitor::LIVE_WINDOW_MS;

use crate::{
  app::Mako,
  chart::{Frame, Spot},
  ui,
  widget::strong,
};

/// The space between the line at the pointer and the box.
const AWAY: f32 = 14.0;
/// The least room beside that line that a box needs before it goes to the other side.
const ROOM: f32 = 200.0;
const WIDEST: f32 = 280.0;

/// The value of one line at the moment the pointer marks.
#[derive(Clone)]
pub struct Mark {
  pub color: Rgba,
  pub name: SharedString,
  pub spot: Option<Spot>,
  pub text: String,
  pub value: f64,
}

/// Where the pointer is on a graph, as shares of its width and height from the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
  pub x: f32,
  pub y: f32,
}

impl Pointer {
  /// Finds the place in a graph that was drawn here, if one was.
  pub fn over(area: Bounds<Pixels>, position: Point<Pixels>) -> Option<Self> {
    if area.size.width <= px(0.0) || area.size.height <= px(0.0) {
      return None;
    }
    Some(Self {
      x: ((position.x - area.left()) / area.size.width).clamp(0.0, 1.0),
      y: ((position.y - area.top()) / area.size.height).clamp(0.0, 1.0),
    })
  }
}

/// Moving the pointer takes a new reading at once. A still pointer updates at most four times a second,
/// while the dots stay on lines that move.
#[derive(Default)]
pub struct Values(std::cell::RefCell<Option<(Pointer, i64, Vec<Mark>)>>);

impl Values {
  pub fn at(&self, pointer: Pointer, now: i64, is_live: bool, read: impl FnOnce() -> Vec<Mark>) -> Vec<Mark> {
    let mut saved = self.0.borrow_mut();
    if let Some((place, at, marks)) = saved.as_ref()
      && *place == pointer
      && now - at < 250
    {
      let mut marks = marks.clone();
      if is_live {
        let moved = (now - at) as f32 / LIVE_WINDOW_MS as f32;
        for (x, _) in marks.iter_mut().filter_map(|mark| mark.spot.as_mut()) {
          *x = (*x - moved).max(0.0);
        }
      }
      return marks;
    }
    let marks = read();
    *saved = Some((pointer, now, marks.clone()));
    marks
  }
}

/// Marks a moment on a graph with a dot on each of its lines. The graph itself draws the line at the pointer. The
/// graph under the pointer gives the time, and also has a box with every value. The view is the part of the window that
/// the page scrolls in.
pub fn tip(
  pointer: Pointer,
  time: Option<String>,
  marks: Vec<Mark>,
  frame: Frame,
  area: Bounds<Pixels>,
  mako: &Mako,
) -> Div {
  let palette = &mako.palette;
  let near = time.as_ref().and_then(|_| nearest(&marks, frame, pointer));
  let dots = marks.iter().enumerate().filter_map(|(index, mark)| {
    let (x, y) = mark.spot?;
    let is_near = near == Some(index);
    let side = if is_near { 14.0 } else { 10.0 };
    Some(
      div()
        .id(if is_near {
          "tip-nearest".into()
        } else {
          SharedString::from(format!("tip-{index}"))
        })
        .absolute()
        .bg(mark.color)
        .border_1()
        .border_color(if is_near { palette.strong } else { palette.panel })
        .left(relative(x))
        .ml(px(-side / 2.0))
        .rounded(ui::corner::FULL)
        .size(px(side))
        .top(frame.top(y) - px(side / 2.0))
        .test_support(),
    )
  });
  let dots: Vec<_> = dots.collect();
  div()
    .absolute()
    .bottom_0()
    .left_0()
    .right_0()
    .top_0()
    .children(dots)
    .children(
      time
        .filter(|_| !marks.is_empty())
        .map(|time| values(pointer, time, marks, near, area, mako)),
    )
}

/// The line that is drawn nearest to the pointer.
fn nearest(marks: &[Mark], frame: Frame, pointer: Pointer) -> Option<usize> {
  let away = |y| (f32::from(frame.top(y)) - pointer.y * frame.height).abs();
  let nearest = marks
    .iter()
    .enumerate()
    .filter_map(|(index, mark)| Some((index, away(mark.spot?.1))))
    .min_by(|(_, left), (_, right)| left.total_cmp(right));
  nearest.map(|(index, _)| index)
}

/// The order of the rows in the box, highest value first.
fn order(marks: &[Mark]) -> Vec<usize> {
  let mut order: Vec<usize> = (0..marks.len()).collect();
  order.sort_by(|left, right| marks[*right].value.total_cmp(&marks[*left].value));
  order
}

/// The box with the time and the value of each line. It lies over everything else on the page.
fn values(
  pointer: Pointer,
  time: String,
  marks: Vec<Mark>,
  near: Option<usize>,
  area: Bounds<Pixels>,
  mako: &Mako,
) -> AnyElement {
  let view = mako.scroll.bounds();
  let palette = &mako.palette;
  let scale = mako.width_scale();
  let at = f32::from(area.left()) + f32::from(area.size.width) * pointer.x;
  let edge = AWAY + 8.0;
  let (left, right) = (at - edge, f32::from(view.right()) - at - edge);
  // Below the top of the graph, or of the part of it in view.
  let top = (view.top() - area.top()).max(px(0.0)) + px(8.0);
  let is_left = if left.min(right) < ROOM * scale {
    left > right
  } else {
    pointer.x > 0.5
  };
  let widest = if is_left { left } else { right }.clamp(0.0, WIDEST * scale);
  let order = order(&marks);
  let words = order.iter().map(|index| {
    let mark = &marks[*index];
    let end = if near == Some(*index) { ", nearest" } else { "" };
    format!("{} {}{end}", mark.name, mark.text)
  });
  let label = format!("{time}: {}", words.collect::<Vec<_>>().join("; "));
  let rows = order.iter().map(|index| {
    let mark = &marks[*index];
    div()
      .flex()
      .gap(px(8.0))
      .items_center()
      .mx(px(-4.0))
      .px(px(4.0))
      .py(px(1.0))
      .when(near == Some(*index), |row| {
        strong(row).bg(palette.wash).text_color(palette.strong)
      })
      .when(mark.spot.is_none(), |row| row.text_color(palette.muted))
      .child(
        div()
          .flex_none()
          .rounded(ui::corner::FULL)
          .size(px(10.0))
          .when(mark.spot.is_some(), |dot| dot.bg(mark.color))
          .when(mark.spot.is_none(), |dot| {
            dot.border_1().border_color(palette.muted).border_dashed()
          }),
      )
      .child(div().flex_1().min_w(px(0.0)).truncate().child(mark.name.clone()))
      .child(div().flex_none().child(mark.text.clone()))
  });
  let list = ui::layer::surface(palette)
    .id("graph-tip")
    .aria_label(label)
    .line_height(relative(1.25))
    .max_w(px(widest))
    .min_w(px(widest.min(150.0 * scale)))
    .px(ui::gap::ROW)
    .py(px(8.0))
    .text_color(palette.text)
    .text_size(ui::text::HINT)
    .whitespace_nowrap()
    .child(
      strong(div())
        .border_b_1()
        .border_color(palette.grid)
        .mb(px(4.0))
        .pb(px(6.0))
        .text_color(palette.strong)
        .text_size(ui::text::BADGE)
        .child(time),
    )
    .children(rows)
    .test_support();
  let corner = if is_left {
    gpui_kit::Anchor::TopRight
  } else {
    gpui_kit::Anchor::TopLeft
  };
  div()
    .absolute()
    .left(relative(pointer.x))
    .ml(px(if is_left { -AWAY } else { AWAY }))
    .top(top)
    .child(deferred(
      anchored()
        .anchor(corner)
        .snap_to_window_with_margin(px(8.0))
        .child(list),
    ))
    .into_any_element()
}

#[cfg(test)]
mod tests {
  use super::*;

  const FRAME: Frame = Frame {
    grid: Rgba {
      a: 1.0,
      b: 0.0,
      g: 0.0,
      r: 0.0,
    },
    height: 103.0,
    rows: 2,
  };

  /// Lines with these values, on a graph whose top is 100.
  fn marks(values: &[f64]) -> Vec<Mark> {
    values
      .iter()
      .map(|value| Mark {
        color: FRAME.grid,
        name: "host".into(),
        spot: Some((0.5, (value / 100.0) as f32)),
        text: value.to_string(),
        value: *value,
      })
      .collect()
  }

  mod nearest {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_finds_none_without_lines() {
      let pointer = Pointer {
        x: 0.5,
        y: 0.5,
      };
      assert_eq!(nearest(&[], FRAME, pointer), None);
    }

    #[test]
    fn it_finds_the_line_beside_the_pointer() {
      let near = |y: f32| {
        nearest(
          &marks(&[20.0, 90.0, 55.0]),
          FRAME,
          Pointer {
            x: 0.5,
            y,
          },
        )
      };
      assert_eq!([near(0.0), near(0.4), near(1.0)], [Some(1), Some(2), Some(0)]);
    }
  }

  mod order {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_puts_the_highest_first_and_keeps_the_order_of_equals() {
      assert_eq!(order(&marks(&[20.0, 90.0, 20.0, 55.0])), [1, 3, 0, 2]);
    }
  }

  mod values {
    use super::*;

    mod at {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_waits_a_quarter_second_unless_the_pointer_moves() {
        let saved = Values::default();
        let read = |x, at| {
          saved.at(
            Pointer {
              x,
              y: 0.5,
            },
            at,
            true,
            || marks(&[at as f64]),
          )[0]
            .clone()
        };
        assert_eq!(read(0.5, 0).value, 0.0);
        assert_eq!(read(0.5, 249).value, 0.0);
        assert_eq!(read(0.5, 250).value, 250.0);
        assert_eq!(read(0.6, 251).value, 251.0);
        // The dot went on to the left with its line.
        let spot = read(0.6, 251 + 120).spot.unwrap();
        assert!((spot.0 - 0.499).abs() < 1e-6, "{spot:?}");
      }
    }
  }
}
