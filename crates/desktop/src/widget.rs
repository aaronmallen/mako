use gpui_kit::{
  App, BoxShadow, Div, ElementId, FontWeight, InteractiveElement, MouseButton, ParentElement, Rgba, Role, SharedString,
  Stateful, StatefulInteractiveElement, Styled, Toggled, div, point, prelude::FluentBuilder, px, relative,
};

use crate::{
  icon::{Icon, arrow, gem, icon},
  palette::Palette,
};

/// The width of a character at the size of text of a page.
const CHARACTER: f32 = 8.0;
pub const PIXEL_FONT: &str = "Press Start 2P";
pub const TEXT_FONT: &str = "VT323";

/// Text on one line whose arrows are drawn as pixels, since the text font has none.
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

pub fn badge(palette: &Palette, text: impl Into<SharedString>, (edge, ink): (Rgba, Rgba)) -> Div {
  div()
    .border_1()
    .border_color(edge)
    .flex_none()
    .px(px(8.0))
    .py(px(2.0))
    .text_color(ink)
    .text_size(palette.text_size(17.0))
    .whitespace_nowrap()
    .child(text.into())
}

pub fn bar(percent: f64, palette: &Palette) -> Div {
  let share = (percent / 100.0).clamp(0.0, 1.0) as f32;
  div()
    .bg(palette.grid)
    .flex_1()
    .h(px(8.0))
    .min_w(px(0.0))
    .child(div().bg(palette.accent).h_full().w(relative(share)))
}

/// A flat 44 pixel button. The label is what a screen reader says. A click leaves the focus where it was.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let (label, ring) = (label.into(), palette.strong);
  div()
    .id(id)
    .aria_label(label)
    .bg(palette.ground)
    .border_2()
    .border_color(palette.line)
    .cursor_pointer()
    .flex()
    .flex_none()
    .focus_visible(move |style| style.border_color(ring))
    .gap(px(8.0))
    .h(scaled(44.0))
    .min_h(px(44.0))
    .items_center()
    .justify_center()
    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    .px(px(14.0))
    .role(Role::Button)
    .tab_index(0)
    .text_color(palette.text)
    .text_size(palette.text_size(19.0))
    .whitespace_nowrap()
}

pub fn count(text: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .bg(palette.wash)
    .px(px(8.0))
    .py(px(2.0))
    .text_color(palette.strong)
    .text_size(palette.text_size(17.0))
    .child(text.into())
}

/// A square button that shows a gem.
pub fn gem_button(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  color: Rgba,
  chosen: bool,
  palette: &Palette,
) -> Stateful<Div> {
  button(id, label, palette)
    .aria_toggled(toggled(chosen))
    .px(px(0.0))
    .w(scaled(44.0))
    .min_w(px(44.0))
    .when(chosen, |button| button.bg(palette.wash).border_color(palette.accent))
    .child(gem(18.0, color))
}

pub fn heading(text: impl Into<SharedString>, size: f32, palette: &Palette) -> Div {
  div()
    .when(!palette.face.plain_titles, |title| title.font_family(PIXEL_FONT))
    .when(palette.face.plain_titles, strong)
    .line_height(relative(1.5))
    .text_color(palette.strong)
    .text_size(if palette.face.plain_titles {
      palette.text_size(size * 1.5)
    } else {
      scaled(size)
    })
    .child(text.into())
}

/// A button that looks like underlined text.
pub fn link(id: String, label: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let label = label.into();
  button(SharedString::from(id), label.clone(), palette)
    .bg(palette.panel)
    .border_color(palette.panel)
    .px(px(0.0))
    .text_color(palette.accent_ink)
    .text_size(palette.text_size(18.0))
    .underline()
    .child(label)
}

/// A name, a bar and a value on one row.
pub fn meter(name: impl Into<SharedString>, percent: f64, value: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_wrap()
    .gap(px(12.0))
    .items_center()
    .child(
      div()
        .max_w(palette.text_width(180.0))
        .min_w(palette.text_width(80.0))
        .text_color(palette.muted)
        .child(name.into()),
    )
    .child(bar(percent, palette))
    .child(
      div()
        .flex_none()
        .min_w(palette.text_width(150.0))
        .text_right()
        .max_w_full()
        .child(value.into()),
    )
}

/// Opens a page in the browser.
pub fn open_page(url: &str, cx: &mut App) {
  #[cfg(test)]
  cx.default_global::<Opened>().0.push(url.to_owned());
  cx.open_url(url);
}

pub fn panel(palette: &Palette) -> Div {
  div()
    .bg(palette.panel)
    .border_2()
    .border_color(palette.line)
    .flex()
    .flex_col()
    .min_w(px(0.0))
    .shadow(shadow(palette))
}

pub fn panel_header(palette: &Palette) -> Div {
  div()
    .border_b_2()
    .border_color(palette.grid)
    .flex()
    .flex_wrap()
    .gap(px(12.0))
    .items_center()
    .px(px(20.0))
    .py(px(12.0))
}

pub fn panel_title(symbol: Option<&'static Icon>, text: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .flex()
    .gap(px(12.0))
    .items_center()
    .children(symbol.map(|symbol| icon(symbol, palette.accent_ink)))
    .child(heading(text, 13.0, palette))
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
  div().flex().flex_wrap().gap_x(px(CHARACTER)).children(parts)
}

/// Pixels in the design, at the window's text size.
pub fn scaled(pixels: f32) -> gpui_kit::Rems {
  gpui_kit::rems(pixels / 16.0)
}

/// One choice in a row of joined buttons.
pub fn segment(
  id: impl Into<ElementId>,
  label: impl Into<SharedString>,
  chosen: bool,
  is_last: bool,
  palette: &Palette,
) -> Stateful<Div> {
  let label = label.into();
  let ring = palette.strong;
  div()
    .id(id)
    .aria_label(label.clone())
    .aria_toggled(toggled(chosen))
    .cursor_pointer()
    .flex()
    .flex_none()
    .focus_visible(move |style| style.border_color(ring))
    .h(scaled(44.0))
    .min_h(px(44.0))
    .items_center()
    .justify_center()
    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    .px(px(14.0))
    .role(Role::Button)
    .tab_index(0)
    .text_color(if chosen { palette.on_accent } else { palette.muted })
    .text_size(palette.text_size(19.0))
    .when(chosen, |segment| segment.bg(palette.accent))
    .when(!is_last, |segment| segment.border_color(palette.line).border_r_2())
    .child(label)
}

/// The hard shadow of a panel.
pub fn shadow(palette: &Palette) -> Vec<BoxShadow> {
  vec![BoxShadow {
    blur_radius: px(0.0),
    color: palette.shadow.into(),
    inset: false,
    offset: point(px(4.0), px(4.0)),
    spread_radius: px(0.0),
  }]
}

pub fn strong(element: Div) -> Div {
  element.font_weight(FontWeight::BOLD)
}

/// Text that leads to another place.
pub fn text_link(id: impl Into<ElementId>, text: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let (text, ring) = (text.into(), palette.strong);
  div()
    .id(id)
    .aria_label(text.clone())
    .cursor_pointer()
    .focus_visible(move |style| style.text_color(ring))
    .role(Role::Link)
    .tab_index(0)
    .text_color(palette.accent_ink)
    .underline()
    .child(text)
}

pub const fn toggled(on: bool) -> Toggled {
  if on { Toggled::True } else { Toggled::False }
}

/// The pages that opened in the browser.
#[cfg(test)]
#[derive(Default)]
pub struct Opened(pub Vec<String>);

#[cfg(test)]
impl gpui_kit::Global for Opened {}
