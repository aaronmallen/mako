//! Rows of tabs. `Tabs` is the row above a page that shows one part of itself at a time, and looks like a group of
//! choices. `pills` is the row of a box that holds more than one graph or panel. Both answer the same keys.

use gpui_kit::{
  App, Context, CursorStyle, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role,
  SharedString, Stateful, StatefulInteractiveElement, Styled, TestSupportExt, Window, div, prelude::FluentBuilder, px,
  relative,
};

use super::{
  button::pressed,
  choices::{choice, choices},
  icon::{Icon, LARGE, icon},
};
use crate::{
  palette::Palette,
  ui::{self, scaled},
};

/// What a tab says of the part behind it.
pub struct Tab<T> {
  pub count: Option<usize>,
  pub id: T,
  /// Whether a form in the part holds something that is not saved. That counts over `look`.
  pub is_unsaved: bool,
  /// What needs somebody there, such as "needs a look".
  pub look: Option<&'static str>,
  pub name: &'static str,
}

impl<T> Tab<T> {
  pub const fn new(id: T, name: &'static str) -> Self {
    Self {
      count: None,
      id,
      is_unsaved: false,
      look: None,
      name,
    }
  }

  /// The mark after the name, and what a screen reader says for it.
  const fn mark(&self) -> Option<(&'static str, &'static str)> {
    match self.look {
      _ if self.is_unsaved => Some(("✎", "not saved yet")),
      Some(words) => Some(("!", words)),
      None => None,
    }
  }

  fn spoken(&self) -> String {
    let count = self.count.map(|count| format!(", {count}")).unwrap_or_default();
    let mark = self.mark().map(|(_, words)| format!(", {words}")).unwrap_or_default();
    format!("{}{count}{mark}", self.name)
  }
}

/// Which tab of a page is open, and the keyboard on it.
pub struct Tabs<T> {
  chosen: T,
  focus: FocusHandle,
}

impl<T: Copy + PartialEq + 'static> Tabs<T> {
  pub fn new(chosen: T, cx: &App) -> Self {
    Self {
      chosen,
      focus: cx.focus_handle().tab_index(0).tab_stop(true),
    }
  }

  pub const fn chosen(&self) -> T {
    self.chosen
  }

  pub const fn open(&mut self, tab: T) {
    self.chosen = tab;
  }

  /// The tab that this key leads to. The keyboard has to be on the row.
  pub fn next(&self, key: &str, all: &[T], window: &Window) -> Option<T> {
    next(key, all, self.chosen).filter(|_| self.focus.is_focused(window))
  }

  /// Opens the tab that this key leads to, and says whether it leads to any.
  pub fn press(&mut self, key: &str, all: &[T], window: &Window) -> bool {
    let next = self.next(key, all, window);
    self.chosen = next.unwrap_or(self.chosen);
    next.is_some()
  }

  /// Draws the row for the page with this name. `open` opens a tab that somebody clicks, as `show` does.
  pub fn row<V: 'static>(
    &self,
    page: &'static str,
    tabs: Vec<Tab<T>>,
    open: fn(&mut V, T, &mut Window, &mut Context<V>),
    palette: &Palette,
    cx: &Context<V>,
  ) -> impl IntoElement + use<T, V> {
    let tabs = tabs.into_iter().map(|tab| {
      let (id, is_on) = (tab.id, tab.id == self.chosen);
      let part = choice(
        SharedString::from(format!("{page}-tab-{}", tab.name)),
        tab.name,
        is_on,
        palette,
      );
      told(part, &tab, is_on)
        .on_click(cx.listener(move |view, _, window, cx| open(view, id, window, cx)))
        .test_support()
        .when(is_on, |part| part.track_focus(&self.focus))
    });
    list(
      choices(tabs, false, palette).id(SharedString::from(format!("{page}-tabs"))),
      page,
    )
    .self_start()
    .test_support()
  }

  /// Opens a tab and gives it the keyboard.
  pub fn show<V: 'static>(&mut self, tab: T, window: &mut Window, cx: &mut Context<V>) {
    self.chosen = tab;
    window.focus(&self.focus, cx);
    cx.notify();
  }
}

/// The half of a pill that takes a dragged `D`. It marks the edge where that one lands.
pub fn landing<D: 'static>(is_after: bool, palette: &Palette) -> Div {
  let accent = palette.accent;
  div()
    .absolute()
    .bottom_0()
    .drag_over::<D>(move |style, _, _, _| {
      let style = style.border_color(accent);
      if is_after {
        style.border_r(px(4.0))
      } else {
        style.border_l(px(4.0))
      }
    })
    .top_0()
    .w(relative(0.5))
    .map(|half| if is_after { half.right_0() } else { half.left_0() })
}

/// What the pointer shows of a tab or a panel on its way to another place. The caller sets the font, since this stands
/// outside the page.
pub fn moving(sign: &'static Icon, name: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .bg(palette.wash)
    .border_1()
    .border_color(palette.accent)
    .cursor(CursorStyle::ClosedHand)
    .flex()
    .gap(ui::gap::WORD)
    .items_center()
    .opacity(0.9)
    .px(ui::gap::GROUP)
    .py(ui::gap::WORD)
    .rounded(ui::corner::FULL)
    .text_color(palette.accent_ink)
    .text_size(ui::text::BUTTON)
    .child(icon(sign, LARGE, palette.accent_ink))
    .child(name.into())
}

/// The tab that this key leads to from the chosen one. A row with one tab has no other.
pub fn next<T: Copy + PartialEq>(key: &str, all: &[T], chosen: T) -> Option<T> {
  if all.len() < 2 {
    return None;
  }
  let at = all.iter().position(|tab| *tab == chosen).unwrap_or_default();
  let to = match key {
    "end" => all.len() - 1,
    "home" => 0,
    "left" => (at + all.len() - 1) % all.len(),
    "right" => (at + 1) % all.len(),
    _ => return None,
  };
  Some(all[to])
}

/// The name of a page in the header. The caller sets the room at its sides, and adds a mark when the page needs a look.
pub fn page(name: &'static str, is_open: bool, palette: &Palette) -> Stateful<Div> {
  let (strong, wash) = (palette.strong, palette.wash);
  pressed(name, name, palette)
    .aria_selected(is_open)
    .role(Role::Tab)
    .rounded(ui::corner::FULL)
    .map(|part| {
      if is_open {
        part.bg(palette.soft()).text_color(strong)
      } else {
        part
          .hover(move |style| style.bg(wash).text_color(strong))
          .text_color(palette.muted)
      }
    })
    .child(name)
}

/// One tab of a graph or a panel, to put in `pills`. Without its name it is an icon, and its tip says the name. The
/// caller adds what a drag and a click do, and its click gives the keyboard to `focus`.
pub fn pill<T>(
  id: impl Into<ElementId>,
  tab: &Tab<T>,
  sign: &'static Icon,
  has_name: bool,
  is_chosen: bool,
  focus: &FocusHandle,
  palette: &Palette,
) -> Stateful<Div> {
  let wash = palette.wash;
  let (ink, pointed) = if is_chosen {
    (palette.accent_ink, palette.accent_ink)
  } else {
    (palette.muted, palette.text)
  };
  let part = pressed(id, tab.name, palette)
    .cursor(CursorStyle::OpenHand)
    .h(scaled(50.0))
    .hover(move |style| style.bg(wash).text_color(pointed))
    .min_h(px(50.0))
    .px(ui::gap::TIGHT)
    .relative()
    .rounded(ui::corner::FULL)
    .text_color(ink)
    .when(is_chosen, |part| part.bg(wash))
    .child(icon(sign, LARGE, None))
    .map(|part| {
      if has_name {
        part.flex_1().min_w(palette.text_width(110.0)).child(tab.name)
      } else {
        part
          .flex_none()
          .min_w(px(56.0))
          .tooltip(ui::tooltip(format!("{}. Drag to move it", tab.name), palette))
          .w(scaled(56.0))
      }
    });
  // The keyboard stops once in each row, as in `Tabs`.
  told(part, tab, is_chosen).track_focus(&focus.clone().tab_stop(is_chosen))
}

/// The row of `pill`s at the top of a box. Their fill stays clear of its round corners.
pub fn pills<P: IntoElement>(
  id: impl Into<ElementId>,
  label: &'static str,
  pills: impl IntoIterator<Item = P>,
) -> Stateful<Div> {
  list(div().id(id), label)
    .flex()
    .flex_wrap()
    .gap(ui::gap::TIGHT)
    .pt(ui::gap::WORD)
    .px(ui::gap::WORD)
    .relative()
    .children(pills)
}

fn list(row: Stateful<Div>, label: &'static str) -> Stateful<Div> {
  row.aria_label(label).role(Role::TabList)
}

/// Adds the count and the mark to a tab, and says it to a screen reader. Both have the color of the name, since the
/// colors of a state are hard to read on the frame of `Tabs` in Mako Light.
fn told<T>(part: Stateful<Div>, tab: &Tab<T>, is_chosen: bool) -> Stateful<Div> {
  part
    .aria_label(tab.spoken())
    .aria_selected(is_chosen)
    .role(Role::Tab)
    .tab_stop(is_chosen)
    .children(tab.count.map(|count| count.to_string()))
    .children(tab.mark().map(|(mark, _)| ui::signs(mark)))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod next {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_goes_around_at_both_ends() {
      let to = |key, chosen| next(key, &[0, 1, 2], chosen);
      assert_eq!([to("left", 0), to("left", 2)], [Some(2), Some(1)]);
      assert_eq!([to("right", 2), to("right", 0)], [Some(0), Some(1)]);
      assert_eq!([to("home", 1), to("end", 1), to("up", 1)], [Some(0), Some(2), None]);
    }

    #[test]
    fn it_leaves_the_keys_alone_with_one_tab() {
      assert_eq!(
        ["end", "home", "left", "right"].map(|key| next(key, &[0], 0)),
        [None; 4]
      );
    }
  }

  mod tab {
    use super::*;

    mod spoken {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_says_the_count_and_the_mark() {
        let mut tab = Tab::new((), "Destinations");
        assert_eq!(tab.spoken(), "Destinations");
        tab.count = Some(0);
        assert_eq!(tab.spoken(), "Destinations, 0");
        tab.look = Some("needs a look");
        assert_eq!(tab.spoken(), "Destinations, 0, needs a look");
        tab.is_unsaved = true;
        assert_eq!(tab.spoken(), "Destinations, 0, not saved yet");
      }
    }
  }
}
