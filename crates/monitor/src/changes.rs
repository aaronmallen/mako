use std::sync::{Mutex, PoisonError};
#[cfg(any(test, feature = "stand-in"))]
use std::{
  ops::{Deref, DerefMut},
  sync::LazyLock,
  time::{Duration, Instant},
};

#[cfg(any(test, feature = "stand-in"))]
use tokio::{
  runtime::Runtime,
  sync::watch::{self, Receiver, Sender},
};

#[cfg(not(any(test, feature = "stand-in")))]
pub type Guard<'a, T> = std::sync::MutexGuard<'a, T>;

pub fn lock<T>(mutex: &Mutex<T>) -> Guard<'_, T> {
  let guard = mutex.lock().unwrap_or_else(PoisonError::into_inner);
  #[cfg(any(test, feature = "stand-in"))]
  let guard = Guard {
    guard,
    has_changed: false,
  };
  guard
}

#[cfg(any(test, feature = "stand-in"))]
static CHANGES: LazyLock<Sender<()>> = LazyLock::new(|| watch::channel(()).0);

/// How long a test waits for what is sure to come. It only ends a test that hangs.
#[cfg(any(test, feature = "stand-in"))]
pub const HANG: Duration = Duration::from_secs(120);

/// Tells the tests when somebody let go of something that they may have changed.
#[cfg(any(test, feature = "stand-in"))]
pub struct Guard<'a, T> {
  guard: std::sync::MutexGuard<'a, T>,
  has_changed: bool,
}

#[cfg(any(test, feature = "stand-in"))]
impl<T> Deref for Guard<'_, T> {
  type Target = T;

  fn deref(&self) -> &T {
    &self.guard
  }
}

#[cfg(any(test, feature = "stand-in"))]
impl<T> DerefMut for Guard<'_, T> {
  fn deref_mut(&mut self) -> &mut T {
    self.has_changed = true;
    &mut self.guard
  }
}

#[cfg(any(test, feature = "stand-in"))]
impl<T> Drop for Guard<'_, T> {
  fn drop(&mut self) {
    if self.has_changed {
      // Whoever wakes now and looks waits for this lock, so they see the change.
      CHANGES.send_replace(());
    }
  }
}

/// Hears of each change in every monitor of this process, from any thread. Take it, or call `borrow_and_update`, before
/// you look, so that `changed` also returns for a change that comes between the look and the wait.
#[cfg(any(test, feature = "stand-in"))]
pub fn changes() -> Receiver<()> {
  CHANGES.subscribe()
}

/// Blocks until this is so, and looks again after each change.
#[cfg(any(test, feature = "stand-in"))]
pub fn wait(runtime: &Runtime, limit: Duration, mut is_so: impl FnMut() -> bool) -> bool {
  let (mut changes, end) = (changes(), Instant::now() + limit);
  loop {
    changes.borrow_and_update();
    // Outside the runtime, so that it may call what blocks on the runtime itself.
    if is_so() {
      return true;
    }
    let left = end.saturating_duration_since(Instant::now());
    let next = async { tokio::time::timeout(left, changes.changed()).await };
    // A monitor that always has news must not keep a test past its limit.
    if left.is_zero() || runtime.block_on(next).is_err() {
      return false;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod lock {
    use super::*;

    #[test]
    fn it_tells_of_a_change_and_not_of_a_look() {
      let (mutex, mut changes) = (Mutex::new(1), changes());
      assert_eq!(*lock(&mutex), 1);
      assert!(!changes.has_changed().unwrap());
      *lock(&mutex) = 2;
      assert!(changes.has_changed().unwrap());
      changes.borrow_and_update();
      assert!(!changes.has_changed().unwrap());
    }
  }

  mod wait {
    use super::*;

    #[test]
    fn it_ends_when_nothing_comes() {
      assert!(!wait(&Runtime::new().unwrap(), Duration::ZERO, || false));
    }

    #[test]
    fn it_misses_no_change_between_the_look_and_the_wait() {
      let (mutex, mut looks) = (Mutex::new(false), 0);
      let is_so = || {
        looks += 1;
        let is_so = *lock(&mutex);
        if !is_so {
          std::thread::scope(|scope| scope.spawn(|| *lock(&mutex) = true).join().unwrap());
        }
        is_so
      };
      assert!(wait(&Runtime::new().unwrap(), HANG, is_so));
      assert_eq!(looks, 2);
    }
  }
}
