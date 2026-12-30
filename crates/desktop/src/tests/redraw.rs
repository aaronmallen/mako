use mako_config::Redraw;
use mako_sources::agent_stand_in::StandIn;
use pretty_assertions::assert_eq;

use super::*;

fn visible(stage: &mut Stage, visible: bool) {
  stage
    .cx
    .update(|cx| stage.mako.update(cx, |mako, cx| mako.set_visible(visible, cx)));
  stage.draw();
}

#[test]
fn it_asks_for_fast_readings_only_while_the_host_shows() {
  let runtime = tokio::runtime::Runtime::new().unwrap();
  for background in [false, true] {
    let agent = runtime.block_on(StandIn::start("26.12.3", None));
    agent.script().shortest_ms = Some(100);
    let settings = format!(
      "background_update = {background}\nredraw = '100ms'\n[[hosts]]\nname = 'box'\naddress = '{}'\nsource = 'agent'\n",
      agent.address
    );
    let mut stage = Stage::with_themes(&settings, &[], Vec::new());
    stage.cx.allow_parking();
    let pace = |stage: &mut Stage, ms| {
      stage.wait(&format!("no request for {ms} ms"), |_| {
        agent.script().interval_ms == Some(ms)
      });
    };
    stage.press(&["space"]);
    pace(&mut stage, 100);
    stage.open(Screen::Help);
    pace(&mut stage, 1000);
    stage.open(Screen::Host("box".into()));
    pace(&mut stage, 100);
    stage.press(&["d"]);
    pace(&mut stage, 1000);
    stage.press(&["d"]);
    pace(&mut stage, 100);
    stage.click("pause");
    pace(&mut stage, 1000);
    stage.click("pause");
    pace(&mut stage, 100);
    visible(&mut stage, false);
    if background {
      pace(&mut stage, 1000);
    } else {
      stage.wait("still connected", |_| !agent.has_connection());
    }
    visible(&mut stage, true);
    stage.wait("no connection", |_| agent.has_connection());
    pace(&mut stage, 100);
    drop(stage);
    let start = std::time::Instant::now();
    while agent.has_connection() {
      assert!(start.elapsed() < Duration::from_secs(5));
      std::thread::sleep(Duration::from_millis(20));
    }
  }
}

#[test]
fn it_draws_at_most_once_a_second_while_hidden() {
  let mut stage = Stage::with_themes("redraw = '100ms'\nbackground_update = true", &[], Vec::new());
  stage.press(&["space"]);
  visible(&mut stage, false);
  stage.cx.advance_clock(Duration::from_secs(1));
  stage
    .cx
    .update(|cx| stage.mako.update(cx, |mako, _| mako.captured_at = 0));
  stage.cx.advance_clock(Duration::from_millis(999));
  assert_eq!(stage.read(|mako| mako.captured_at), 0);
  stage.cx.advance_clock(Duration::from_millis(1));
  assert_ne!(stage.read(|mako| mako.captured_at), 0);
}

#[test]
fn it_keeps_another_change_while_the_time_waits() {
  let mut stage = Stage::new(Vec::new());
  stage.open(Screen::Options);
  stage.press(&["+"]);
  stage.click("Clock: 12h");
  assert_eq!(stage.monitor.settings().clock(), &Clock::Twelve);
  assert_eq!(stage.monitor.settings().redraw(), Redraw::ONE);
  stage.open(Screen::Help);
  assert_eq!(stage.monitor.settings().clock(), &Clock::Twelve);
  assert_eq!(stage.monitor.settings().redraw(), Redraw::TWO);
}

#[test]
fn it_restores_the_saved_time_when_the_write_fails() {
  let mut stage = Stage::new(Vec::new());
  stage.press(&["+"]);
  std::fs::create_dir(stage.folder.path().join("config.toml")).unwrap();
  stage.cx.advance_clock(Duration::from_millis(500));
  assert_eq!(stage.read(Mako::redraw), Redraw::ONE);
  assert!(stage.read(|mako| mako.error.is_some()));
}

#[test]
fn it_saves_before_leaving_and_stays_once_on_failure() {
  for (way, gone) in [
    ("Quit", "quit"),
    ("restart", "restart"),
    ("close", "close"),
    ("close button", "close"),
  ] {
    for fails in [false, true] {
      let mut stage = Stage::new(Vec::new());
      let path = stage.folder.path().join("config.toml");
      stage.press(&["+"]);
      assert!(!path.exists());
      if fails {
        std::fs::create_dir(&path).unwrap();
        stage.leave_app(way);
        assert!(stage.gone().is_empty());
        assert!(stage.read(|mako| mako.error.is_some()));
        assert_eq!(stage.read(Mako::redraw), Redraw::ONE);
      }
      stage.leave_app(way);
      assert_eq!(stage.gone(), [gone]);
      if !fails {
        assert!(std::fs::read_to_string(&path).unwrap().contains("redraw = \"2s\""));
      }
    }
  }
}

#[test]
fn it_writes_only_after_the_last_change() {
  let mut stage = Stage::new(Vec::new());
  let path = stage.folder.path().join("config.toml");
  for step in 11..=100 {
    let time = Redraw::try_from(format!("{step}00ms")).unwrap();
    stage
      .cx
      .update(|cx| stage.mako.update(cx, |mako, cx| mako.set_redraw(time, cx)));
    stage.cx.advance_clock(Duration::from_millis(20));
    assert_eq!(stage.read(Mako::redraw), time);
    assert!(!path.exists());
  }
  stage.cx.advance_clock(Duration::from_millis(479));
  assert!(!path.exists());
  stage.cx.advance_clock(Duration::from_millis(1));
  assert!(std::fs::read_to_string(path).unwrap().contains("redraw = \"10s\""));
}
