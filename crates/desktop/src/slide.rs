//! Moves the live lines to the left between two readings.

use std::time::{Duration, Instant};

use gpui_kit::{Context, Pixels, Task, px};
use mako_monitor::LIVE_WINDOW_MS;

use crate::{
  app::Mako,
  chart::{HOLD, Line, Spot},
  screens::Screen,
};

/// The longest redraw time with lines that move.
const LONGEST: Duration = Duration::from_secs(2);
/// How far the lines move in one frame. With 24 hosts, a frame of Overview takes about 8 ms of one core, 12 times a
/// second in a window of 1360 pixels. A step twice as long costs half as much.
const STEP: Pixels = px(0.5);

/// How far the live lines moved since the last readings came in.
pub struct Slide {
  moved_ms: i64,
  next: Option<Task<()>>,
  since: Instant,
}

impl Slide {
  pub const fn new(now: Instant) -> Self {
    Self {
      moved_ms: 0,
      next: None,
      since: now,
    }
  }

  pub const fn moved_ms(&self) -> i64 {
    self.moved_ms
  }

  /// Takes in that the lines stand where new readings put them.
  pub const fn restart(&mut self, now: Instant) {
    self.moved_ms = 0;
    self.since = now;
  }

  /// How far the lines moved, as a share of the width of their graph.
  pub fn share(&self) -> f32 {
    self.moved_ms as f32 / LIVE_WINDOW_MS as f32
  }

  /// Where the point of a line at this time is now. The span is the one that placed the line.
  pub fn spot(&self, line: &Line, at: i64, span: (i64, i64)) -> Option<Spot> {
    let (x, y) = line.at(at.max(span.0 + self.moved_ms), span)?;
    Some((x - self.share(), y))
  }

  #[cfg(test)]
  pub const fn is_waiting(&self) -> bool {
    self.next.is_some()
  }
}

impl Mako {
  /// The time at the right edge of the live graphs.
  pub(crate) const fn shown_at(&self) -> i64 {
    self.captured_at + self.slide.moved_ms
  }

  /// Moves the live lines on to now, and asks for the next frame while they move.
  pub(crate) fn slide(&mut self, cx: &Context<Self>) {
    self.slide.next = None;
    let interval = self.redraw().interval();
    let width = match &self.screen {
      Screen::Host(_) if !self.docs.is_open() => self.host_screen.live_width(),
      Screen::Overview => self.overview.live_width(),
      _ => None,
    };
    let Some(width) = width.filter(|_| interval <= LONGEST && !cx.reduce_motion()) else {
      self.slide.moved_ms = 0;
      return;
    };
    // The lines stay where they are.
    if self.paused || !self.is_visible {
      return;
    }
    let moved = cx.background_executor().now().duration_since(self.slide.since);
    self.slide.moved_ms = (moved.as_millis() as i64).min(HOLD);
    self.slide.next = wait(width, interval, moved).map(|wait| {
      cx.spawn(async move |this, cx| {
        cx.background_executor().timer(wait).await;
        let _ = this.update(cx, |_, cx| cx.notify());
      })
    });
  }
}

/// How long until the next frame of a graph this wide, in even steps from one reading to the next. There is none after
/// the last step, where the next readings move the lines.
fn wait(width: Pixels, interval: Duration, moved: Duration) -> Option<Duration> {
  let steps = interval.as_millis() as f32 / LIVE_WINDOW_MS as f32 * (width / STEP);
  let step = interval / (steps as u32).max(1);
  // Whole numbers, since a rounded one can give a wait of nothing, again and again.
  let gone = (moved.as_nanos() / step.as_nanos()) as u32;
  let next = step * (gone + 1);
  (next + step / 2 < interval).then(|| next - moved)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod wait {
    use pretty_assertions::assert_eq;

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn it_always_waits_for_some_time() {
      for width in 300..1400 {
        let mut moved = Duration::ZERO;
        while let Some(left) = wait(px(width as f32), SECOND, moved) {
          assert!(left > SECOND / 100, "{width} at {moved:?}: {left:?}");
          moved += left;
        }
      }
    }

    #[test]
    fn it_goes_in_even_steps_and_leaves_the_last_to_the_readings() {
      // 5 pixels in a second are 10 steps.
      let next = |moved| wait(px(600.0), SECOND, Duration::from_millis(moved));
      for (moved, left) in [(0, 100), (30, 70), (100, 100), (799, 1), (800, 100)] {
        assert_eq!(next(moved), Some(Duration::from_millis(left)), "{moved}");
      }
      for moved in [900, 950, 1000, 5000] {
        assert_eq!(next(moved), None, "{moved}");
      }
    }

    #[test]
    fn it_has_no_step_where_the_readings_come_as_often() {
      assert_eq!(wait(px(1000.0), SECOND / 10, Duration::ZERO), None);
      assert_eq!(wait(px(1300.0), SECOND / 10, Duration::ZERO), Some(SECOND / 20));
    }
  }
}
