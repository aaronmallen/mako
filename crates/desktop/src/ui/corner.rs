#![expect(dead_code, reason = "the parts that use these corners come with the next changes")]
//! How round the corners of a part are.

use gpui_kit::{Pixels, px};

/// A badge.
pub const BADGE: Pixels = px(12.0);
/// A box or a field inside a section.
pub const BOX: Pixels = px(16.0);
/// A layer that floats above the page: a list, a hint or a window that opens.
pub const FLOATING: Pixels = px(18.0);
/// A button or a bar, whose ends are half circles.
pub const FULL: Pixels = px(9999.0);
/// A section of a page.
pub const SECTION: Pixels = px(28.0);
