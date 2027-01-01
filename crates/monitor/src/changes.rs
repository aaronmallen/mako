#[cfg(test)]
pub use mako_sources::changes::until;
#[cfg(any(test, feature = "stand-in"))]
pub use mako_sources::changes::{Guard, HANG, changes, lock, wait};

#[cfg(not(any(test, feature = "stand-in")))]
pub type Guard<'a, T> = std::sync::MutexGuard<'a, T>;

#[cfg(not(any(test, feature = "stand-in")))]
pub fn lock<T>(mutex: &std::sync::Mutex<T>) -> Guard<'_, T> {
  mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
