//! The live lines move between two readings, and cost no frame when nothing moves.

use std::{cell::Cell, rc::Rc};

use pretty_assertions::assert_eq;

use super::*;

/// How many milliseconds the whole width of a live graph is.
const WINDOW: f32 = 120_000.0;

fn change(stage: &mut Stage, change: impl FnOnce(&mut Mako)) {
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      change(mako);
      cx.notify();
    });
  });
  stage.draw();
}

/// How many frames Mako asks for in this time.
fn frames(stage: &mut Stage, ms: u64) -> usize {
  // A graph that just went away counts once more.
  stage.cx.advance_clock(Duration::from_millis(100));
  stage.draw();
  let asked = Rc::new(Cell::new(0));
  let count = asked.clone();
  let mako = stage.mako.clone();
  let watch = stage
    .cx
    .update(|cx| cx.observe(&mako, move |_, _| count.set(count.get() + 1)));
  for _ in 0..ms / 10 {
    stage.cx.advance_clock(Duration::from_millis(10));
    stage.cx.run_until_parked();
  }
  drop(watch);
  asked.get()
}

fn host_name(stage: &mut Stage) -> String {
  stage.read(|mako| mako.hosts[0].host().name().clone())
}

/// Mako that does not pause, with this redraw time. The first readings come in after that time, so a test looks at what
/// happens before.
fn running(redraw: &str) -> Stage {
  let mut stage = Stage::with_themes(&format!("redraw = '{redraw}'"), &[], hosts());
  // The computer that runs the test can ask for less motion.
  stage.cx.update(|cx| cx.set_reduce_motion(false));
  change(&mut stage, |mako| mako.paused = false);
  stage
}

#[test]
fn it_asks_for_frames_only_as_often_as_the_lines_move_a_step() {
  let mut stage = running("1s");
  let overview = frames(&mut stage, 700);
  assert!((6..=12).contains(&overview), "{overview}");
  let mut stage = running("2s");
  let name = host_name(&mut stage);
  stage.open(Screen::Host(name));
  let host = frames(&mut stage, 700);
  assert!((4..=16).contains(&host), "{host}");
  // At 100 ms the readings move the lines as often, so no frame comes between.
  let mut stage = running("100ms");
  stage.draw();
  assert_eq!(stage.read(|mako| mako.slide.is_waiting()), false);
}

#[test]
fn it_asks_for_no_frame_when_the_lines_stand_still() {
  let mut paused = running("1s");
  change(&mut paused, |mako| mako.paused = true);
  assert_eq!(frames(&mut paused, 700), 0, "paused");

  let mut slow = running("2.1s");
  assert_eq!(frames(&mut slow, 700), 0, "over 2 s");

  let mut range = running("1s");
  range.click("1h");
  assert_eq!(frames(&mut range, 700), 0, "another range");

  let mut hidden = running("1s");
  hidden
    .cx
    .update(|cx| hidden.mako.update(cx, |mako, cx| mako.set_visible(false, cx)));
  hidden.draw();
  assert_eq!(frames(&mut hidden, 700), 0, "hidden");

  let mut still = running("1s");
  still.cx.update(|cx| cx.set_reduce_motion(true));
  assert_eq!(frames(&mut still, 700), 0, "less motion");

  let mut help = running("1s");
  help.open(Screen::Help);
  assert_eq!(frames(&mut help, 700), 0, "a page without graphs");

  let mut docs = running("1s");
  let name = host_name(&mut docs);
  docs.open(Screen::Host(name));
  docs.press(&["d"]);
  assert_eq!(frames(&mut docs, 700), 0, "docs");

  let mut tasks = running("1s");
  let name = host_name(&mut tasks);
  tasks.open(Screen::Host(name));
  // Only the apps stay.
  for (index, panel) in mako_config::Panel::ALL.into_iter().enumerate() {
    if panel != mako_config::Panel::Tasks {
      tasks.press(&[&(index + 1).to_string()]);
    }
  }
  assert_eq!(frames(&mut tasks, 700), 0, "no graph on the page");

  let mut empty = running("1s");
  change(&mut empty, |mako| mako.hosts.clear());
  assert_eq!(frames(&mut empty, 700), 0, "no lines");
}

#[test]
fn it_keeps_the_dots_on_the_moving_lines() {
  for on_host in [false, true] {
    let mut stage = running("2s");
    let chart = if on_host {
      let name = host_name(&mut stage);
      stage.open(Screen::Host(name));
      "chart-Cpu"
    } else {
      "chart-CPU"
    };
    let at = stage.find(chart.into()).unwrap().bounds();
    stage.pointer(at.center(), false, false);
    let dot = |stage: &mut Stage| stage.find("tip-nearest".into()).unwrap().bounds().center().x;
    let first = dot(&mut stage);
    for step in 1..=14 {
      stage.cx.advance_clock(Duration::from_millis(100));
      stage.draw();
      let moved = f32::from(dot(&mut stage) - first) / f32::from(at.size.width) * WINDOW + step as f32 * 100.0;
      // It stays with its reading, or goes on to another one. Those are a second apart.
      let away = moved - (moved / 1000.0).round() * 1000.0;
      let pixel = WINDOW / f32::from(at.size.width);
      assert!(away.abs() < 1.5 * pixel, "{chart} after {step}: {moved}");
      // It never leaves the line at the pointer by more than half a second and the age of the values.
      let beside = f32::from(dot(&mut stage) - at.center().x) / f32::from(at.size.width) * WINDOW;
      assert!(beside.abs() < 900.0, "{chart} after {step}: {beside}");
    }
    stage.capture(if on_host { "slide-host" } else { "slide-overview" });
  }
}

#[test]
fn it_stands_still_where_it_is_when_mako_pauses() {
  let mut stage = running("1s");
  stage.cx.advance_clock(Duration::from_millis(500));
  stage.draw();
  let moved = stage.read(|mako| mako.slide.moved_ms());
  assert!(moved >= 400, "{moved}");
  change(&mut stage, |mako| mako.paused = true);
  stage.cx.advance_clock(Duration::from_millis(300));
  stage.draw();
  assert_eq!(stage.read(|mako| mako.slide.moved_ms()), moved);
}
