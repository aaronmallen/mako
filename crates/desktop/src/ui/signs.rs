//! Text with arrows, heads and the pen. Few fonts have all of them, so each one is a drawing in place of its letter.

use gpui_kit::{
  App, Bounds, Div, Element, ElementId, GlobalElementId, HighlightStyle, InspectorElementId, LayoutId, ParentElement,
  Pixels, Rgba, SharedString, Styled, StyledText, TextLayout, Window, div, point, size,
};

use super::{
  gap,
  icon::{
    ARROW_DOWN, ARROW_LEFT, ARROW_OUT, ARROW_RIGHT, ARROW_UP, HEAD_DOWN, HEAD_LEFT, HEAD_RIGHT, HEAD_UP, Icon, PEN,
  },
};
use crate::widget::scaled;

/// The width of a character at the size of text of a page, in text with many digits.
const CHARACTER: f32 = 9.0;
/// The size of a drawing in text, next to the size of that text.
const SIZE: f32 = 1.15;
/// Keeps the room of a drawing in the line, and does not show. This dash is about as wide as a drawing.
const SPACE: char = '\u{2014}';

/// Text whose signs are drawings.
pub struct Signs {
  /// Each drawing, and the place of its letter in the text.
  drawings: Vec<(usize, &'static Icon)>,
  text: StyledText,
}

impl Signs {
  /// Draws one sign around the middle of the capitals of its line.
  // shortcut: gives the place in text that stands at the left, add the rest of the line once a screen centers such text.
  fn paint_sign(layout: &TextLayout, at: usize, drawing: &Icon, window: &mut Window) -> Option<()> {
    // The place after the letter, since the one before it can be the end of the line above.
    let end = layout.position_for_index(at + SPACE.len_utf8())?;
    let line = layout.line_layout_for_index(at)?;
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let fonts = window.text_system();
    let font = fonts.resolve_font(&style.font());
    let middle = point(
      end.x - fonts.layout_width(font, font_size, SPACE) / 2.0,
      end.y + (layout.line_height() + line.ascent() - line.descent() - fonts.cap_height(font, font_size)) / 2.0,
    );
    let edge = font_size * SIZE;
    drawing.paint(Bounds::centered_at(middle, size(edge, edge)), style.color, window);
    Some(())
  }
}

impl Element for Signs {
  type PrepaintState = ();
  type RequestLayoutState = ();

  fn id(&self) -> Option<ElementId> {
    None
  }

  fn paint(
    &mut self,
    id: Option<&GlobalElementId>,
    inspector: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    (): &mut (),
    (): &mut (),
    window: &mut Window,
    cx: &mut App,
  ) {
    self.text.paint(id, inspector, bounds, &mut (), &mut (), window, cx);
    if self.drawings.is_empty() {
      return;
    }
    let layout = self.text.layout();
    // Text that was cut short has lost its end.
    let shown = layout.text();
    for (at, drawing) in &self.drawings {
      if shown.get(*at..).is_some_and(|rest| rest.starts_with(SPACE)) {
        Self::paint_sign(layout, *at, drawing, window);
      }
    }
  }

  fn prepaint(
    &mut self,
    id: Option<&GlobalElementId>,
    inspector: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    (): &mut (),
    window: &mut Window,
    cx: &mut App,
  ) {
    self.text.prepaint(id, inspector, bounds, &mut (), window, cx);
  }

  fn request_layout(
    &mut self,
    id: Option<&GlobalElementId>,
    inspector: Option<&InspectorElementId>,
    window: &mut Window,
    cx: &mut App,
  ) -> (LayoutId, ()) {
    self.text.request_layout(id, inspector, window, cx)
  }

  fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
    None
  }
}

/// Text on one line in this color, with drawings for its signs.
pub fn arrows(text: impl Into<SharedString>, color: Rgba) -> Div {
  div().text_color(color).whitespace_nowrap().child(signs(text))
}

/// A line of text that breaks only between its parts. A part with a number has room for this many characters, so that a
/// new value moves nothing.
pub fn parts<const N: usize>(parts: [(String, u8); N], color: Rgba) -> Div {
  let parts = parts.map(|(text, room)| {
    div()
      .max_w_full()
      .min_w(scaled(f32::from(room) * CHARACTER))
      .text_color(color)
      .whitespace_normal()
      .child(signs(text))
  });
  div().flex().flex_wrap().gap_x(gap::WORD).children(parts)
}

/// Text with a drawing for each arrow, each head and the pen in it. It wraps and takes its color as other text does.
pub fn signs(text: impl Into<SharedString>) -> Signs {
  let text = text.into();
  let mut drawings = Vec::new();
  let mut shown = String::with_capacity(text.len());
  for letter in text.chars() {
    if let Some(drawing) = drawing(letter) {
      drawings.push((shown.len(), drawing));
      shown.push(SPACE);
    } else {
      shown.push(letter);
    }
  }
  let hidden = HighlightStyle {
    fade_out: Some(1.0),
    ..HighlightStyle::default()
  };
  let spaces: Vec<_> = drawings
    .iter()
    .map(|(at, _)| (*at..at + SPACE.len_utf8(), hidden))
    .collect();
  Signs {
    drawings,
    text: StyledText::new(shown).with_highlights(spaces),
  }
}

/// The line beside a button that saves. A pen stands before it while it says that something is not saved yet. What a
/// screen reader says has no pen.
pub fn status(text: impl Into<SharedString>, is_unsaved: bool) -> Signs {
  let text = text.into();
  signs(if is_unsaved { format!("✎ {text}").into() } else { text })
}

/// The drawing that stands in place of this letter.
const fn drawing(letter: char) -> Option<&'static Icon> {
  Some(match letter {
    '←' => &ARROW_LEFT,
    '↑' => &ARROW_UP,
    '→' => &ARROW_RIGHT,
    '↓' => &ARROW_DOWN,
    '↗' => &ARROW_OUT,
    '▲' => &HEAD_UP,
    '▶' => &HEAD_RIGHT,
    '▼' => &HEAD_DOWN,
    '◀' => &HEAD_LEFT,
    '✎' => &PEN,
    _ => return None,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  mod signs {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_has_a_drawing_for_each_arrow_each_head_and_the_pen() {
      let drawn = signs("←↑→↓↗▲▶▼◀✎").drawings;
      assert_eq!(drawn.len(), 10);
    }

    #[test]
    fn it_keeps_the_place_of_each_letter() {
      let text = signs("é ↓ 1 · ↑ 2");
      let places: Vec<_> = text.drawings.iter().map(|(at, _)| *at).collect();
      assert_eq!(places, [3, 12]);
    }

    #[test]
    fn it_leaves_all_other_text_alone() {
      assert!(signs("3 × 4, a - b").drawings.is_empty());
    }
  }

  mod status {
    use super::*;

    #[test]
    fn it_has_a_pen_only_while_something_is_not_saved() {
      let pen = status("Not saved yet", true).drawings;
      assert!(matches!(pen[..], [(0, drawing)] if std::ptr::eq(drawing, &PEN)));
      assert!(status("No changes", false).drawings.is_empty());
    }
  }
}
