//! Buttons. Each one is a pill of at least 44 pixels that grows with the text. A click leaves the focus where it was,
//! and the keyboard shows as a ring that takes no room.

use gpui_kit::{
  BoxShadow, Div, ElementId, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Rgba,
  Role, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, Toggled, div, point,
  prelude::FluentBuilder, px,
};

use super::icon::{Icon, MEDIUM, dot, icon};
use crate::{
  palette::Palette,
  ui::{self, scaled},
};

/// From the edge of a button to its name.
const SIDE: Pixels = px(14.0);

/// What a button stands for.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Kind {
  /// One for something that does not show now. It has no fill.
  Bare,
  /// The one that does what the page or the form is for.
  Main,
  Plain,
  /// The second press of something that cannot be undone.
  Sure,
}

/// A plain button. The label is what a screen reader says, and the caller adds what it shows.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  button_of(Kind::Plain, id, label, palette)
}

pub fn button_of(
  kind: Kind,
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  palette: &Palette,
) -> Stateful<Div> {
  let (ring, wash) = (palette.strong, palette.wash);
  let button = pressed(id, label, palette).px(SIDE).rounded(ui::corner::FULL);
  let filled = |button: Stateful<Div>, fill, ink| {
    button
      .bg(fill)
      .focus_visible(move |style| ring_on(style, ring, ink))
      .text_color(ink)
  };
  match kind {
    Kind::Bare => button
      .hover(move |style| style.bg(wash))
      .line_through()
      .text_color(palette.muted),
    Kind::Main => filled(button, palette.accent, palette.on_accent),
    Kind::Plain => button
      .bg(palette.soft())
      .hover(move |style| style.bg(wash))
      .text_color(palette.text),
    Kind::Sure => filled(button, palette.warn, palette.panel),
  }
}

/// A large button that says more than its name, such as one of a few kinds to start with. It is as tall as its content.
pub fn card(id: impl Into<ElementId>, label: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let wash = palette.wash;
  pressed(id, label, palette)
    .bg(palette.soft())
    .flex_col()
    .font_weight(FontWeight::NORMAL)
    .h_auto()
    .hover(move |style| style.bg(wash))
    .items_start()
    .justify_start()
    .p(ui::gap::ROW)
    .rounded(ui::corner::BOX)
    .text_color(palette.text)
    .whitespace_normal()
}

/// Gives a part a dashed edge in this color: a plain button that does something once or that brings back what stands
/// behind something else, or a badge or a mark that says less than one with a whole edge.
pub fn dashed<T: Styled>(part: T, edge: Rgba) -> T {
  part.border_color(edge).border_dashed()
}

/// A round button that shows the dot of a host.
pub fn dot_button(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  color: Rgba,
  chosen: bool,
  palette: &Palette,
) -> Stateful<Div> {
  round_button(id, label, palette)
    .aria_toggled(toggled(chosen))
    .when(chosen, |button| marked(button, palette))
    .child(dot(MEDIUM, color))
}

/// A toggle as low as the line it stands in, such as the name of an app in a list. Its words are normal text.
pub fn line_toggle(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  is_on: bool,
  palette: &Palette,
) -> Stateful<Div> {
  let wash = palette.wash;
  pressed(id, label, palette)
    .aria_toggled(toggled(is_on))
    .flex_initial()
    .font_weight(FontWeight::NORMAL)
    .h_auto()
    .hover(move |style| style.bg(wash))
    .justify_start()
    .min_h(px(32.0))
    .rounded(ui::corner::BADGE)
    .text_size(ui::text::TEXT)
    .whitespace_normal()
    .when(is_on, |part| part.bg(wash).border_color(palette.accent))
}

pub fn main_button(id: impl Into<ElementId>, label: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  button_of(Kind::Main, id, label, palette)
}

/// Gives a plain button the look of one that is switched on, or that somebody should see.
pub fn marked(button: Stateful<Div>, palette: &Palette) -> Stateful<Div> {
  button
    .bg(palette.wash)
    .border_color(palette.accent)
    .text_color(palette.strong)
}

/// A ring around a button, for one whose own edge says something else. Add it as a child. The button needs `relative()`.
pub fn outer_ring(palette: &Palette) -> Div {
  div()
    .absolute()
    .border_2()
    .border_color(palette.strong)
    .inset(px(-6.0))
    .rounded(ui::corner::FULL)
}

/// What all that can be pressed shares: its size, its words, the keyboard and the pointer. Its edge has no color until
/// it has the keyboard.
pub(super) fn pressed(id: impl Into<ElementId>, label: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let ring = palette.strong;
  shaped(div().id(id))
    .aria_label(label)
    .cursor_pointer()
    .focus_visible(move |style| style.border_color(ring))
    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    .role(Role::Button)
    .tab_index(0)
}

/// The ring on a strong fill. A line in the color of the text parts the two, since they can be nearly as bright.
pub(super) fn ring_on(style: StyleRefinement, ring: Rgba, ink: Rgba) -> StyleRefinement {
  style.border_color(ring).shadow(vec![BoxShadow {
    blur_radius: px(0.0),
    color: ink.into(),
    inset: true,
    offset: point(px(0.0), px(0.0)),
    spread_radius: px(4.0),
  }])
}

/// The empty room of a button with this name, for one that comes and goes and must move nothing.
pub fn room(name: impl Into<SharedString>) -> Div {
  shaped(div()).child(name.into()).invisible().px(SIDE)
}

/// A round button for one icon or one sign.
pub fn round_button(id: impl Into<ElementId>, label: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  button(id, label, palette).min_w(px(44.0)).px(px(0.0)).w(scaled(44.0))
}

pub const fn toggled(on: bool) -> Toggled {
  if on { Toggled::True } else { Toggled::False }
}

/// Gives a button its name, which goes on a second line when it does not fit. `scale` is the text size of the user.
pub fn wrapping(button: Stateful<Div>, name: impl IntoElement, scale: f32) -> Stateful<Div> {
  button
    .h_auto()
    .max_w_full()
    .min_h(px(44.0 * scale.max(1.0)))
    .whitespace_normal()
    // Text alone is never narrower than its one line.
    .child(div().min_w(px(0.0)).child(name))
}

/// Gives a button of the window its drawing and its look. It lights up under the pointer, red when it closes the
/// window. The drawing does not grow with the text. The caller sets the size and what a press does.
pub fn window_button(button: Stateful<Div>, drawing: &'static Icon, closes: bool, palette: &Palette) -> Stateful<Div> {
  let (fill, ink) = if closes {
    (palette.bad, palette.close_ink())
  } else {
    (palette.soft(), palette.text)
  };
  button
    .hover(move |style| style.bg(fill).text_color(ink))
    .rounded(ui::corner::BADGE)
    .text_color(palette.text)
    .child(icon(drawing, px(22.0), None))
}

/// The size of a button and of its name.
fn shaped<T: Styled>(part: T) -> T {
  part
    .border_2()
    .flex()
    .flex_none()
    .font_weight(FontWeight::SEMIBOLD)
    .gap(ui::gap::WORD)
    .h(scaled(44.0))
    .items_center()
    .justify_center()
    .min_h(px(44.0))
    .text_size(ui::text::BUTTON)
    .whitespace_nowrap()
}
