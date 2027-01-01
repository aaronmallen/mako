//! The rows of a section.

use gpui_kit::{
  Div, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div, prelude::FluentBuilder, px, relative,
};

use super::{corner, field, gap, text};
use crate::palette::Palette;

/// Smaller words that explain something, such as the line under a name.
pub fn hint(words: impl IntoElement, palette: &Palette) -> Div {
  div()
    .line_height(relative(1.4))
    .max_w_full()
    .text_color(palette.muted)
    .text_size(text::HINT)
    .child(words)
}

/// Puts a line between rows, and none under the last one.
pub fn lined<T: FluentBuilder + Styled>(
  rows: impl IntoIterator<Item = T>,
  palette: &Palette,
) -> impl Iterator<Item = T> {
  let grid = palette.grid;
  let rows = rows.into_iter().enumerate();
  rows.map(move |(at, row)| row.when(at > 0, |row| row.border_color(grid).border_t_1()))
}

/// Shows the keyboard on a row or a box that takes it.
pub fn ring<T: InteractiveElement>(row: T, palette: &Palette) -> T {
  let strong = palette.strong;
  row.focus_visible(move |style| {
    style
      .border_color(strong)
      .rounded(corner::BOX)
      .shadow(field::ring(strong))
  })
}

/// Words, and what belongs to them at the right. That goes under the words when both do not fit.
pub fn row(words: impl IntoElement, aside: impl IntoElement, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_wrap()
    .gap_x(gap::GROUP)
    .gap_y(gap::WORD)
    .items_center()
    .px(gap::EDGE)
    .py(gap::ROW)
    .child(
      div()
        .flex_auto()
        .max_w_full()
        .min_w(px(0.0))
        .w(palette.text_width(320.0))
        .child(words),
    )
    .child(aside)
}

/// The name of a row with a hint under it. What else belongs there goes in as children.
pub fn words(name: impl Into<SharedString>, explained: impl IntoElement, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_col()
    .gap(gap::TIGHT)
    .items_start()
    .line_height(relative(1.4))
    .child(div().max_w_full().text_color(palette.strong).child(name.into()))
    .child(hint(explained, palette))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod lined {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_puts_a_line_only_between_rows() {
      let palette = Palette::dark();
      let rows = [1, 2, 3].map(|_| row(words("Name", "Hint", &palette), div(), &palette));

      let lines = lined(rows, &palette).map(|mut row| {
        let widths = row.style().border_widths.clone();
        (widths.top, widths.bottom)
      });

      let line = Some(px(1.0).into());
      assert_eq!(lines.collect::<Vec<_>>(), [(None, None), (line, None), (line, None)]);
    }
  }
}
