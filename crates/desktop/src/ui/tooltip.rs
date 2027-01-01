//! The hint that shows while the pointer rests on a part.

use gpui_kit::{AnyView, App, SharedString, Styled, Window, component::tooltip::Tooltip, px};

use super::{corner, gap, shadow, signs, text};
use crate::palette::Palette;

/// Builds the hint for `.tooltip(..)` of a part. Each arrow and pen in the text is a drawing.
pub fn tooltip(
  text: impl Into<SharedString>,
  palette: &Palette,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
  let (color, text) = (palette.shadow, text.into());
  move |window, cx| {
    let text = text.clone();
    // The kit draws the edge and the fill, in the colors that `Palette::apply` gives it.
    Tooltip::element(move |_, _| signs(text.clone()))
      .px(gap::ROW)
      .py(px(6.0))
      .rounded(corner::FLOATING)
      .shadow(shadow::soft(color))
      .text_size(text::HINT)
      .build(window, cx)
  }
}
