use std::{
  sync::{Mutex, PoisonError},
  time::Duration,
};

use mako_model::Snapshot;

use crate::{Quick, Slower};

/// Reads the quick numbers of this host once in each `step`, and gives each snapshot with the newest of the slower
/// ones. Several threads with steps of their own can share those.
///
/// To end it, make `is_over` say so, and only then let `slower` rest: this asks for nothing more after that.
pub fn read_fast(
  step: Duration,
  slower: &Mutex<Slower>,
  is_over: impl Fn() -> bool,
  mut give: impl FnMut(Snapshot),
) -> Result<(), sysinfo::Error> {
  let mut quick = Quick::new(step)?;
  loop {
    quick.wait();
    let (gpus, slow) = {
      let mut slower = slower.lock().unwrap_or_else(PoisonError::into_inner);
      if is_over() {
        return Ok(());
      }
      slower.newest(step)
    };
    give(quick.snapshot(gpus.as_deref().cloned(), slow.as_deref()));
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod read_fast {
    use std::cell::Cell;

    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_reads_until_it_is_over_and_wakes_nothing_after_that() {
      let slower = Mutex::new(Slower::new(true));
      let count = Cell::new(0);
      read_fast(
        Duration::from_millis(100),
        &slower,
        || count.get() == 5,
        |snapshot| {
          assert!(snapshot.memory().total() > 0);
          count.set(count.get() + 1);
          if count.get() == 5 {
            slower.lock().unwrap().rest();
          }
        },
      )
      .unwrap();
      assert_eq!(count.get(), 5);
      assert!(slower.lock().unwrap().is_resting());
    }
  }
}
