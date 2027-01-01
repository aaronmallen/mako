//! The design system: the sizes, corners, gaps and shadow that every screen shares. The colors are in `Palette`.
//! Nothing here knows `Mako`, a screen or a host. See `.agents/context/design-system.md`.

mod badge;
pub mod bar;
mod button;
mod check_box;
mod choices;
pub mod corner;
pub mod empty;
pub mod field;
pub mod gap;
pub mod graph;
pub mod icon;
pub mod layer;
mod link;
pub mod menu;
pub mod notice;
#[cfg_attr(not(test), expect(dead_code, reason = "the questions move here with their screens"))]
pub mod question;
pub mod row;
pub mod section;
pub mod shadow;
pub mod signs;
pub mod table;
pub mod tabs;
pub mod text;
mod tooltip;

use gpui_kit::{InteractiveElement, ParentElement, Styled, div, px};

pub use self::{
  badge::{badge, count},
  button::{
    Kind, button, button_of, gem_button, main_button, marked, room, round_button, toggle_button, toggled, window_button,
  },
  check_box::check_box,
  choices::{choice, choices},
  link::{link, link_button, text_link},
  signs::signs,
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
