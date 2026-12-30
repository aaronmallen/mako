use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::alerts::Now;

/// A wait that goes on after a restart. The file keeps its length and when it began, by the clock of the system. While
/// the watcher runs, the clock that never goes back counts.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Timer {
  began: i64,
  length: Duration,
  #[serde(skip)]
  until: Duration,
}

impl Timer {
  pub(super) fn new(now: Now, length: Duration) -> Self {
    Self {
      began: now.wall,
      length,
      until: now.steady + length,
    }
  }

  pub(super) fn is_over(self, now: Now) -> bool {
    now.steady >= self.until
  }

  /// Goes on after a restart. Whatever the clock says, it takes no longer than it did at first.
  pub(super) fn resume(&mut self, now: Now) {
    let passed = u64::try_from(now.wall.saturating_sub(self.began)).unwrap_or_default();
    self.until = now.steady + self.length.saturating_sub(Duration::from_millis(passed));
  }

  /// When it is over, by the steady clock.
  pub(super) const fn until(self) -> Duration {
    self.until
  }

  /// When it is over, by the clock of the system as it goes now.
  pub(super) fn wall(self, now: Now) -> i64 {
    let left = self.until.saturating_sub(now.steady).as_millis();
    now.wall.saturating_add(i64::try_from(left).unwrap_or(i64::MAX))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod timer {
    use super::*;

    mod resume {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_takes_what_is_left_and_never_more_than_at_first() {
        const HOUR: i64 = 3_600_000;
        let start = Now {
          steady: Duration::from_secs(500),
          wall: 100 * HOUR,
        };
        let timer = Timer::new(start, Duration::from_secs(3600));
        let mut read: Timer = serde_json::from_str(&serde_json::to_string(&timer).unwrap()).unwrap();
        for (passed, left) in [
          (0, 3600),
          (HOUR / 4, 2700),
          (HOUR, 0),
          (24 * HOUR, 0),
          (-24 * HOUR, 3600),
        ] {
          let now = Now {
            steady: Duration::from_secs(7),
            wall: start.wall + passed,
          };
          read.resume(now);
          assert_eq!(read.until(), Duration::from_secs(7 + left));
          assert_eq!(read.wall(now), now.wall + left as i64 * 1000);
        }
      }
    }
  }
}
