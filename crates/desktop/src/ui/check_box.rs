//! A box to tick, with the words that say what it stands for.

use gpui_kit::{
  Div, ElementId, InteractiveElement, MouseButton, ParentElement, Rems, Role, SharedString, Stateful,
  StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px, relative,
};

use super::button::toggled;
use crate::{
  palette::Palette,
  ui::{self, scaled},
};

/// The whole row can be pressed. The label is what a screen reader says, and the caller adds the words after the box.
pub fn check_box(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  is_ticked: bool,
  palette: &Palette,
) -> Stateful<Div> {
  let ring = palette.strong;
  div()
    .id(id)
    .aria_label(label)
    .aria_toggled(toggled(is_ticked))
    .border_2()
    .cursor_pointer()
    .flex()
    .focus_visible(move |style| style.border_color(ring))
    .gap(ui::gap::ROW)
    .items_center()
    .min_h(px(44.0))
    .min_w(px(0.0))
    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    .px(px(10.0))
    .py(ui::gap::TIGHT)
    .role(Role::CheckBox)
    .rounded(ui::corner::BOX)
    .tab_index(0)
    .child(tick(is_ticked, scaled(24.0), palette))
}

/// The box alone, with this edge, for a list that nobody can tick here.
pub fn tick(is_ticked: bool, edge: Rems, palette: &Palette) -> Div {
  div()
    .bg(palette.ground)
    .border_1()
    .border_color(palette.line)
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .line_height(relative(1.0))
    .rounded(edge / 3.0)
    .size(edge)
    .text_color(palette.strong)
    .text_size(edge / 1.5)
    .when(is_ticked, |mark| mark.child("×"))
}
