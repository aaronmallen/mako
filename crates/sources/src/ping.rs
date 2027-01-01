use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mako_model::Latency;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_tungstenite::tungstenite::{Message, Utf8Bytes};

use crate::{Error, agent::Socket};

const EVERY: Duration = Duration::from_secs(2);
const LIFE: Duration = Duration::from_secs(10);
const WAKE: Duration = Duration::from_millis(20);

/// The clock and the last answer belong to one connection.
pub(crate) struct Ping {
  bytes: usize,
  checked: Instant,
  /// When the last answer came, late or not.
  heard: Instant,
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
      heard: now,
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

  pub(crate) fn check(&mut self, now: Instant) {
    // A late wake may win the race with a reply that is already waiting.
    self.stalled = self.sent.is_some() && now - self.checked > Duration::from_millis(50);
    self.checked = now;
    if self.sent.is_some_and(|sent| now - sent >= LIFE) {
      self.sent = None;
      self.missing = Latency::NoAnswer;
    }
  }

  pub(crate) fn due(&mut self, now: Instant) -> Option<u64> {
    self.check(now);
    if self.sent.is_some() || now < self.next {
      return None;
    }
    self.bytes = 0;
    self.number += 1;
    self.sent = Some(now);
    self.stalled = false;
    self.next = now + EVERY;
    Some(self.number)
  }

  pub(crate) fn first_pending(&self) -> bool {
    self.number == 1 && self.sent.is_some()
  }

  pub(crate) const fn heard(&self) -> Instant {
    self.heard
  }

  pub(crate) fn latency(&self, now: Instant) -> Latency {
    match self.last {
      Some((at, ms)) if now - at < LIFE => Latency::Milliseconds(ms),
      _ => self.missing,
    }
  }

  pub(crate) fn reading_ended(&mut self, elapsed: Duration) {
    if elapsed >= LIFE {
      self.last = None;
      self.missing = Latency::Busy;
    }
  }

  pub(crate) fn received(&mut self, bytes: usize) {
    self.bytes = self.bytes.saturating_add(bytes);
  }

  /// Keeps measuring while the reader waits for a message, including the answer to a call.
  pub(crate) async fn text(&mut self, socket: &mut Socket) -> Result<Utf8Bytes, Error> {
    loop {
      if let Some(number) = self.due(Instant::now()) {
        let message = Message::Ping(number.to_be_bytes().to_vec().into());
        timeout(Duration::from_secs(15), socket.send(message)).await??;
      }
      let message = tokio::select! {
        message = socket.next() => message.ok_or(Error::Closed)??,
        () = sleep_until(self.wake()) => continue,
      };
      match message {
        Message::Pong(payload) => {
          self.heard = Instant::now();
          if let Ok(bytes) = payload.as_ref().try_into() {
            self.answer(Instant::now(), u64::from_be_bytes(bytes));
          }
        }
        Message::Close(_) => return Err(Error::Closed),
        message => {
          self.received(message.len());
          if let Message::Text(text) = message {
            return Ok(text);
          }
        }
      }
    }
  }

  pub(crate) fn waiting(&self) -> bool {
    self.sent.is_some()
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

      #[test]
      fn it_measures_both_ways_across_wakes_and_excludes_the_reading() {
        let start = Instant::now();
        let mut ping = Ping::new(start);
        let sent = start + EVERY;
        let number = ping.due(sent).unwrap();
        let reply = sent + Duration::from_millis(120) * 2;
        while ping.wake() < reply {
          ping.check(ping.wake());
        }
        ping.answer(reply, number);
        let end = reply + Duration::from_secs(2);
        ping.reading_ended(end - sent);
        assert_eq!(ping.latency(end), Latency::Milliseconds(240.0));
      }
    }

    mod reading_ended {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_marks_a_reading_that_outlasted_the_measurement_busy() {
        let start = Instant::now();
        let mut ping = Ping::new(start);
        let sent = start + EVERY;
        let number = ping.due(sent).unwrap();
        ping.answer(sent + WAKE, number);
        ping.reading_ended(LIFE + WAKE);
        assert_eq!(ping.latency(sent + LIFE + WAKE), Latency::Busy);
      }
    }
  }
}
