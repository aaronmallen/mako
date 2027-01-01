//! Lets a test wait until something changes, in a monitor or in what a stand-in heard.

use std::{
  ops::{Deref, DerefMut},
  sync::{LazyLock, Mutex, PoisonError},
  time::{Duration, Instant},
};

use tokio::{
  runtime::Runtime,
  sync::watch::{self, Receiver, Sender},
};

static CHANGES: LazyLock<Sender<()>> = LazyLock::new(|| watch::channel(()).0);

/// How long a test waits for what is sure to come. It only ends a test that hangs.
pub const HANG: Duration = Duration::from_secs(120);

/// Tells the tests when somebody let go of something that they may have changed.
pub struct Guard<'a, T> {
  // This goes first, so that whoever wakes finds the lock free.
  guard: std::sync::MutexGuard<'a, T>,
  news: News,
}

impl<T> Deref for Guard<'_, T> {
  type Target = T;

  fn deref(&self) -> &T {
    &self.guard
  }
}

impl<T> DerefMut for Guard<'_, T> {
  fn deref_mut(&mut self) -> &mut T {
    self.news.0 = true;
    &mut self.guard
  }
}

/// Whether there is something to tell once the lock is free.
struct News(bool);

impl Drop for News {
  fn drop(&mut self) {
    if self.0 {
      CHANGES.send_replace(());
    }
  }
}

/// Hears of each change in every monitor and every stand-in of this process, from any thread. Take it, or call
/// `borrow_and_update`, before you look, so that `changed` also returns for a change that comes between the look and the
/// wait.
pub fn changes() -> Receiver<()> {
  CHANGES.subscribe()
}

/// Locks something that tests wait for.
pub fn lock<T>(mutex: &Mutex<T>) -> Guard<'_, T> {
  Guard {
    guard: mutex.lock().unwrap_or_else(PoisonError::into_inner),
    news: News(false),
  }
}

/// Waits until this is so, and looks again after each change. It blocks no thread and has no limit, so put one around it.
pub async fn until(mut is_so: impl FnMut() -> bool) {
  let mut changes = changes();
  while !is_so() {
    changes
      .changed()
      .await
      .expect("the channel is there as long as the process");
  }
}

/// Blocks until this is so, and looks again after each change.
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

    fn runtime() -> Runtime {
      tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
    }

    #[test]
    fn it_ends_when_nothing_comes() {
      assert!(!wait(&runtime(), Duration::ZERO, || false));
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
      assert!(wait(&runtime(), HANG, is_so));
      assert_eq!(looks, 2);
    }
  }
}
