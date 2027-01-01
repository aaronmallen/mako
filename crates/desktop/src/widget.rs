use gpui_kit::{App, Div, FontWeight, ParentElement, Rgba, Styled, div, px};

use crate::icon::arrow;
// The parts that moved to the design system. New code takes them from `ui`.
pub use crate::ui::{
  badge,
  bar::{bar, meter},
  button,
  section::{heading, panel, panel_header, panel_title},
  text_link,
};

/// The width of a character at the size of text of a page, in text with many digits.
const CHARACTER: f32 = 9.0;
/// The font that Mako brings.
pub const TEXT_FONT: &str = "Figtree";

/// Text on one line whose arrows are drawn as pixels.
pub fn arrows(text: &str, color: Rgba) -> Div {
  let mut line = div().flex().items_center().text_color(color).whitespace_nowrap();
  let mut plain = String::new();
  for character in text.chars() {
    match arrow(character, color) {
      Some(arrow) => line = line.child(std::mem::take(&mut plain)).child(arrow),
      None => plain.push(character),
    }
  }
  line.child(plain)
}

/// Opens a page in the browser.
pub fn open_page(url: &str, cx: &mut App) {
  #[cfg(test)]
  cx.default_global::<Opened>().0.push(url.to_owned());
  cx.open_url(url);
}

/// A line of text that breaks only between its parts. A part with a number has room for this many characters, so that a
/// new value moves nothing.
pub fn parts<const N: usize>(parts: [(String, u8); N], color: Rgba) -> Div {
  let parts = parts.map(|(text, room)| {
    let has_arrow = text.chars().any(|character| arrow(character, color).is_some());
    // Words on a line with an arrow do not wrap.
    let part = if has_arrow {
      arrows(&text, color)
    } else {
      div().text_color(color).child(text)
    };
    part
      .min_w(scaled(f32::from(room) * CHARACTER))
      .max_w_full()
      .whitespace_normal()
  });
  div().flex().flex_wrap().gap_x(px(8.0)).children(parts)
}

/// Pixels in the design, at the window's text size.
pub fn scaled(pixels: f32) -> gpui_kit::Rems {
  gpui_kit::rems(pixels / 16.0)
}

pub fn strong(element: Div) -> Div {
  element.font_weight(FontWeight::BOLD)
}

/// The pages that opened in the browser.
#[cfg(test)]
#[derive(Default)]
pub struct Opened(pub Vec<String>);

#[cfg(test)]
impl gpui_kit::Global for Opened {}
