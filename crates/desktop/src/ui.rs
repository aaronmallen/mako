//! The design system: the sizes, corners, gaps and shadow that every screen shares. The colors are in `Palette`.
//! Nothing here knows `Mako`, a screen or a host. See `.agents/context/design-system.md`.

mod badge;
pub mod bar;
mod button;
mod check_box;
mod choices;
mod code;
pub mod corner;
pub mod drop;
pub mod empty;
pub mod field;
pub mod gap;
pub mod graph;
pub mod icon;
pub mod layer;
mod link;
pub mod menu;
pub mod notice;
pub mod question;
pub mod quote;
pub mod row;
pub mod section;
pub mod shadow;
pub mod signs;
mod swatch;
pub mod table;
pub mod tabs;
pub mod text;
mod tooltip;

use gpui_kit::{InteractiveElement, ParentElement, Styled, div, px};

pub use self::{
  badge::{badge, count, limited, mark, tag},
  button::{
    Kind, button, button_of, card, dashed, gem_button, line_toggle, main_button, marked, room, round_button, toggled,
    window_button, wrapping,
  },
  check_box::{check_box, tick},
  choices::{choice, choices},
  code::code,
  link::{dead_link, link, link_button, text_link},
  signs::signs,
  swatch::swatches,
  tooltip::tooltip,
};
use crate::palette::Palette;

/// Gives a part the look of one that is off. The pointer then does nothing on it. The keyboard still can, so the caller
/// gives it no click or turns the click away, and says `a11y_disabled`.
pub fn off<T: ParentElement + Styled>(part: T, palette: &Palette) -> T {
  // A cover takes the pointer, since gpui cannot take back the color that a part gets under it.
  let cover = div().absolute().block_mouse_except_scroll().inset(px(-2.0));
  palette.disabled(part.cursor_default(), 0.45).child(cover)
}
