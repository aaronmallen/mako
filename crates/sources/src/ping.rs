use std::time::Duration;

use mako_model::Latency;
use tokio::time::Instant;

const EVERY: Duration = Duration::from_secs(2);
const LIFE: Duration = Duration::from_secs(10);
const WAKE: Duration = Duration::from_millis(20);

/// The clock and the last answer belong to one connection.
pub(crate) struct Ping {
  bytes: usize,
  checked: Instant,
  last: Option<(Instant, f64)>,
  missing: Latency,
  next: Instant,
  number: u64,
  sent: Option<Instant>,
  stalled: bool,
}

impl Ping {
  pub(crate) fn new(now: Instant) -> Self {
    Self {
      bytes: 0,
      checked: now,
      last: None,
      missing: Latency::Pending,
      next: now + EVERY,
      number: 0,
      sent: None,
      stalled: false,
    }
  }

  pub(crate) fn answer(&mut self, now: Instant, number: u64) {
    let Some(sent) = self.sent else { return };
    if number != self.number || now - sent >= LIFE {
      return;
    }
    self.sent = None;
    if self.bytes > 32 * 1024 || self.stalled || now - self.checked > Duration::from_millis(50) {
      self.missing = Latency::Busy;
    } else {
      self.last = Some((now, (now - sent).as_secs_f64().max(0.000_001) * 1000.0));
      self.missing = Latency::NoAnswer;
    }
  }

  pub(crate) fn due(&mut self, now: Instant) -> Option<u64> {
    // A late wake may win the race with a reply that is already waiting.
    self.stalled = self.sent.is_some() && now - self.checked > Duration::from_millis(50);
    self.checked = now;
    if let Some(sent) = self.sent {
      if now - sent < LIFE {
        return None;
      }
      self.missing = Latency::NoAnswer;
    }
    if now < self.next {
      return None;
    }
    self.bytes = 0;
    self.number += 1;
    self.sent = Some(now);
    self.stalled = false;
    self.next = now + EVERY;
    Some(self.number)
  }

  pub(crate) fn latency(&self, now: Instant) -> Latency {
    match self.last {
      Some((at, ms)) if now - at < LIFE => Latency::Milliseconds(ms),
      _ => self.missing,
    }
  }

  pub(crate) fn received(&mut self, bytes: usize) {
    self.bytes = self.bytes.saturating_add(bytes);
  }

  pub(crate) fn wake(&self) -> Instant {
    if self.sent.is_some() {
      self.checked + WAKE
    } else {
      self.next
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod ping {
    use super::*;

    mod answer {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_drops_a_reply_after_a_stall_even_if_the_timer_wakes_first() {
        let start = Instant::now();
        let mut ping = Ping::new(start);
        let sent = start + EVERY;
        let number = ping.due(sent).unwrap();
        let now = sent + Duration::from_millis(300);
        assert_eq!(ping.due(now), None);
        ping.answer(now, number);
        assert_eq!(ping.latency(now), Latency::Busy);
      }

      #[test]
      fn it_ignores_unsolicited_and_duplicate_answers() {
        let start = Instant::now();
        let mut ping = Ping::new(start);
        ping.answer(start, 0);
        assert_eq!(ping.latency(start), Latency::Pending);
        let sent = start + EVERY;
        let number = ping.due(sent).unwrap();
        ping.answer(sent + WAKE, number);
        ping.answer(sent + WAKE * 2, number);
        assert_eq!(ping.latency(sent + WAKE * 2), Latency::Milliseconds(20.0));
        assert_eq!(ping.latency(sent + WAKE + LIFE), Latency::NoAnswer);
      }
    }
  }
}
