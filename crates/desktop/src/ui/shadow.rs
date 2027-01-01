//! The shadow under a layer that floats. Nothing else has one.

use gpui_kit::{BoxShadow, Rgba, point, px};

/// The soft shadow, from the color `shadow` of the palette. The design gives it as `0 14px 36px` at 65%. The blur of
/// gpui is half the number of a style sheet.
pub fn soft(color: Rgba) -> Vec<BoxShadow> {
  vec![BoxShadow {
    blur_radius: px(18.0),
    color: Rgba {
      a: color.a * 0.65,
      ..color
    }
    .into(),
    inset: false,
    offset: point(px(0.0), px(14.0)),
    spread_radius: px(0.0),
  }]
}
