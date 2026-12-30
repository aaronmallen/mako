use std::time::Duration;

use tokio::{
  sync::watch,
  time::{Instant, sleep_until},
};

/// The least time between two readings of a host that nobody needs faster.
const SECOND: Duration = Duration::from_secs(1);
/// How long a new pace has to stand before a source follows it. Without this, a key held down would start a new reader at
/// each step, and none would come to read.
const SETTLE: Duration = Duration::from_millis(100);

/// How often Mako draws a host that shows, or nothing for one that does not. It can change at any time.
pub struct Pace {
  now: Option<Duration>,
  settles_at: Instant,
  wish: Option<watch::Receiver<Option<Duration>>>,
}

impl Pace {
  /// Without a wish, the host never shows.
  pub fn new(wish: Option<watch::Receiver<Option<Duration>>>) -> Self {
    Self {
      now: wish.as_ref().and_then(|wish| *wish.borrow()),
      settles_at: Instant::now(),
      wish,
    }
  }

  /// Takes the newest wish at once, for a new connection.
  pub fn catch_up(&mut self) {
    if let Some(wish) = &mut self.wish {
      self.now = *wish.borrow_and_update();
    }
  }

  /// Waits until another pace counts. When this is dropped half way, the next call goes on.
  pub async fn changed(&mut self) {
    loop {
      let Some(wish) = &mut self.wish else {
        return std::future::pending().await;
      };
      if wish.has_changed().is_ok_and(|has_changed| has_changed) {
        wish.mark_unchanged();
        self.settles_at = Instant::now() + SETTLE;
      }
      let newest = *wish.borrow();
      let is_new = newest != self.now;
      tokio::select! {
        changed = wish.changed() => match changed {
          Ok(()) => self.settles_at = Instant::now() + SETTLE,
          // Nobody can change it any more.
          Err(_) => self.wish = None,
        },
        () = sleep_until(self.settles_at), if is_new => {
          self.now = newest;
          return;
        }
      }
    }
  }

  /// The pace that counts now, when it is under a second. Every other one reads the host as if it did not show.
  pub fn fast(&self) -> Option<Duration> {
    self.now.filter(|pace| *pace < SECOND)
  }

  /// How often to read a host that shows: at the pace that counts now, and at least once a second.
  pub fn shown(&self) -> Option<Duration> {
    self.now.map(|pace| pace.min(SECOND))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod pace {
    use super::*;

    mod catch_up {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_takes_the_newest_wish_at_once() {
        let (sender, receiver) = watch::channel(None);
        let mut pace = Pace::new(Some(receiver));
        sender.send_replace(Some(SETTLE));
        pace.catch_up();
        assert_eq!(pace.fast(), Some(SETTLE));
      }
    }

    mod changed {
      use pretty_assertions::assert_eq;
      use tokio::time::{advance, timeout};

      use super::*;

      const FAST: Duration = Duration::from_millis(100);

      #[tokio::test(start_paused = true)]
      async fn it_follows_the_last_of_many_wishes_once_they_end() {
        let (sender, receiver) = watch::channel(None);
        let mut pace = Pace::new(Some(receiver));
        for step in 1..=9 {
          sender.send_replace(Some(FAST * step));
          // Whoever waits is busy with something else meanwhile.
          assert!(timeout(Duration::from_millis(30), pace.changed()).await.is_err());
          assert_eq!(pace.fast(), None);
        }
        pace.changed().await;
        assert_eq!(pace.fast(), Some(FAST * 9));
        assert!(timeout(SECOND, pace.changed()).await.is_err());
      }

      #[tokio::test(start_paused = true)]
      async fn it_never_ends_without_a_wish_or_with_the_same_one() {
        assert!(timeout(SECOND, Pace::new(None).changed()).await.is_err());
        let (sender, receiver) = watch::channel(Some(FAST));
        let mut pace = Pace::new(Some(receiver));
        assert_eq!(pace.fast(), Some(FAST));
        sender.send_replace(None);
        sender.send_replace(Some(FAST));
        assert!(timeout(SECOND, pace.changed()).await.is_err());
        drop(sender);
        advance(SECOND).await;
        assert!(timeout(SECOND, pace.changed()).await.is_err());
      }
    }

    mod fast {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_leaves_a_second_and_more_alone() {
        for (wish, fast) in [
          (None, None),
          (Some(900), Some(900)),
          (Some(1000), None),
          (Some(5000), None),
        ] {
          let wish = watch::channel(wish.map(Duration::from_millis)).1;
          assert_eq!(Pace::new(Some(wish)).fast(), fast.map(Duration::from_millis));
        }
      }
    }

    mod shown {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_is_a_second_at_most() {
        for (wish, shown) in [(None, None), (Some(300), Some(300)), (Some(5000), Some(1000))] {
          let wish = watch::channel(wish.map(Duration::from_millis)).1;
          assert_eq!(Pace::new(Some(wish)).shown(), shown.map(Duration::from_millis));
        }
      }
    }
  }
}
