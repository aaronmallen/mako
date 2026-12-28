//! Where the focus can be in a list whose items another Mako can remove at any time.

use std::{cell::Cell, collections::HashMap, rc::Rc};

use gpui_kit::{App, FocusHandle, Window};
use mako_model::{Item, ItemId};

/// The rows of a list, by their items.
pub struct Rows {
  /// The items that went away since the report before, each with the one that comes after it.
  gone: Vec<(Row, Option<ItemId>)>,
  /// The row that the page scrolls to, until it did.
  reveal: Option<(ItemId, Rc<Cell<bool>>)>,
  rows: HashMap<ItemId, Row>,
  title: FocusHandle,
}

impl Rows {
  pub fn new(cx: &App) -> Self {
    Self {
      gone: Vec::new(),
      reveal: None,
      rows: HashMap::new(),
      title: cx.focus_handle(),
    }
  }

  /// Where the focus goes once this item is removed.
  pub fn after<T>(&self, items: &[Item<T>], id: ItemId) -> &FocusHandle {
    let at = items.iter().position(|item| item.id() == id).unwrap_or_default();
    let next = items.get(at + 1).or_else(|| items.get(at.checked_sub(1)?));
    next
      .and_then(|next| self.get(next.id()))
      .map_or(&self.title, |row| &row.remove)
  }

  /// Takes in a new list, and notes where the focus goes when its item is not on it any more.
  pub fn follow(&mut self, old: &[ItemId], new: &[ItemId], cx: &App) {
    for id in new {
      self.rows.entry(*id).or_insert_with(|| Row::new(cx));
    }
    self.gone.clear();
    for (at, id) in old.iter().enumerate().filter(|(_, id)| !new.contains(id)) {
      let after = old[at..].iter().find(|next| new.contains(next));
      let next = after.or_else(|| old[..at].iter().rev().find(|next| new.contains(next)));
      self.gone.extend(self.rows.remove(id).map(|row| (row, next.copied())));
    }
  }

  /// Puts the focus on the row of an item, and scrolls the page to it.
  pub fn focus(&mut self, id: ItemId, window: &mut Window, cx: &mut App) {
    window.focus(self.get(id).map_or(&self.title, |row| &row.row), cx);
    self.reveal = Some((id, Rc::new(Cell::new(true))));
  }

  pub fn get(&self, id: ItemId) -> Option<&Row> {
    self.rows.get(&id)
  }

  pub fn has_focus(&self, id: ItemId, window: &Window, cx: &App) -> bool {
    let row = self.get(id);
    row.is_some_and(|row| row.row.contains_focused(window, cx))
  }

  /// Moves the focus on from an item that is gone.
  pub fn move_on(&self, window: &mut Window, cx: &mut App) {
    for (row, next) in &self.gone {
      if row.row.contains_focused(window, cx) || row.remove.is_focused(window) {
        let next = next.and_then(|next| self.get(next));
        window.focus(next.map_or(&self.title, |row| &row.remove), cx);
      }
    }
  }

  /// Whether the page has yet to scroll to this row.
  pub fn reveal(&self, id: ItemId) -> Option<&Rc<Cell<bool>>> {
    self.reveal.as_ref().filter(|(at, _)| *at == id).map(|(_, hides)| hides)
  }

  pub const fn title(&self) -> &FocusHandle {
    &self.title
  }
}

/// Where the focus can be in one row.
pub struct Row {
  pub remove: FocusHandle,
  pub row: FocusHandle,
}

impl Row {
  fn new(cx: &App) -> Self {
    Self {
      remove: cx.focus_handle().tab_index(0).tab_stop(true),
      row: cx.focus_handle(),
    }
  }
}
