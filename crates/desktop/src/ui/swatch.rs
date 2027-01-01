//! Small samples of colors.

use gpui_kit::{Div, ParentElement, Rgba, Styled, div, px};

use crate::palette::Palette;

/// Colors side by side, each with a line around it. They do not grow with the text.
pub fn swatches(colors: impl IntoIterator<Item = Rgba>, palette: &Palette) -> Div {
  let line = palette.line;
  let swatches = colors
    .into_iter()
    .map(move |color| div().bg(color).border_1().border_color(line).h(px(18.0)).w(px(12.0)));
  div().flex().flex_none().children(swatches)
}
