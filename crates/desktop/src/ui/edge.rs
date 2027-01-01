//! The edges that somebody pulls to give a box another size. An edge is a strip in the gap between two boxes, and shows
//! only under the pointer or with the keyboard.

use gpui_kit::{
  Div, ElementId, InteractiveElement, ParentElement, Rgba, SharedString, Stateful, StatefulInteractiveElement, Styled,
  div, px, relative,
};

use super::{corner, text};
use crate::palette::Palette;

/// The bar that shows in an edge. It is as long as the edge.
pub fn bar(is_flat: bool, color: Rgba) -> Div {
  let bar = div().bg(color).rounded(corner::FULL);
  if is_flat {
    bar.h(px(4.0)).w_full()
  } else {
    bar.h_full().w(px(4.0))
  }
}

/// The size that an edge gives, while somebody changes it. Its own edge has the color of the bar.
pub fn chip(id: impl Into<ElementId>, size: impl Into<SharedString>, color: Rgba, palette: &Palette) -> Stateful<Div> {
  let size = size.into();
  div()
    .id(id)
    .aria_label(size.clone())
    .bg(palette.panel)
    .border_1()
    .border_color(color)
    .flex_none()
    .line_height(relative(1.4))
    .px(px(10.0))
    .py(px(2.0))
    .rounded(corner::BADGE)
    .text_color(palette.strong)
    .text_size(text::HINT)
    .whitespace_nowrap()
    .child(size)
}

/// Shows the keyboard on an edge that takes it.
pub fn ring<T: InteractiveElement>(edge: T, palette: &Palette) -> T {
  let strong = palette.strong;
  edge.focus_visible(move |style| style.border_2().border_color(strong))
}
