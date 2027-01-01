//! The icons, drawn as strokes with round ends, and the round dot that marks a host.

use std::sync::OnceLock;

use gpui_kit::{
  Bounds, Hsla, IntoElement, Length, LineCap, LineJoin, Path, PathBuilder, PathStyle, Pixels, Rems, Rgba,
  StrokeOptions, Styled, Window, canvas, fill, point, px, rems,
};
use resvg::{tiny_skia::PathSegment, usvg};

/// Something that the user has to act on.
pub static ACTION: Icon = Icon::new("M5.5 1.4l4.5 8.1H1zM5.5 4.4v2.3M5.5 8.1v.1");
/// An approval that holds. The signs of approvals are shields, so none reads as the mark of an update.
pub static APPROVED: Icon =
  Icon::new("M5.5 1L9.4 2.3V5.2C9.4 7.6 7.8 9.3 5.5 10.1C3.2 9.3 1.6 7.6 1.6 5.2V2.3zM3.7 5.5l1.3 1.3l2.4-2.7");
/// A download.
pub static ARROW_DOWN: Icon = Icon::new("M5.5 1.7v7.6M2.5 6.3l3 3l3-3");
/// The way back.
pub static ARROW_LEFT: Icon = Icon::new("M9.3 5.5H1.7M4.7 2.5l-3 3l3 3");
/// Something that opens outside Mako.
pub static ARROW_OUT: Icon = Icon::new("M2.6 8.4l5.8-5.8M3.9 2.6h4.5v4.5");
/// From one version to the next.
pub static ARROW_RIGHT: Icon = Icon::new("M1.7 5.5h7.6M6.3 2.5l3 3l-3 3");
/// An upload.
pub static ARROW_UP: Icon = Icon::new("M5.5 9.3V1.7M2.5 4.7l3-3l3 3");
/// Closes the window.
pub static CLOSE: Icon = Icon::new("M3 3l5 5M8 3l-5 5");
pub static CPU: Icon = Icon::new(
  "M3.2 2.6h4.6a.6.6 0 0 1 .6.6v4.6a.6.6 0 0 1-.6.6H3.2a.6.6 0 0 1-.6-.6V3.2a.6.6 0 0 1 .6-.6z\
   M4.2 1v1.6M6.8 1v1.6M4.2 8.4V10M6.8 8.4V10M1 4.2h1.6M1 6.8h1.6M8.4 4.2H10M8.4 6.8H10",
);
pub static DISK: Icon = Icon::new(
  "M2.2 1.6h6.6a.6.6 0 0 1 .6.6v6.6a.6.6 0 0 1-.6.6H2.2a.6.6 0 0 1-.6-.6V2.2a.6.6 0 0 1 .6-.6z\
   M1.6 6h7.8M3.4 7.7h.1M5.6 7.7h1.8",
);
/// Opens a picture at its full size.
#[cfg_attr(
  not(test),
  expect(dead_code, reason = "the diagrams in notes use it once they have the new look")
)]
pub static FULL: Icon = Icon::new("M1.5 3.8V1.5h2.3M7.2 1.5h2.3v2.3M9.5 7.2v2.3H7.2M3.8 9.5H1.5V7.2");
pub static GPU: Icon = Icon::new(
  "M1.5 2.5h7.9a.6.6 0 0 1 .6.6v4a.6.6 0 0 1-.6.6H1.5M1.5 1.5v8\
   M7.4 5.1a1.5 1.5 0 1 1-3 0a1.5 1.5 0 0 1 3 0M3.5 7.7v1.5M6 7.7v1.5",
);
/// The side of the grid that each icon is drawn on.
const GRID: f32 = 11.0;
/// A list that opens, a fold that is open, or a column from high to low.
pub static HEAD_DOWN: Icon = Icon::new("M2.5 4l3 3l3-3");
/// A step back.
pub static HEAD_LEFT: Icon = Icon::new("M7 2.5l-3 3l3 3");
/// A step on, or a fold that is closed.
pub static HEAD_RIGHT: Icon = Icon::new("M4 2.5l3 3l-3 3");
/// A column from low to high.
pub static HEAD_UP: Icon = Icon::new("M2.5 7l3-3l3 3");
/// For the title of a panel or a page.
pub const LARGE: Rems = pixels(22.0);
pub static LATENCY: Icon = Icon::new("M9.2 6.3a3.7 3.7 0 1 1-7.4 0a3.7 3.7 0 0 1 7.4 0M5.5 4.3v2l1.3.8M4.5 1h2");
/// Processes, apps or containers.
pub static LIST: Icon = Icon::new("M1.2 2h.1M3.6 2h6.2M1.2 5.5h.1M3.6 5.5h6.2M1.2 9h.1M3.6 9h6.2");
pub static LOAD: Icon = Icon::new("M1.6 8.6a4.4 4.4 0 1 1 7.8 0zM5.5 7l1.8-2.6");
/// An approval that Mako has and cannot use.
pub static LOST: Icon =
  Icon::new("M5.5 1L9.4 2.3V5.2C9.4 7.6 7.8 9.3 5.5 10.1C3.2 9.3 1.6 7.6 1.6 5.2V2.3zM5.5 3.6v2.3M5.5 7.7v.01");
/// Gives the window the whole screen.
pub static MAXIMIZE: Icon = Icon::new("M2.8 2.8h5.4v5.4H2.8z");
/// For a button, or a mark beside a name.
pub const MEDIUM: Rems = pixels(18.0);
pub static MEMORY: Icon = Icon::new(
  "M1.6 3h7.8a.6.6 0 0 1 .6.6v4H1v-4a.6.6 0 0 1 .6-.6zM3.2 4.8v1M5.5 4.8v1M7.8 4.8v1\
   M2.5 7.6v1.3M4.5 7.6v1.3M6.5 7.6v1.3M8.5 7.6v1.3",
);
/// Puts the window away.
pub static MINIMIZE: Icon = Icon::new("M2.5 8h6");
pub static NETWORK: Icon = Icon::new("M3.4 9.2V1.8M1.4 3.8l2-2l2 2M7.6 1.8v7.4M5.6 7.2l2 2l2-2");
pub static NOT_APPROVED: Icon = Icon::new("M5.5 1L9.4 2.3V5.2C9.4 7.6 7.8 9.3 5.5 10.1C3.2 9.3 1.6 7.6 1.6 5.2V2.3z");
/// The words of a person, and what they have not saved yet.
pub static PEN: Icon =
  Icon::new("M1.5 9.5l.6-2.5l5.1-5.1a1.15 1.15 0 0 1 1.6 0l.3.3a1.15 1.15 0 0 1 0 1.6L4 8.9zM6.1 3l1.9 1.9");
/// For a row of a table or a list.
pub const SMALL: Rems = pixels(14.0);
/// The width of each stroke on the grid.
const STROKE: f32 = 1.1;
pub static UPDATE: Icon = Icon::new("M10 5.5a4.5 4.5 0 1 1-9 0a4.5 4.5 0 0 1 9 0M5.5 7.8V3.5M3.7 5.2l1.8-1.8l1.8 1.8");
/// Mako asks for an approval, or checks one.
pub static WAITING: Icon = Icon::new(
  "M5.5 1L9.4 2.3V5.2C9.4 7.6 7.8 9.3 5.5 10.1C3.2 9.3 1.6 7.6 1.6 5.2V2.3zM3.7 5.4h.01M5.5 5.4h.01M7.3 5.4h.01",
);
/// How much larger than the grid a path is built. gpui rounds the ends of a stroke to a quarter of a pixel, which shows
/// at the size of an icon.
const ZOOM: f32 = 16.0;

/// One drawing. It builds its path once, when it first shows.
pub struct Icon {
  /// The path, in the words of an SVG file.
  drawing: &'static str,
  path: OnceLock<Option<Path>>,
}

impl Icon {
  const fn new(drawing: &'static str) -> Self {
    Self {
      drawing,
      path: OnceLock::new(),
    }
  }

  /// Draws it in this square.
  pub(super) fn paint(&self, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    if let Some(path) = self.path() {
      let scale = f32::from(bounds.size.width) / (GRID * ZOOM);
      window.paint_path(path.placed_at(bounds.origin, scale), color);
    }
  }

  fn build(&self) -> Option<Path> {
    let svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg"><path d="{}" fill="none" stroke="#000"/></svg>"##,
      self.drawing
    );
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let [usvg::Node::Path(drawing)] = tree.root().children() else {
      return None;
    };
    let mut path = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
      line_cap: LineCap::Round,
      line_join: LineJoin::Round,
      line_width: STROKE * ZOOM,
      ..StrokeOptions::default()
    }));
    let at = |spot: resvg::tiny_skia::Point| point(px(spot.x * ZOOM), px(spot.y * ZOOM));
    for segment in drawing.data().segments() {
      match segment {
        PathSegment::Close => path.close(),
        PathSegment::CubicTo(first, second, to) => path.cubic_bezier_to(at(to), at(first), at(second)),
        PathSegment::LineTo(to) => path.line_to(at(to)),
        PathSegment::MoveTo(to) => path.move_to(at(to)),
        PathSegment::QuadTo(control, to) => path.curve_to(at(to), at(control)),
      }
    }
    path.build().ok()
  }

  fn path(&self) -> Option<&Path> {
    self.path.get_or_init(|| self.build()).as_ref()
  }
}

/// The mark of a host, in its color. The dot leaves a little room at the edges of its size.
pub fn dot(size: impl Into<Length>, color: Rgba) -> impl IntoElement {
  canvas(
    |_, _, _| (),
    move |bounds, (), window, _| {
      let bounds = bounds.dilate(bounds.size.width * -0.07);
      window.paint_quad(fill(bounds, color).corner_radii(bounds.size.width / 2.0));
    },
  )
  .flex_none()
  .size(size.into())
}

/// An icon in this color, or in that of the text around it. A size in `Rems` grows with the text.
pub fn icon(icon: &'static Icon, size: impl Into<Length>, color: impl Into<Option<Rgba>>) -> impl IntoElement {
  let color = color.into();
  canvas(
    |_, _, _| (),
    move |bounds, (), window, _| {
      let color = color.map_or_else(|| window.text_style().color, Hsla::from);
      icon.paint(bounds, color, window);
    },
  )
  .flex_none()
  .size(size.into())
}

/// The size in the design, which is that of a window at the normal text size.
const fn pixels(size: f32) -> Rems {
  rems(size / 16.0)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod icon {
    use super::*;

    #[test]
    fn it_has_a_path_for_each_drawing() {
      for icon in [
        &ACTION,
        &APPROVED,
        &ARROW_DOWN,
        &ARROW_LEFT,
        &ARROW_OUT,
        &ARROW_RIGHT,
        &ARROW_UP,
        &CLOSE,
        &CPU,
        &DISK,
        &FULL,
        &GPU,
        &HEAD_DOWN,
        &HEAD_LEFT,
        &HEAD_RIGHT,
        &HEAD_UP,
        &LATENCY,
        &LIST,
        &LOAD,
        &LOST,
        &MAXIMIZE,
        &MEMORY,
        &MINIMIZE,
        &NETWORK,
        &NOT_APPROVED,
        &PEN,
        &UPDATE,
        &WAITING,
      ] {
        assert!(icon.path().is_some(), "{}", icon.drawing);
      }
    }
  }
}
