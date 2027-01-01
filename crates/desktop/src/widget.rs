use gpui_kit::{App, Div, FontWeight, Styled};

// The parts that moved to the design system. New code takes them from `ui`.
pub use crate::ui::{
  badge,
  bar::{bar, meter},
  button,
  section::{heading, panel, panel_header, panel_title},
  signs::{arrows, parts},
  text_link,
};

/// The font that Mako brings.
pub const TEXT_FONT: &str = "Figtree";

/// Opens a page in the browser.
pub fn open_page(url: &str, cx: &mut App) {
  #[cfg(test)]
  cx.default_global::<Opened>().0.push(url.to_owned());
  cx.open_url(url);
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
