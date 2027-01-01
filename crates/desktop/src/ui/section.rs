//! The sections of a page, and the boxes inside them.

use gpui_kit::{
  CursorStyle, Div, FontWeight, InteractiveElement, ParentElement, Rgba, SharedString, Stateful,
  StatefulInteractiveElement, Styled, div, px, relative,
};

use super::{
  corner, gap,
  icon::{Icon, LARGE, icon},
  scaled, text, tooltip,
};
use crate::palette::Palette;

/// A part of a section whose rows are drawn one by one, such as a long log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Piece {
  /// The end of the section. It is at least as tall as the round corners, so no row reaches them.
  Foot,
  Middle,
  Top,
}

/// A box inside a section, or a small one that stands by itself.
pub fn boxed(edge: Rgba, palette: &Palette) -> Div {
  div()
    .bg(palette.panel)
    .border_1()
    .border_color(edge)
    .flex()
    .flex_col()
    .min_w(px(0.0))
    .px(gap::EDGE)
    .py(gap::ROW)
    .rounded(corner::BOX)
}

/// A box with a dashed edge, for what is not there yet, how things stand, or something to start with.
pub fn dashed_box(palette: &Palette) -> Div {
  boxed(palette.line, palette).border_dashed().line_height(relative(1.4))
}

/// The head of a section whose graph or list begins right under it, so it has no line of its own. It is as tall without
/// `choices` as with them.
pub fn graph_header() -> Div {
  div()
    .flex()
    .flex_wrap()
    .gap_x(gap::ROW)
    .gap_y(gap::WORD)
    .items_center()
    .min_h(scaled(68.0))
    .px(gap::EDGE)
    .py(gap::WORD)
}

/// What moves a whole box: its title, or the icon alone. It has the color `wash` under the pointer, and a tip that says
/// so. The caller adds the drag.
pub fn handle(title: Stateful<Div>, hint: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let wash = palette.wash;
  title
    .cursor(CursorStyle::OpenHand)
    .hover(move |style| style.bg(wash))
    .rounded(corner::FULL)
    .tooltip(tooltip(hint, palette))
}

/// The title of a page, such as the name of a host.
pub fn page_title(text: impl Into<SharedString>, palette: &Palette) -> Div {
  bold(text.into(), palette).text_size(text::PAGE_TITLE)
}

/// A section. gpui cuts to a rectangle, so a child that fills an edge of it needs round corners of its own.
pub fn panel(palette: &Palette) -> Div {
  plain(palette).rounded(corner::SECTION)
}

pub fn panel_header(palette: &Palette) -> Div {
  div()
    .border_b_1()
    .border_color(palette.grid)
    .flex()
    .flex_wrap()
    .gap(gap::ROW)
    .items_center()
    .px(gap::EDGE)
    .py(gap::ROW)
}

pub fn panel_title(symbol: Option<&'static Icon>, text: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .flex()
    .gap(gap::ROW)
    .items_center()
    .children(symbol.map(|symbol| icon(symbol, LARGE, palette.accent_ink)))
    .child(title(text, palette))
}

/// One part of a section that is drawn in parts.
pub fn piece(piece: Piece, palette: &Palette) -> Div {
  match piece {
    // gpui makes no corner larger than half the height of its box. So the fill starts above the foot, which cuts it.
    Piece::Foot => div()
      .flex()
      .flex_col()
      .min_h(corner::SECTION)
      .min_w(px(0.0))
      .overflow_hidden()
      .relative()
      .child(
        div()
          .absolute()
          .bg(palette.panel)
          .bottom_0()
          .left_0()
          .right_0()
          .rounded_b(corner::SECTION)
          .top(-corner::SECTION),
      ),
    Piece::Middle => plain(palette),
    Piece::Top => plain(palette).rounded_t(corner::SECTION),
  }
}

/// The title of a section without its icon, such as that of a form.
pub fn title(text: impl Into<SharedString>, palette: &Palette) -> Div {
  bold(text.into(), palette).text_size(text::TITLE)
}

/// Gives what fills the top of a box the round corners of that box.
pub fn top<T: Styled>(part: T) -> T {
  part.rounded_t(corner::BOX)
}

/// A box for what is not Mako's own words, such as code or a diagram. It has the color of the page and no edge.
pub fn well(palette: &Palette) -> Div {
  div()
    .bg(palette.ground)
    .flex()
    .flex_col()
    .min_w(px(0.0))
    .rounded(corner::BOX)
}

fn bold(text: SharedString, palette: &Palette) -> Div {
  div()
    .font_weight(FontWeight::BOLD)
    .line_height(relative(1.5))
    .text_color(palette.strong)
    .child(text)
}

fn plain(palette: &Palette) -> Div {
  div().bg(palette.panel).flex().flex_col().min_w(px(0.0))
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The corners at the top left and the bottom left.
  fn corners(mut part: Div) -> [Option<gpui_kit::AbsoluteLength>; 2] {
    let corners = &part.style().corner_radii;
    [corners.top_left, corners.bottom_left]
  }

  fn round(corner: gpui_kit::Pixels) -> Option<gpui_kit::AbsoluteLength> {
    Some(corner.into())
  }

  mod panel {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_has_round_corners_and_no_edge_or_shadow() {
      let mut panel = panel(&Palette::dark());

      assert_eq!(panel.style().border_widths.left, None);
      assert_eq!(panel.style().box_shadow, None);
      assert_eq!(corners(panel), [round(px(28.0)); 2]);
    }
  }

  mod piece {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_is_square_where_the_next_part_follows() {
      let of = |place| corners(piece(place, &Palette::dark()));

      assert_eq!(of(Piece::Top), [round(corner::SECTION), None]);
      assert_eq!(of(Piece::Middle), [None, None]);
    }

    #[test]
    fn it_keeps_the_foot_as_tall_as_the_corners() {
      let mut foot = piece(Piece::Foot, &Palette::dark());

      assert_eq!(foot.style().min_size.height, Some(corner::SECTION.into()));
    }
  }
}
