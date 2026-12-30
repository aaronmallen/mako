//! Counts what this thread lists and opens in the docs folder, for tests.

use std::cell::RefCell;

thread_local! {
  static TALLY: RefCell<Tally> = RefCell::default();
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Tally {
  /// The files that Mako read whole.
  pub files: Vec<String>,
  /// How many files Mako read up to their ID.
  pub ids: usize,
  /// How often Mako listed the docs folder.
  pub lists: usize,
}

pub(crate) fn add(change: impl FnOnce(&mut Tally)) {
  TALLY.with_borrow_mut(change);
}

/// What this thread did since the last call.
pub fn take() -> Tally {
  TALLY.take()
}
