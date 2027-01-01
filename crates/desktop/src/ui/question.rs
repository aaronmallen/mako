//! A question that waits for an answer, such as what to do with words that are not saved.

use gpui_kit::{
  App, Div, ElementId, FocusHandle, InteractiveElement, ParentElement, Role, SharedString, Stateful,
  StatefulInteractiveElement, Styled, Window, div, relative,
};

use super::{gap, layer, notice::Tone};
use crate::{format::sentence, palette::Palette};

/// Where the keyboard is while a question waits, and where it goes after the answer.
pub struct Asking {
  answer: FocusHandle,
  before: Option<FocusHandle>,
}

impl Asking {
  pub fn new(cx: &App) -> Self {
    Self {
      answer: cx.focus_handle().tab_index(0).tab_stop(true),
      before: None,
    }
  }

  /// The keyboard on the button that changes nothing. Give it to that one with `track_focus`.
  pub const fn answer(&self) -> &FocusHandle {
    &self.answer
  }

  /// Takes the keyboard when the question comes.
  pub fn ask(&mut self, window: &mut Window, cx: &mut App) {
    if !self.answer.is_focused(window) {
      self.before = window.focused(cx);
    }
    window.focus(&self.answer, cx);
  }

  /// Gives the keyboard back to what had it before the question. An answer that leads elsewhere calls this first.
  pub fn end(&mut self, window: &mut Window, cx: &mut App) {
    if let Some(before) = self.before.take() {
      window.focus(&before, cx);
    }
  }
}

/// A question that a screen reader reads out. What else it shows goes in as children, and its `notice::buttons` last.
pub fn question(
  id: impl Into<ElementId>,
  tone: Tone,
  title: impl Into<SharedString>,
  lines: impl IntoIterator<Item = impl Into<SharedString>>,
  palette: &Palette,
) -> Stateful<Div> {
  let title = title.into();
  let lines: Vec<SharedString> = lines.into_iter().map(Into::into).collect();
  layer::surface(palette)
    .id(id)
    .aria_label(format!("{} {}", sentence(&title), lines.join(" ")))
    .gap(gap::WORD)
    .line_height(relative(1.4))
    .px(gap::EDGE)
    .py(gap::GROUP)
    .role(Role::AlertDialog)
    .child(div().text_color(tone.ink(palette)).child(title))
    .children(lines.into_iter().map(|line| div().child(line)))
}
