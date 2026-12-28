//! Where the focus can be in a list whose items another Mako can remove at any time.

use std::{
  cell::{Cell, RefCell},
  collections::HashMap,
  rc::Rc,
};

use gpui_kit::{App, FocusHandle, Window};
use mako_model::{Item, ItemId};

/// The rows of a list, by their items.
pub struct Rows {
  /// The items that went away since the report before, each with the one that comes after it.
  gone: Vec<(Row, Option<ItemId>)>,
  /// The row that the page scrolls to, until it did.
  reveal: RefCell<Option<(ItemId, Rc<Cell<bool>>)>>,
  rows: HashMap<ItemId, Row>,
  title: FocusHandle,
  /// The item that was saved a moment ago, which gets the focus once it is on the list. The focus waits here meanwhile.
  wanted: RefCell<Option<(ItemId, FocusHandle)>>,
}

impl Rows {
  pub fn new(cx: &App) -> Self {
    Self {
      gone: Vec::new(),
      reveal: RefCell::default(),
      rows: HashMap::new(),
      title: cx.focus_handle(),
      wanted: RefCell::default(),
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
  pub fn focus(&self, id: ItemId, window: &mut Window, cx: &mut App) {
    window.focus(self.get(id).map_or(&self.title, |row| &row.row), cx);
    self.reveal.replace(Some((id, Rc::new(Cell::new(true)))));
  }

  pub fn get(&self, id: ItemId) -> Option<&Row> {
    self.rows.get(&id)
  }

  pub fn has_focus(&self, id: ItemId, window: &Window, cx: &App) -> bool {
    let row = self.get(id);
    row.is_some_and(|row| row.row.contains_focused(window, cx))
  }

  /// Notes that this item was saved, while the focus is at what opened its form.
  pub fn land(&self, id: ItemId, opener: &FocusHandle) {
    self.wanted.replace(Some((id, opener.clone())));
  }

  /// Moves the focus on from an item that is gone, and to one that was saved.
  pub fn move_on(&self, window: &mut Window, cx: &mut App) {
    let landed = self.wanted.borrow().clone().filter(|(id, _)| self.get(*id).is_some());
    if let Some((id, opener)) = landed {
      self.wanted.take();
      // The user can have gone elsewhere before the list came.
      if opener.is_focused(window) {
        self.focus(id, window, cx);
      }
    }
    for (row, next) in &self.gone {
      if row.row.contains_focused(window, cx) || row.remove.is_focused(window) {
        let next = next.and_then(|next| self.get(next));
        window.focus(next.map_or(&self.title, |row| &row.remove), cx);
      }
    }
  }

  /// Whether the page has yet to scroll to this row.
  pub fn reveal(&self, id: ItemId) -> Option<Rc<Cell<bool>>> {
    let reveal = self.reveal.borrow();
    reveal
      .as_ref()
      .filter(|(at, _)| *at == id)
      .map(|(_, hides)| hides.clone())
  }

  pub const fn title(&self) -> &FocusHandle {
    &self.title
  }
}

/// Where the focus can be in one row.
pub struct Row {
  /// The button that edits the item.
  pub main: FocusHandle,
  pub remove: FocusHandle,
  pub row: FocusHandle,
}

impl Row {
  fn new(cx: &App) -> Self {
    Self {
      main: cx.focus_handle().tab_index(0).tab_stop(true),
      remove: cx.focus_handle().tab_index(0).tab_stop(true),
      row: cx.focus_handle(),
    }
  }
}
