#![expect(dead_code, reason = "the parts that use these sizes come with the next changes")]
//! The sizes of text, by what the text is for. Each grows with the text size that the user picked.

use gpui_kit::{Rems, rems};

/// A badge, a count or the scale of a graph.
pub const BADGE: Rems = pixels(13.6);
/// The name of a button, a tab or a choice.
pub const BUTTON: Rems = pixels(15.2);
/// A number that stands out, such as the value in the header of a graph.
pub const FIGURE: Rems = pixels(20.8);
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
