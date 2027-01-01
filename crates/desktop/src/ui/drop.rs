//! Where a dragged part can land: the places over a box, and the mark on a head that takes it too.

use gpui_kit::{
  AnyElement, App, Bounds, Canvas, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, Rgba,
  ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, size,
};

use super::{corner, gap, text};
use crate::palette::Palette;

/// What lies over a part while its places show. It is a whole section, or only the foot of one that has tabs at its top.
pub fn cover(is_whole: bool, palette: &Palette) -> Div {
  let cover = div()
    .absolute()
    .bg(palette.panel)
    .inset_0()
    .overflow_hidden()
    .rounded_b(corner::SECTION);
  if is_whole {
    cover.rounded_t(corner::SECTION)
  } else {
    cover
  }
}

/// The dashed edge inside the head of a box that takes a drop. The head needs `relative()`.
pub fn edge(palette: &Palette) -> Div {
  div()
    .absolute()
    .border_1()
    .border_color(palette.accent)
    .border_dashed()
    .inset(px(2.0))
    .rounded(corner::SECTION)
}

/// Lays the places over the part that they stand in, as far as the page shows it. So they stay in view in a box that is
/// taller than the window.
pub fn in_view(places: Div, page: &ScrollHandle) -> Canvas<AnyElement> {
  let page = page.clone();
  let lay = move |area: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
    let area = shown(area, page.bounds());
    let places = div().h(area.size.height).w(area.size.width).child(places.size_full());
    let mut places = places.into_any_element();
    places.prepaint_as_root(area.origin, area.size.into(), window, cx);
    places
  };
  canvas(lay, |_, mut places, window, cx| places.paint(window, cx))
    .absolute()
    .inset_0()
}

/// One place that takes a dragged `D`, or that says why it does not. The caller adds the drop only to one that is open.
pub fn zone<D: 'static>(
  id: impl Into<ElementId>,
  words: impl Into<SharedString>,
  is_open: bool,
  palette: &Palette,
) -> Stateful<Div> {
  let words = words.into();
  let (edge, fill, ink) = if is_open {
    (palette.accent, palette.wash, palette.accent_ink)
  } else {
    (palette.line, palette.ground, palette.muted)
  };
  let lit = palette.wash.blend(Rgba {
    a: 0.3,
    ..palette.accent
  });
  let zone = div()
    .id(id)
    .aria_label(words.clone())
    .bg(fill)
    .border_1()
    .border_color(edge)
    .border_dashed()
    .flex()
    .items_center()
    .justify_center()
    .min_w(px(0.0))
    .overflow_hidden()
    .p(gap::TIGHT)
    .rounded(corner::BOX)
    .text_center()
    .text_color(ink)
    .text_size(text::BUTTON)
    .whitespace_normal()
    .child(div().min_w(px(0.0)).w_full().child(words));
  if is_open {
    zone.drag_over::<D>(move |style, _, _, _| style.bg(lit))
  } else {
    zone
  }
}

/// The part of an area between the top and the foot of the page, a little away from an edge that cuts it.
fn shown(area: Bounds<Pixels>, page: Bounds<Pixels>) -> Bounds<Pixels> {
  let top = area.top().max(page.top() + gap::WORD);
  let bottom = area.bottom().min(page.bottom() - gap::WORD).max(top);
  Bounds::new(point(area.left(), top), size(area.size.width, bottom - top))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod shown {
    use pretty_assertions::assert_eq;

    use super::*;

    fn between(top: f32, bottom: f32) -> Bounds<Pixels> {
      Bounds::new(point(px(24.0), px(top)), size(px(300.0), px(bottom - top)))
    }

    #[test]
    fn it_has_no_height_outside_the_page() {
      let page = between(50.0, 800.0);
      assert_eq!(shown(between(-400.0, -100.0), page).size.height, px(0.0));
      assert_eq!(shown(between(900.0, 1200.0), page).size.height, px(0.0));
    }

    #[test]
    fn it_keeps_an_area_that_fits() {
      assert_eq!(
        shown(between(100.0, 400.0), between(50.0, 800.0)),
        between(100.0, 400.0)
      );
    }

    #[test]
    fn it_stays_clear_of_an_edge_that_cuts_the_area() {
      assert_eq!(
        shown(between(-300.0, 1500.0), between(50.0, 800.0)),
        between(58.0, 792.0)
      );
    }
  }
}
