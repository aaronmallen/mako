//! A group of choices of which one is in force: pills in one frame.

use gpui_kit::{
  Div, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
  Styled, div, prelude::FluentBuilder, px,
};

use super::button::{pressed, ring_on, toggled};
use crate::{
  palette::Palette,
  ui::{self, scaled},
};

/// One choice, to put in `choices`.
pub fn choice(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  is_chosen: bool,
  palette: &Palette,
) -> Stateful<Div> {
  let label = label.into();
  let (ink, ring, wash) = (palette.on_accent, palette.strong, palette.wash);
  pressed(id, label.clone(), palette)
    .aria_toggled(toggled(is_chosen))
    .px(px(12.0))
    .rounded(ui::corner::FULL)
    .map(|choice| {
      if is_chosen {
        choice
          .bg(palette.accent)
          .focus_visible(move |style| ring_on(style, ring, ink))
          .text_color(ink)
      } else {
        choice.hover(move |style| style.bg(wash)).text_color(palette.text)
      }
    })
    .child(label)
}

/// The frame around the choices. It wraps when it must. When it is off, all of it looks off and the pointer does
/// nothing. The caller still has to turn away the keyboard.
pub fn choices<T: IntoElement>(choices: impl IntoIterator<Item = T>, is_off: bool, palette: &Palette) -> Div {
  div()
    .bg(palette.soft())
    // The edge and the padding make 4 pixels. Only what is off colors the edge.
    .border_2()
    .flex()
    .flex_wrap()
    .gap(px(2.0))
    .max_w_full()
    .p(px(2.0))
    .rounded(scaled(28.0))
    .children(choices)
    .when(is_off, |frame| {
      // With a theme from a file, what is off does not fade, but the choice in force would keep its strong fill.
      ui::off(frame, palette).when(palette.is_file, |frame| frame.opacity(0.6))
    })
}
