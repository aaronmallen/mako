//! A code that somebody reads out or compares with another one.

use gpui_kit::{
  Div, ElementId, FontWeight, InteractiveElement, ParentElement, Role, SharedString, Stateful,
  StatefulInteractiveElement, Styled, Window, div, px, relative,
};

use super::{corner, gap};
use crate::{palette::Palette, widget::scaled};

/// A large code in groups, which the dashes in it part. A group never breaks, and the next one goes under it when both
/// do not fit. The letters grow with the window and with the text. A screen reader says them one by one.
pub fn code(id: impl Into<ElementId>, code: &str, window: &Window, palette: &Palette) -> Stateful<Div> {
  let size = f32::from(window.viewport_size().width * 0.064).clamp(26.0, 43.0);
  let letters: Vec<String> = code.chars().filter(|c| *c != '-').map(String::from).collect();
  div()
    .id(id)
    .aria_label(SharedString::from(format!("The code: {}", letters.join(" "))))
    .bg(palette.ground)
    .border_1()
    .border_color(palette.line)
    .flex()
    .flex_wrap()
    .font_weight(FontWeight::BOLD)
    .gap(px(18.0))
    .line_height(relative(1.2))
    .max_w_full()
    .px(gap::EDGE)
    .py(gap::GROUP)
    .role(Role::Image)
    .rounded(corner::BOX)
    .text_color(palette.strong)
    .text_size(scaled(size))
    .children(code.split('-').map(|group| {
      let letters = group.chars().map(String::from);
      div().flex().flex_none().gap(scaled(size * 0.08)).children(letters)
    }))
}
