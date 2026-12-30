//! A page with too many rows to draw at once.

use gpui_kit::{App, FocusHandle, ListAlignment, ListOffset, ListState, Pixels, SharedString, Window, px};

/// How much of the page is ready above and below what shows.
const OVERDRAW: Pixels = px(400.0);

/// The rows of a page and how far down it the user is. The first item of its list is the top of the page and the last one
/// is its foot. The rows are between them.
pub struct LongPage<T> {
  layout: Option<(Pixels, Option<SharedString>, bool, bool)>,
  row_height: Pixels,
  rows: Vec<T>,
  state: ListState,
  /// The focus of the top, which stays there while the user types in it.
  top: FocusHandle,
}

impl<T: Row> LongPage<T> {
  pub fn new(cx: &App) -> Self {
    let page = Self {
      layout: None,
      row_height: px(39.0),
      rows: Vec::new(),
      state: ListState::new(0, ListAlignment::Top, OVERDRAW),
      top: cx.focus_handle(),
    };
    page.reset();
    page
  }

  /// Goes back to the top.
  pub fn reset(&self) {
    self
      .state
      .reset_with_uniform_height(self.rows.len() + 2, self.row_height);
    self.state.splice_focusable(0..1, [Some(self.top.clone())]);
  }

  pub const fn rows(&self) -> &Vec<T> {
    &self.rows
  }

  /// Puts new rows in the place of the old ones. What the user reads stays where it is.
  pub fn set_rows(&mut self, rows: Vec<T>) {
    let old = std::mem::replace(&mut self.rows, rows);
    let new = &self.rows;
    let start = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    let rest = old[start..].iter().rev().zip(new[start..].iter().rev());
    let end = rest.take_while(|(old, new)| old == new).count();
    let (old_end, new_end) = (old.len() - end, new.len() - end);
    if start == old_end && start == new_end {
      return;
    }
    let at = self.state.logical_scroll_top();
    let focus = new[start..new_end].iter().map(Row::focus);
    self.state.splice_focusable(start + 1..old_end + 1, focus);
    // A new row counts for nothing until it is drawn, and the block of the scroll bar would jump about.
    drop(self.state.clone().with_uniform_item_height(self.row_height));
    if self.state.is_scrollbar_dragging() {
      // The list holds its height from the start of the drag. Now it takes the new one.
      self.state.scrollbar_drag_ended();
      self.state.scrollbar_drag_started();
    }
    if at.item_ix <= start || at.item_ix > old_end {
      return;
    }
    // The first row that shows, or else the next one that is still there.
    let shown = at.item_ix - 1;
    let kept = T::kept(&old[shown..old_end], &new[start..new_end]);
    let (item_ix, offset_in_item) = match kept {
      Some((0, index)) => (start + index + 1, at.offset_in_item),
      Some((_, index)) => (start + index + 1, px(0.0)),
      None => (new_end + 1, px(0.0)),
    };
    self.state.scroll_to(ListOffset {
      item_ix,
      offset_in_item,
    });
  }

  /// Drop old measurements but keep the first visible row and its focus.
  pub fn size_for(&mut self, window: &Window, fonts: &crate::fonts::Fonts, custom: bool) {
    let height = crate::widget::scaled(39.0).to_pixels(window.rem_size());
    let layout = (
      window.viewport_size().width,
      fonts.name.clone(),
      fonts.plain_titles,
      custom,
    );
    if height != self.row_height || self.layout.as_ref() != Some(&layout) {
      let at = self.state.logical_scroll_top();
      self.layout = Some(layout);
      self.row_height = height;
      self.reset();
      self
        .state
        .splice_focusable(1..self.rows.len() + 1, self.rows.iter().map(Row::focus));
      self.state.scroll_to(at);
    }
  }

  pub const fn state(&self) -> &ListState {
    &self.state
  }

  pub const fn top(&self) -> &FocusHandle {
    &self.top
  }
}

/// One row of a long page.
pub trait Row: PartialEq + Sized {
  /// The first old row still in view, with its new place.
  fn kept(old: &[Self], new: &[Self]) -> Option<(usize, usize)> {
    old
      .iter()
      .enumerate()
      .find_map(|(index, row)| Some((index, new.iter().position(|new| new.is_same(row))?)))
  }

  /// What the user types in inside this row. The row stays alive as long as that has the keyboard.
  fn focus(&self) -> Option<FocusHandle> {
    None
  }

  /// Whether this is the same row with other words.
  fn is_same(&self, other: &Self) -> bool;
}
