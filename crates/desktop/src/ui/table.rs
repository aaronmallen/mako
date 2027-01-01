//! Tables. Each cell takes a share of the width of its row.

use gpui_kit::{Div, Styled, div, px, relative};

use super::corner;
use crate::palette::Palette;

/// A cell with this share of the row, and this space at its left and right. The first starts at `gap::EDGE` and the last
/// ends there.
pub fn cell(width: f32, left: f32, right: f32) -> Div {
  div()
    .flex_none()
    .min_w(px(0.0))
    .pl(px(left))
    .pr(px(right))
    .w(relative(width))
}

/// The row with the names of the columns.
pub fn head(palette: &Palette) -> Div {
  row(palette).border_t_0().text_color(palette.muted)
}

/// The last row of a table at the foot of a section. Its fill follows the round corners there. It is twice as tall as
/// they are, since gpui makes no corner larger than half the height of its box.
pub fn last_row(palette: &Palette) -> Div {
  row(palette).min_h(corner::SECTION * 2.0).rounded_b(corner::SECTION)
}

/// A row with a line above it.
pub fn row(palette: &Palette) -> Div {
  div()
    .border_color(palette.grid)
    .border_t_1()
    .flex()
    .items_center()
    .min_h(px(52.0))
    .w_full()
}
