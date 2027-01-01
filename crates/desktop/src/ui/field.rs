//! The fields of a form, and the button that opens a list. They share one frame.

use gpui_kit::{
  AnyElement, App, BoxShadow, Div, ElementId, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
  RenderOnce, Rgba, Role, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, TestSupportExt,
  Window,
  base::input::TextareaState,
  component::input::{Input, InputState, Textarea},
  div, point, px, relative,
};

use super::button::pressed;
use crate::{
  palette::Palette,
  ui::{self, scaled, signs::arrows},
};

/// The frame around an input. Its edge shows when something is wrong, and a ring shows the keyboard.
#[derive(IntoElement)]
pub struct Frame<T: Focusable> {
  frame: Div,
  input: Entity<T>,
  is_wrong: bool,
  palette: Palette,
}

impl<T: Focusable> Frame<T> {
  /// Colors the edge. The caller also says in words what is wrong.
  pub fn wrong(mut self, is_wrong: bool) -> Self {
    self.is_wrong = is_wrong;
    self
  }
}

impl<T: Focusable> ParentElement for Frame<T> {
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.frame.extend(elements);
  }
}

impl<T: Focusable> RenderOnce for Frame<T> {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let palette = self.palette;
    let is_focused = self.input.focus_handle(cx).is_focused(window);
    let edge = match (self.is_wrong, is_focused) {
      (true, _) => palette.warn,
      (false, true) => palette.strong,
      (false, false) => palette.line,
    };
    let frame = self.frame.border_color(edge);
    if is_focused {
      frame.shadow(ring(palette.strong))
    } else {
      frame
    }
  }
}

impl<T: Focusable> Styled for Frame<T> {
  fn style(&mut self) -> &mut StyleRefinement {
    self.frame.style()
  }
}

/// A field of a form: its name, the input, what is wrong with it, and a hint.
pub fn field(
  id: &str,
  name: impl IntoElement,
  input: impl IntoElement,
  wrong: Option<SharedString>,
  hint: Option<SharedString>,
  palette: &Palette,
) -> Div {
  let line = |part: &str, text: SharedString, color, role| {
    div()
      .id(SharedString::from(format!("{id}-{part}")))
      .aria_label(text.clone())
      .role(role)
      .text_color(color)
      .text_size(ui::text::HINT)
      .child(text)
      .test_support()
  };
  named(name, palette)
    .child(input)
    .children(wrong.map(|wrong| line("error", wrong, palette.warn, Role::Alert)))
    .children(hint.map(|hint| line("hint", hint, palette.muted, Role::Label)))
}

/// The frame of one line, for an input that the kit does not draw.
pub fn frame<T: Focusable>(input: &Entity<T>, palette: &Palette) -> Frame<T> {
  let frame = bare(input, palette);
  frame.h(scaled(44.0)).min_h(px(44.0)).text_size(ui::text::TEXT)
}

/// A name above what it stands for, such as an input or a group of choices.
pub fn named(name: impl IntoElement, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_col()
    .gap(px(6.0))
    .max_w_full()
    .min_w(px(0.0))
    .child(div().text_color(palette.muted).child(name))
}

/// The button that opens a list. It shows what is picked, which wraps when it is long.
pub fn picker(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  picked: impl IntoElement,
  is_open: bool,
  palette: &Palette,
) -> Stateful<Div> {
  let (strong, wash) = (palette.strong, palette.wash);
  pressed(id, label, palette)
    .aria_expanded(is_open)
    .bg(palette.ground)
    .border_1()
    .border_color(palette.line)
    .focus_visible(move |style| style.border_color(strong).shadow(ring(strong)))
    .h_auto()
    .hover(move |style| style.bg(wash))
    .max_w_full()
    .px(ui::gap::ROW)
    .rounded(ui::corner::BOX)
    .text_color(palette.text)
    .whitespace_normal()
    .child(
      // This is as tall as a field, and covers the edge. The part itself has no height, so that a long name can wrap.
      div()
        .flex()
        .items_center()
        .min_h(scaled(44.0))
        .min_w(px(0.0))
        .my(px(-1.0))
        .py(ui::gap::TIGHT)
        .child(div().min_w(px(0.0)).child(picked)),
    )
    .child(arrows("▼", palette.muted))
}

/// A second line inside the edge. It takes no room, so the text stays where it is.
pub fn ring(color: Rgba) -> Vec<BoxShadow> {
  vec![BoxShadow {
    blur_radius: px(0.0),
    color: color.into(),
    inset: true,
    offset: point(px(0.0), px(0.0)),
    // gpui counts from the outside of the edge, which takes the first pixel.
    spread_radius: px(2.0),
  }]
}

/// What a form says beside its buttons, such as "Not saved yet". A pen stands before that.
pub fn status(id: impl Into<ElementId>, text: impl Into<SharedString>, is_unsaved: bool, color: Rgba) -> Stateful<Div> {
  let text = text.into();
  div()
    .id(id)
    .aria_label(text.clone())
    .role(Role::Status)
    .text_color(color)
    .child(ui::signs::status(text, is_unsaved))
}

/// A field of many lines, as tall as `height` at the normal size of text.
pub fn text_area(
  input: &Entity<TextareaState>,
  label: impl Into<SharedString>,
  height: f32,
  palette: &Palette,
) -> Frame<TextareaState> {
  bare(input, palette).child(
    Textarea::new(input)
      .appearance(false)
      .aria_label(label)
      .h(scaled(height))
      .line_height(relative(1.4))
      .min_h(px(height))
      .text_size(ui::text::TEXT),
  )
}

/// A field of one line. The label is what a screen reader says.
pub fn text_input(
  input: &Entity<InputState>,
  label: impl Into<SharedString>,
  is_locked: bool,
  palette: &Palette,
) -> Frame<InputState> {
  let line = Input::new(input)
    .appearance(false)
    .aria_label(label)
    .disabled(is_locked)
    .px(ui::gap::ROW)
    .text_size(ui::text::TEXT);
  // `Input::h` is for many lines alone.
  frame(input, palette).child(Styled::h(line, relative(1.0)))
}

fn bare<T: Focusable>(input: &Entity<T>, palette: &Palette) -> Frame<T> {
  Frame {
    frame: div()
      .bg(palette.ground)
      .border_1()
      .min_w(px(0.0))
      .rounded(ui::corner::BOX),
    input: input.clone(),
    is_wrong: false,
    palette: *palette,
  }
}
