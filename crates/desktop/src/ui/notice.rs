//! A box that says what happened or what is wrong, and what to do about it.

use gpui_kit::{
  Div, ElementId, InteractiveElement, IntoElement, ParentElement, Rgba, Role, SharedString, Stateful,
  StatefulInteractiveElement, Styled, div, relative,
};

use super::{gap, section::boxed};
use crate::palette::Palette;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
  Bad,
  #[cfg_attr(
    not(test),
    expect(dead_code, reason = "the notices that need it move here with their screens")
  )]
  Good,
  Plain,
  Warning,
}

impl Tone {
  const fn edge(self, palette: &Palette) -> Rgba {
    match self {
      Self::Plain => palette.line,
      _ => self.ink(palette),
    }
  }

  const fn ink(self, palette: &Palette) -> Rgba {
    match self {
      Self::Bad => palette.bad,
      Self::Good => palette.good,
      Self::Plain => palette.strong,
      Self::Warning => palette.warn,
    }
  }
}

/// The buttons at the foot of a notice.
pub fn buttons(buttons: impl IntoIterator<Item = impl IntoElement>) -> Div {
  div().flex().flex_wrap().gap(gap::WORD).children(buttons)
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

/// A line about something that goes on by itself. Its edge is dashed.
pub fn waiting(id: impl Into<ElementId>, text: impl Into<SharedString>, palette: &Palette) -> Stateful<Div> {
  let text = text.into();
  boxed(palette.line, palette)
    .id(id)
    .aria_label(text.clone())
    .border_dashed()
    .line_height(relative(1.4))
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
