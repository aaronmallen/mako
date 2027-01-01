//! Small marks of text: a badge with an edge, and a count on a fill.

use gpui_kit::{Div, ParentElement, Rgba, SharedString, Styled, div, px};

use crate::{palette::Palette, ui};

/// A word or two about the state of something, with the colors of its edge and its text.
pub fn badge(text: impl Into<SharedString>, (edge, ink): (Rgba, Rgba)) -> Div {
  div()
    .border_1()
    .border_color(edge)
    .flex_none()
    .px(ui::gap::WORD)
    .py(px(2.0))
    .rounded(ui::corner::BADGE)
    .text_color(ink)
    .text_size(ui::text::BADGE)
    .whitespace_nowrap()
    .child(text.into())
}

/// How many there are of what a title names.
pub fn count(text: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .bg(palette.wash)
    .flex_none()
    .px(ui::gap::WORD)
    .py(px(2.0))
    .rounded(ui::corner::BADGE)
    .text_color(palette.strong)
    .text_size(ui::text::BADGE)
    .child(text.into())
}
