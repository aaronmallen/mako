#![expect(dead_code, reason = "the parts that use these gaps come with the next changes")]
//! The space between parts, and inside them. It does not grow with the text.

use gpui_kit::{Pixels, px};

/// From the left and the right edge of a box or a table to its content.
pub const EDGE: Pixels = px(20.0);
/// Between the groups of one section, such as two fields of a form.
pub const GROUP: Pixels = px(16.0);
/// Between the parts of one row, such as a title and its buttons.
pub const ROW: Pixels = px(12.0);
/// Between two sections of a page.
pub const SECTION: Pixels = px(24.0);
/// Between two lines or two choices that belong together.
pub const TIGHT: Pixels = px(4.0);
/// Between an icon and its word, or between two buttons.
pub const WORD: Pixels = px(8.0);
