//! Words that can be pressed.

use gpui_kit::{
  App, Div, ElementId, InteractiveElement, ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement,
  Styled, div, px,
};

use super::button::pressed;
use crate::{palette::Palette, ui};

/// Words that look like a link and lead nowhere. The line under them is dashed.
pub fn dead_link(id: impl Into<ElementId>, text: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let text = text.into();
  div()
    .id(id)
    .aria_label(text.clone())
    .border_b_1()
    .border_color(palette.muted)
    .border_dashed()
    .role(Role::Link)
    .text_color(palette.muted)
    .child(ui::signs(text))
}

/// A button that looks like underlined text.
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let label = label.into();
  link_button(id, label.clone(), palette).underline().child(label)
}

/// A button without a fill, as tall as the others, for text with an icon or an arrow. The caller adds what it shows.
pub fn link_button(id: impl Into<ElementId>, label: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  pressed(id, label, palette)
    // The room of the ring, so that the words stay in line with what is around them.
    .mx(px(-2.0))
    .rounded(ui::corner::BADGE)
    .text_color(palette.accent_ink)
    .text_size(ui::text::HINT)
}

/// Opens a page in the browser.
pub fn open_page(url: &str, cx: &mut App) {
  #[cfg(test)]
  cx.default_global::<Opened>().0.push(url.to_owned());
  cx.open_url(url);
}

/// Text that leads to another place. It is as tall as the text around it.
pub fn text_link(id: impl Into<ElementId>, text: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let (text, ring) = (text.into(), palette.strong);
  div()
    .id(id)
    .aria_label(text.clone())
    .border_2()
    .cursor_pointer()
    .focus_visible(move |style| style.border_color(ring))
    // The room of the ring, so that the text stays in line with what is around it.
    .m(px(-2.0))
    .role(Role::Link)
    .rounded(ui::corner::BADGE)
    .tab_index(0)
    .text_color(palette.accent_ink)
    .underline()
    .child(ui::signs(text))
}

/// The pages that opened in the browser.
#[cfg(test)]
#[derive(Default)]
pub struct Opened(pub Vec<String>);

#[cfg(test)]
impl gpui_kit::Global for Opened {}
