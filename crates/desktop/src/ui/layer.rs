//! What floats above the page: a list, a question, a window or a hint.

use gpui_kit::{
  Anchor, AnyElement, Axis, Bounds, Canvas, Div, InteractiveElement, ParentElement, Pixels, Styled, Window, anchored,
  black, canvas, deferred, div, point, px,
};

use super::{corner, gap, shadow};
use crate::palette::Palette;

/// Between a layer and the part that it belongs to.
const AWAY: Pixels = px(6.0);
/// The least space between a layer and the edge of the window.
pub const EDGE: Pixels = gap::WORD;

/// Hangs a layer from this corner of the part that it belongs to, above the whole window. Add it to that part as a
/// child. It goes to the other side where that has more room, and moves as far as it must to stay in the window. The
/// closure gets the place of the part. A layer with a higher priority lies above the others.
pub fn by(
  corner: Anchor,
  priority: usize,
  layer: impl FnOnce(Bounds<Pixels>, &Window) -> AnyElement + 'static,
) -> Canvas<AnyElement> {
  let hang = move |target: Bounds<Pixels>, window: &mut Window, cx: &mut gpui_kit::App| {
    let across = if matches!(corner, Anchor::BottomRight | Anchor::TopRight) {
      EDGE
    } else {
      -EDGE
    };
    let down = if matches!(corner, Anchor::BottomLeft | Anchor::BottomRight) {
      AWAY - EDGE
    } else {
      EDGE - AWAY
    };
    // The space around the layer counts as a part of it, so it also stays inside the window.
    let content = div().p(EDGE).child(layer(target, window));
    let place = anchored()
      .anchor(corner.other_side_along(Axis::Vertical))
      .attach(target, corner)
      .offset(point(across, down))
      .snap_to_window();
    let mut layer = gpui_kit::IntoElement::into_any_element(deferred(place.child(content)).with_priority(priority));
    // gpui moves a layer by whole pixels from here, so this keeps its lines sharp.
    layer.prepaint_as_root(target.origin.map(|at| at.round()), target.size.into(), window, cx);
    layer
  };
  canvas(hang, |_, mut layer, window, cx| layer.paint(window, cx))
    .absolute()
    .inset_0()
}

/// What covers the page behind a layer that takes the whole window. The caller adds its id and its click.
pub fn shade() -> Div {
  div().absolute().bg(black().opacity(0.6)).inset_0().occlude()
}

/// The look that every layer has.
pub fn surface(palette: &Palette) -> Div {
  div()
    .bg(palette.panel)
    .border_1()
    .border_color(palette.line)
    .flex()
    .flex_col()
    .min_w(px(0.0))
    .rounded(corner::FLOATING)
    .shadow(shadow::soft(palette.shadow))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod surface {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_has_round_corners_a_thin_edge_and_the_soft_shadow() {
      let palette = Palette::dark();
      let mut surface = surface(&palette);
      let style = surface.style();

      assert_eq!(style.border_color, Some(palette.line.into()));
      assert_eq!(style.border_widths.left, Some(px(1.0).into()));
      assert_eq!(style.box_shadow, Some(shadow::soft(palette.shadow)));
      assert_eq!(style.corner_radii.top_left, Some(px(18.0).into()));
    }
  }
}
