use std::time::Duration;

use mako_model::Alert;

use super::sight::Side;

/// After so long without a value, nobody knows what happened meanwhile.
pub(super) const GAP: Duration = Duration::from_secs(30);

/// How long a value has been on one side of its limit.
#[derive(Clone)]
struct Run {
  last: Duration,
  side: Side,
  since: Duration,
}

/// What a rule knows about one thing on a host.
#[derive(Clone, Default)]
pub(super) struct Track {
  /// The last value that was seen, while the alert is open.
  pub(super) last: Option<f64>,
  pub(super) open: Option<Alert>,
  missing: Option<Run>,
  value: Option<Run>,
}

impl Track {
  /// Starts all counting at zero. An open alert stays open.
  pub(super) fn forget_time(&mut self) {
    self.missing = None;
    self.value = None;
  }

  /// Notes where the value is now, and says how long it has been there. Readings that lack the value count apart, so
  /// that a short lack of it starts nothing again.
  pub(super) fn held(&mut self, now: Duration, side: Side) -> Duration {
    let run = if side == Side::Missing {
      &mut self.missing
    } else {
      self.missing = None;
      &mut self.value
    };
    let since = run
      .as_ref()
      .filter(|run| run.side == side && now.saturating_sub(run.last) < GAP)
      .map_or(now, |run| run.since);
    *run = Some(Run {
      last: now,
      side,
      since,
    });
    now.saturating_sub(since)
  }
}
