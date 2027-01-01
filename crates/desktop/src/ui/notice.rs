//! A box that says what happened or what is wrong, and what to do about it.

use gpui_kit::{
  Div, ElementId, InteractiveElement, IntoElement, ParentElement, Rgba, Role, SharedString, Stateful,
  StatefulInteractiveElement, Styled, div, px, relative,
};

use super::{
  corner, gap,
  section::{boxed, dashed_box},
};
use crate::palette::Palette;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
  /// It asks something that is no fault.
  Ask,
  Bad,
  Good,
  Plain,
  Warning,
}

impl Tone {
  const fn edge(self, palette: &Palette) -> Rgba {
    match self {
      Self::Ask => palette.accent,
      Self::Plain => palette.line,
      _ => self.ink(palette),
    }
  }

  pub(super) const fn ink(self, palette: &Palette) -> Rgba {
    match self {
      Self::Ask | Self::Plain => palette.strong,
      Self::Bad => palette.bad,
      Self::Good => palette.good,
      Self::Warning => palette.warn,
    }
  }
}

/// The box under the header that tells of an update. It is as wide as the window leaves, and its parts wrap.
pub fn banner(palette: &Palette) -> Div {
  under_header(div())
    .bg(palette.wash)
    .flex_wrap()
    .gap_x(gap::GROUP)
    .gap_y(gap::WORD)
    .px(gap::EDGE)
    .py(px(10.0))
    .rounded(corner::SECTION)
}

/// The box under the header that stays while somebody edits a page, with its state and the button that saves. Its parts
/// wrap.
pub fn bar(palette: &Palette) -> Div {
  under_header(boxed(palette.line, palette))
    .flex_row()
    .flex_wrap()
    .gap_x(gap::GROUP)
    .gap_y(gap::WORD)
}

/// The buttons at the foot of a notice.
pub fn buttons(buttons: impl IntoIterator<Item = impl IntoElement>) -> Div {
  div().flex().flex_wrap().gap(gap::WORD).children(buttons)
}

/// Something to type in a terminal. A long one wraps.
pub fn command(text: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .bg(palette.ground)
    .max_w_full()
    .min_w(px(0.0))
    .px(gap::ROW)
    .py(gap::TIGHT)
    .rounded(corner::BADGE)
    .text_color(palette.text)
    .child(text.into())
}

/// A box that says in one line how many things fall short, with the link that shows each of them. Those go in as
/// children, one `reason` each.
pub fn folded(title: impl IntoElement, link: impl IntoElement, palette: &Palette) -> Div {
  boxed(palette.grid, palette)
    .gap(gap::WORD)
    .line_height(relative(1.4))
    .py(gap::WORD)
    .child(
      div()
        .flex()
        .flex_wrap()
        .gap_x(gap::ROW)
        .items_center()
        .child(title)
        .child(link),
    )
}

/// A notice that a screen reader reads out at once. What else it holds goes in as children, and its buttons last.
pub fn notice(
  id: impl Into<ElementId>,
  tone: Tone,
  title: impl Into<SharedString>,
  lines: impl IntoIterator<Item = impl Into<SharedString>>,
  palette: &Palette,
) -> Stateful<Div> {
  let title = title.into();
  let lines: Vec<SharedString> = lines.into_iter().map(Into::into).collect();
  boxed(tone.edge(palette), palette)
    .id(id)
    .aria_label(format!("{title}. {}", lines.join(" ")))
    .gap(gap::WORD)
    .line_height(relative(1.4))
    .role(Role::Alert)
    .child(heading(tone, title, palette))
    .children(lines.into_iter().map(|line| div().child(line)))
}

/// A name, and why it falls short. The reason goes under the name when both do not fit.
pub fn reason(name: impl Into<SharedString>, why: impl IntoElement, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_wrap()
    .gap_x(gap::ROW)
    .pb(gap::WORD)
    .child(div().max_w_full().text_color(palette.strong).child(name.into()))
    .child(
      div()
        .flex_1()
        .max_w_full()
        .min_w(palette.text_width(280.0))
        .text_color(palette.muted)
        .child(why),
    )
}

/// A notice under the header, above the page. The caller adds the button that closes it.
pub fn strip(
  tone: Tone,
  title: impl Into<SharedString>,
  lines: impl IntoIterator<Item = impl Into<SharedString>>,
  palette: &Palette,
) -> Div {
  under_header(boxed(tone.edge(palette), palette))
    .flex_row()
    .gap(gap::GROUP)
    .child(
      words(tone, title, palette)
        .children(lines.into_iter().map(|line| div().child(line.into())))
        .flex_1()
        .min_w(px(0.0)),
    )
}

/// A line about something that goes on by itself. Its edge is dashed.
pub fn waiting(id: impl Into<ElementId>, text: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let text = text.into();
  dashed_box(palette)
    .id(id)
    .aria_label(text.clone())
    .gap(gap::WORD)
    .role(Role::Status)
    .child(text)
}

/// The title of a notice that is a row of a section, with room for its lines.
pub fn words(tone: Tone, title: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_col()
    .gap(gap::TIGHT)
    .line_height(relative(1.4))
    .child(heading(tone, title.into(), palette))
}

fn heading(tone: Tone, title: SharedString, palette: &Palette) -> Div {
  div().text_color(tone.ink(palette)).child(title)
}

/// Places a box under the header, as far from the sides as the sections of the page.
fn under_header(part: Div) -> Div {
  part.flex().flex_none().items_center().mt(gap::WORD).mx(gap::SECTION)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod notice {
    use gpui_kit::px;
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_has_a_thin_edge_in_the_color_of_its_tone() {
      let palette = Palette::dark();
      let tones = [
        (Tone::Ask, palette.accent),
        (Tone::Bad, palette.bad),
        (Tone::Good, palette.good),
        (Tone::Plain, palette.line),
        (Tone::Warning, palette.warn),
      ];

      for (tone, color) in tones {
        let mut notice = notice("notice", tone, "Title", ["A line"], &palette);
        let style = notice.style();

        assert_eq!(style.border_color, Some(color.into()), "{tone:?}");
        assert_eq!(style.border_widths.left, Some(px(1.0).into()), "{tone:?}");
      }
    }
  }
}
