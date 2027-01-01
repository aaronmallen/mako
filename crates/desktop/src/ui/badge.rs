//! Small marks of text: a badge with an edge, a count on a fill, a sign in a circle, and a tag with a dashed edge.

use gpui_kit::{Div, ParentElement, Rgba, SharedString, Styled, div, px, relative};

use crate::{
  palette::Palette,
  ui::{self, scaled},
};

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

/// Small words with a dashed line under them, for what has a limit, such as a port that only its own host can reach.
pub fn limited(text: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .border_b_1()
    .border_color(palette.muted)
    .border_dashed()
    .text_color(palette.muted)
    .text_size(ui::text::HINT)
    .child(text.into())
}

/// Words that stand out for a moment when they change, such as how often the readings come.
pub fn lit<T: Styled>(words: T, is_lit: bool, palette: &Palette) -> T {
  let words = words.px(px(6.0)).py(px(2.0)).rounded(ui::corner::BADGE);
  if is_lit {
    words.bg(palette.wash).text_color(palette.strong)
  } else {
    words
  }
}

/// One sign in a circle, for the kind of a row. The colors are those of its edge and of the sign.
pub fn mark(sign: impl Into<SharedString>, (edge, ink): (Rgba, Rgba)) -> Div {
  div()
    .border_1()
    .border_color(edge)
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .line_height(relative(1.0))
    .rounded(ui::corner::FULL)
    .size(scaled(22.0))
    .text_color(ink)
    .text_size(ui::text::HINT)
    .child(ui::signs(sign))
}

/// Says what sets a choice in place of the user, such as a variable. It wraps when it must.
pub fn tag(text: impl Into<SharedString>, palette: &Palette) -> Div {
  badge(text, (palette.line, palette.strong))
    .border_dashed()
    .flex_shrink(1.0)
    .line_height(relative(1.4))
    .max_w_full()
    .whitespace_normal()
}
