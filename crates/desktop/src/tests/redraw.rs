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
fn it_disables_the_choices_when_a_variable_sets_the_time() {
  if std::env::var_os("MAKO_TEST_REDRAW").is_none() {
    let name = std::thread::current().name().unwrap().to_owned();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
      .args(["--exact", &name])
      .env("MAKO_TEST_REDRAW", "1")
      .env("MAKO_REDRAW", "300ms")
      .output()
      .unwrap();
    let said = String::from_utf8_lossy(&child.stdout);
    assert!(child.status.success() && said.contains("1 passed"), "{said}");
    return;
  }
  let mut stage = Stage::new(Vec::new());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::General);
  for id in ["redraw-minus", "redraw-plus", "Redraw interval: 2s"] {
    assert_eq!(stage.find(id.into()).unwrap().disabled(), Some(true));
  }
  stage.press(&["+"]);
  assert_eq!(
    stage.label("redraw-note").as_deref(),
    Some("Set outside Mako, by MAKO_REDRAW")
  );
  stage.cx.advance_clock(Duration::from_secs(1));
  assert_eq!(stage.read(Mako::redraw).to_string(), "300ms");
  assert!(!stage.folder.path().join("config.toml").exists());
  stage.save("redraw-locked");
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
fn it_goes_faster_after_ten_repeats_and_speaks_once() {
  use gpui_kit::test::TestEventExt;

  let mut stage = Stage::new(Vec::new());
  stage.press(&["="]);
  for _ in 0..11 {
    stage
      .cx
      .update_window(stage.window, |_, window, cx| window.key_down("=", true, cx))
      .unwrap();
    stage.cx.advance_clock(Duration::from_millis(50));
    assert!(stage.read(|mako| mako.redraw_speech.is_empty()));
    assert_eq!(stage.monitor.settings().redraw(), Redraw::ONE);
  }
  assert_eq!(stage.read(Mako::redraw).to_string(), "2.6s");
  stage.cx.advance_clock(Duration::from_millis(750));
  assert_eq!(
    stage.read(|mako| mako.redraw_speech.clone()),
    "Redraw time 2.6 seconds."
  );
  assert_eq!(stage.monitor.settings().redraw(), stage.read(Mako::redraw));
}

#[test]
fn it_keeps_another_change_while_the_time_waits() {
  let mut stage = Stage::new(Vec::new());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::General);
  stage.press(&["+"]);
  stage.turn_options(OptionsPage::Graphs);
  stage.click("Clock: 12h");
  assert_eq!(stage.monitor.settings().clock(), &Clock::Twelve);
  assert_eq!(stage.monitor.settings().redraw(), Redraw::ONE);
  stage.open(Screen::Help);
  assert_eq!(stage.monitor.settings().clock(), &Clock::Twelve);
  assert_eq!(stage.monitor.settings().redraw(), Redraw::ONE.shifted(1));
}

#[test]
fn it_repeats_a_held_button_and_saves_once_after_release() {
  let mut stage = Stage::new(Vec::new());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::General);
  let at = stage.center("redraw-plus".into());
  stage.pointer(at, false, true);
  stage.cx.advance_clock(Duration::from_millis(700));
  stage.release(at);
  let time = stage.read(Mako::redraw);
  assert!(time > Redraw::ONE.shifted(1));
  assert_eq!(stage.monitor.settings().redraw(), Redraw::ONE);
  stage.cx.advance_clock(Duration::from_secs(1));
  assert_eq!(stage.monitor.settings().redraw(), time);
}

#[test]
fn it_restores_the_saved_time_when_the_write_fails() {
  let mut stage = Stage::new(Vec::new());
  stage.press(&["+"]);
  std::fs::create_dir(stage.folder.path().join("config.toml")).unwrap();
  stage.cx.advance_clock(Duration::from_millis(500));
  assert_eq!(stage.read(Mako::redraw), Redraw::ONE);
  stage.draw();
  assert_eq!(stage.label("redraw").as_deref(), Some("redraw 1s"));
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
        assert!(std::fs::read_to_string(&path).unwrap().contains("redraw = \"1.1s\""));
      }
    }
  }
}

#[test]
fn it_shows_the_limits_without_writing() {
  for (time, key, note) in [
    ("100ms", "-", "This is the shortest"),
    ("10s", "+", "This is the longest"),
  ] {
    let mut stage = Stage::with_themes(&format!("redraw = '{time}'"), &[], Vec::new());
    let path = stage.folder.path().join("config.toml");
    std::fs::remove_file(&path).unwrap();
    stage.press(&[key]);
    assert_eq!(stage.label("redraw-note").as_deref(), Some(note));
    stage.save(&format!("limit-{time}"));
    stage.cx.advance_clock(Duration::from_secs(2));
    stage.draw();
    assert!(!stage.shows("redraw-note"));
    assert!(!path.exists());
  }
}

#[test]
fn it_steps_from_the_keyboard_in_options() {
  let mut stage = Stage::with_size(1360.0, 1800.0, Vec::new());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::General);
  for _ in 0..60 {
    if stage.find("redraw-minus".into()).unwrap().focused() == Some(true) {
      break;
    }
    stage.press(&["tab"]);
  }
  stage.save("redraw-focus");
  stage.press(&["enter"]);
  assert_eq!(stage.read(Mako::redraw).to_string(), "900ms");
}

#[test]
fn it_steps_in_both_directions_and_reopens_at_the_saved_time() {
  let mut stage = Stage::new(Vec::new());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::General);
  stage.click("Redraw interval: 100ms");
  assert_eq!(stage.find("redraw-minus".into()).unwrap().disabled(), Some(true));
  stage.click("redraw-plus");
  stage.click("redraw-plus");
  assert_eq!(
    stage.label("redraw-time").as_deref(),
    Some("Redraw interval, 300 milliseconds")
  );
  stage.save("redraw-light");
  stage.click("Redraw interval: 10s");
  assert_eq!(stage.find("redraw-plus".into()).unwrap().disabled(), Some(true));
  stage.click("redraw-minus");
  stage.cx.advance_clock(Duration::from_millis(500));
  let text = std::fs::read_to_string(stage.folder.path().join("config.toml")).unwrap();
  assert!(text.contains("redraw = \"9.9s\""));
  let mut again = Stage::with_themes(&text, &[], Vec::new());
  again.turn_theme(Mode::Dark);
  again.resize(560.0, 1800.0);
  again.open(Screen::Options);
  again.turn_options(OptionsPage::General);
  assert_eq!(
    again.label("redraw-time").as_deref(),
    Some("Redraw interval, 9.9 seconds")
  );
  again.save("redraw-dark");
}

#[test]
fn it_steps_on_each_page_while_the_picture_stands_still() {
  let mut stage = Stage::with_themes(
    "theme_dark = 'sample'",
    &[("sample.theme", "theme[main_bg]=\"#2e3440\"\n")],
    hosts(),
  );
  let host = stage.read(|mako| mako.hosts[0].host().name().clone());
  for page in [
    Screen::Overview,
    Screen::Host(host),
    Screen::Lookup,
    Screen::Changes,
    Screen::Alerts,
    Screen::Servers,
    Screen::Help,
    Screen::Options,
    Screen::Theme,
  ] {
    if page == Screen::Theme {
      stage.turn_options(OptionsPage::Look);
      stage.wait("no theme", |stage| stage.shows("theme_dark-edit"));
      stage.click("theme_dark-edit");
    } else {
      stage.open(page.clone());
    }
    if stage.is_typing() {
      stage.press(&["+"]);
      assert_eq!(stage.read(Mako::redraw), Redraw::ONE);
      stage.press(&["-"]);
      assert_eq!(stage.read(Mako::redraw), Redraw::ONE);
      stage.press(&["escape"]);
    }
    assert_eq!(stage.read(|mako| mako.screen.clone()), page);
    let before = stage.read(|mako| mako.captured_at);
    for (key, time) in [("+", "1.1s"), ("-", "1s")] {
      stage.press(&[key]);
      stage.cx.advance_clock(Duration::from_millis(500));
      assert_eq!(stage.monitor.settings().redraw().to_string(), time);
      assert_eq!(stage.read(|mako| mako.captured_at), before);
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
