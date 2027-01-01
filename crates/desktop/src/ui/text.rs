//! The sizes of text, by what the text is for. Each grows with the text size that the user picked.

use gpui_kit::{Rems, rems};

/// A badge, a count or the scale of a graph.
pub const BADGE: Rems = pixels(13.6);
/// The name of a button, a tab or a choice.
pub const BUTTON: Rems = pixels(15.2);
/// Code in a block of its own, in a font whose letters all have one width.
pub const CODE: Rems = pixels(15.0);
/// A number that stands out, such as the value in the header of a graph.
pub const FIGURE: Rems = pixels(20.8);
/// The headings in a text that somebody wrote, from the first level to the sixth.
pub const HEADINGS: [Rems; 6] = [
  pixels(22.4),
  pixels(19.2),
  pixels(17.6),
  pixels(16.8),
  pixels(16.8),
  pixels(16.8),
];
/// A hint, a label or a line that explains.
pub const HINT: Rems = pixels(14.4);
/// The title of a page.
pub const PAGE_TITLE: Rems = pixels(21.6);
/// Normal text.
pub const TEXT: Rems = pixels(16.0);
/// The title of a section.
pub const TITLE: Rems = pixels(15.6);

/// The size in the design, which is that of a window at the normal text size.
const fn pixels(size: f32) -> Rems {
  rems(size / 16.0)
}
