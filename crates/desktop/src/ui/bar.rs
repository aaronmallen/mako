//! Bars that show a share.

use gpui_kit::{Div, ParentElement, Rgba, SharedString, Styled, div, prelude::FluentBuilder, px, relative};

use super::{corner, gap};
use crate::palette::Palette;

/// How tall a bar is.
const HEIGHT: f32 = 8.0;

/// A bar with round ends. It takes the room that its row has left.
pub fn bar(percent: f64, palette: &Palette) -> Div {
  colored(percent, palette.accent, palette)
}

/// A bar in a color of its own, such as that of a host.
pub fn colored(percent: f64, color: Rgba, palette: &Palette) -> Div {
  let share = (percent / 100.0).clamp(0.0, 1.0) as f32;
  div()
    .bg(palette.grid)
    .flex_1()
    .h(px(HEIGHT))
    .min_w(px(0.0))
    .rounded(corner::FULL)
    .when(share > 0.0, |bar| {
      // A fill narrower than it is tall would show its corners outside the round end of the bar.
      bar.child(
        div()
          .bg(color)
          .h_full()
          .min_w(px(HEIGHT))
          .rounded(corner::FULL)
          .w(relative(share)),
      )
    })
}

/// A name, a bar and a value on one row.
pub fn meter(name: impl Into<SharedString>, percent: f64, value: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_wrap()
    .gap(gap::ROW)
    .items_center()
    .child(
      div()
        .max_w(palette.text_width(180.0))
        .min_w(palette.text_width(80.0))
        .text_color(palette.muted)
        .child(name.into()),
    )
    .child(bar(percent, palette))
    .child(
      div()
        .flex_none()
        .min_w(palette.text_width(150.0))
        .text_right()
        .max_w_full()
        .child(value.into()),
    )
}
