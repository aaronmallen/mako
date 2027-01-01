//! What stands where there is nothing to list.

use gpui_kit::{
  Div, ElementId, InteractiveElement, ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement, Styled,
  div, px, relative,
};

use super::gap;
use crate::palette::Palette;

/// Says what is missing and why. A button that helps goes in as a child.
pub fn empty(
  id: impl Into<ElementId>,
  title: impl Into<SharedString>,
  body: impl Into<SharedString>,
  palette: &Palette,
) -> Stateful<Div> {
  let (title, body) = (title.into(), body.into());
  div()
    .id(id)
    .aria_label(format!("{title}. {body}"))
    .flex()
    .flex_col()
    .gap(gap::WORD)
    .items_start()
    .line_height(relative(1.4))
    .px(gap::EDGE)
    .py(px(32.0))
    .role(Role::Status)
    .child(div().max_w_full().text_color(palette.strong).child(title))
    .child(div().max_w_full().text_color(palette.muted).child(body))
}
