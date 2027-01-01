//! The sizes of text, by what the text is for. Each grows with the text size that the user picked.

use gpui_kit::{FontWeight, Rems, Styled};

use super::scaled;

/// A badge, a count or the scale of a graph.
pub const BADGE: Rems = scaled(13.6);
/// The name of the app in the header.
pub const BRAND: Rems = scaled(19.2);
/// The name of a button, a tab or a choice.
pub const BUTTON: Rems = scaled(15.2);
/// Code in a block of its own, in a font whose letters all have one width.
const CODE: Rems = scaled(15.0);
/// A number that stands out, such as the value in the header of a graph.
pub const FIGURE: Rems = scaled(20.8);
/// The headings in a text that somebody wrote, from the first level to the sixth.
const HEADINGS: [Rems; 6] = [
  scaled(22.4),
  scaled(19.2),
  scaled(17.6),
  scaled(16.8),
  scaled(16.8),
  scaled(16.8),
];
/// A hint, a label or a line that explains.
pub const HINT: Rems = scaled(14.4);
/// The title of a page.
pub const PAGE_TITLE: Rems = scaled(21.6);
/// Normal text.
pub const TEXT: Rems = scaled(16.0);
/// The title of a section.
pub const TITLE: Rems = scaled(15.6);

/// Gives text the size of what it is for. A screen takes its sizes from here and sets none itself.
pub trait TextRole: Styled + Sized {
  fn text_badge(self) -> Self {
    self.text_size(BADGE)
  }

  fn text_brand(self) -> Self {
    self.text_size(BRAND)
  }

  fn text_button(self) -> Self {
    self.text_size(BUTTON)
  }

  fn text_code(self) -> Self {
    self.text_size(CODE)
  }

  fn text_figure(self) -> Self {
    self.text_size(FIGURE)
  }

  /// A heading of this level, from 1, in a text that somebody wrote.
  fn text_heading(self, level: usize) -> Self {
    self.text_size(HEADINGS[level.clamp(1, HEADINGS.len()) - 1])
  }

  fn text_hint(self) -> Self {
    self.text_size(HINT)
  }

  fn text_normal(self) -> Self {
    self.text_size(TEXT)
  }
}

impl<T: Styled> TextRole for T {}

/// Bold text, such as a value beside its name.
pub fn strong<T: Styled>(text: T) -> T {
  text.font_weight(FontWeight::BOLD)
}
