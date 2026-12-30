use mako_config::Redraw;
use pretty_assertions::assert_eq;

use super::*;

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
