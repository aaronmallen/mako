//! The row of tabs above a page that shows one part of itself at a time.

use gpui_kit::{
  App, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, prelude::FluentBuilder, px,
};

use crate::{
  palette::Palette,
  ui::{choice, choices},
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

  /// Opens the tab that this key leads to from the chosen one, and says whether it leads to any. The keyboard has to be
  /// on the row.
  pub fn press(&mut self, key: &str, all: &[T], window: &Window) -> bool {
    if !self.focus.is_focused(window) {
      return false;
    }
    let at = all.iter().position(|tab| *tab == self.chosen).unwrap_or_default();
    let to = match key {
      "end" => all.len() - 1,
      "home" => 0,
      "left" => (at + all.len() - 1) % all.len(),
      "right" => (at + 1) % all.len(),
      _ => return false,
    };
    self.chosen = all[to];
    true
  }

  /// Draws the row for the page with this name. `of` finds these tabs in the view.
  pub fn row<V: 'static>(
    &self,
    page: &'static str,
    tabs: Vec<Tab<T>>,
    of: fn(&mut V) -> &mut Self,
    palette: &Palette,
    cx: &Context<V>,
  ) -> impl IntoElement + use<T, V> {
    let tabs = tabs.into_iter().map(|tab| {
      let is_on = tab.id == self.chosen;
      // The colors of a state are hard to read on this frame in Mako Light, so the mark has the color of the name.
      let ink = if is_on { palette.on_accent } else { palette.text };
      let id = tab.id;
      choice(
        SharedString::from(format!("{page}-tab-{}", tab.name)),
        tab.name,
        is_on,
        palette,
      )
      .aria_label(tab.spoken())
      .aria_selected(is_on)
      .gap(px(8.0))
      .on_click(cx.listener(move |view, _, window, cx| {
        let tabs = of(view);
        tabs.open(id);
        window.focus(&tabs.focus, cx);
        cx.notify();
      }))
      .role(Role::Tab)
      .tab_stop(is_on)
      .text_color(ink)
      .text_size(palette.text_size(20.0))
      .children(tab.count.map(|count| count.to_string()))
      .children(tab.mark().map(|(mark, _)| mark))
      .test_support()
      .when(is_on, |button| button.track_focus(&self.focus))
    });
    choices(tabs, false, palette)
      .id(SharedString::from(format!("{page}-tabs")))
      .aria_label(page)
      .role(Role::TabList)
      .self_start()
      .test_support()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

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
