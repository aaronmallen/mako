//! The design system: the sizes, corners, gaps and shadow that every screen shares. The colors are in `Palette`.
//! Nothing here knows `Mako`, a screen or a host. See `.agents/context/design-system.md`.

#![expect(
  clippy::disallowed_methods,
  reason = "the parts set the borders, corners, shadows and sizes of text that `clippy.toml` keeps from the screens"
)]

mod badge;
pub mod bar;
mod button;
mod check_box;
mod choices;
mod code;
pub mod corner;
pub mod drop;
pub mod edge;
pub mod empty;
pub mod field;
pub mod gap;
pub mod graph;
pub mod icon;
pub mod layer;
pub mod link;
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

use gpui_kit::{InteractiveElement, ParentElement, Rems, Styled, div, px, rems};

pub use self::{
  badge::{badge, count, limited, lit, mark, tag},
  button::{
    Kind, button, button_of, card, dashed, dot_button, line_toggle, main_button, marked, outer_ring, room,
    round_button, toggled, window_button, wrapping,
  },
  check_box::{check_box, tick},
  choices::{choice, choices},
  code::code,
  link::{dead_link, link, link_button, open_page, text_link},
  signs::signs,
  swatch::swatches,
  text::TextRole,
  tooltip::tooltip,
};
use crate::palette::Palette;

/// Gives a part the look of one that is off. The pointer then does nothing on it. The keyboard still can, so the caller
/// gives it no click or turns the click away, and says `a11y_disabled`.
pub fn off<T: ParentElement + Styled>(part: T, palette: &Palette) -> T {
  // A cover takes the pointer, since gpui cannot take back the color that a part gets under it.
  let cover = div().absolute().block_mouse_except_scroll().inset(px(-2.0));
  let part = part.cursor_default().child(cover);
  // The colors of a theme from a file can be too close to fade.
  if palette.is_file {
    part
      .bg(palette.ground)
      .border_2()
      .border_color(palette.line)
      .border_dashed()
      .text_color(palette.muted)
  } else {
    part.opacity(0.45)
  }
}

/// Gives a part the look of one whose values are old.
pub fn old<T: Styled>(part: T, palette: &Palette) -> T {
  if palette.is_file {
    part.border_color(palette.line).border_dashed().border_l_4()
  } else {
    part.opacity(0.6)
  }
}

/// A size in the design, which is that of a window at the normal text size. It grows with the text.
pub const fn scaled(size: f32) -> Rems {
  rems(size / 16.0)
}
