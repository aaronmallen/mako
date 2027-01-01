use gpui_kit::WindowButton::{Close, Maximize, Minimize};
use pretty_assertions::assert_eq;

use super::*;
use crate::chrome::Layout;

#[test]
fn it_drags_the_window_by_all_but_its_controls() {
  let mut stage = Stage::new(hosts());
  let (help, pause) = (stage.area("Help"), stage.area("pause"));
  let between = gpui_kit::point((help.right() + pause.left()) / 2.0, help.center().y);
  for (place, drags) in [(between, true), (help.center(), false), (pause.center(), false)] {
    stage.pointer(place, false, true);
    assert_eq!(stage.read(|mako| mako.is_moving), drags, "{place:?}");
    stage.release(between);
    assert!(!stage.read(|mako| mako.is_moving));
  }
}

#[test]
fn it_keeps_the_boxes_under_it_24_pixels_from_the_sides() {
  let mut stage = Stage::new(hosts());
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, _| {
      mako.updates.set_updated();
      mako.error = Some("The settings were not saved: the disk is full, so nothing in this file changed.".into());
    })
  });
  for width in [560.0, 1360.0] {
    stage.resize(width, 860.0);
    let mut top = stage.find("header".into()).unwrap().bounds().bottom();
    for id in ["update-banner", "settings-error"] {
      let bounds = stage.area(id);
      assert_eq!((bounds.left(), bounds.right()), (px(24.0), px(width - 24.0)), "{id}");
      assert_eq!(bounds.top() - top, px(8.0), "{id}");
      top = bounds.bottom();
    }
    for mode in [Mode::Dark, Mode::Light] {
      stage.turn_theme(mode);
      stage.save(&format!("header-boxes-{width}-{mode:?}"));
    }
  }
}

#[test]
fn it_keeps_the_names_below_the_controls_in_a_small_window() {
  let all = [Some(Minimize), Some(Maximize), Some(Close)];
  let mut stage = Stage::with_size(560.0, 860.0, Vec::new());
  stage.turn_theme(Mode::Dark);
  for (name, layout) in [
    ("mac", Layout::Mac),
    ("windows", Layout::Windows),
    ("system", Layout::None),
    (
      "right",
      Layout::Linux {
        left: [None; 3],
        right: all,
      },
    ),
    (
      "left",
      Layout::Linux {
        left: all,
        right: [None; 3],
      },
    ),
    (
      "both",
      Layout::Linux {
        left: [Some(Close), None, None],
        right: [Some(Minimize), Some(Maximize), None],
      },
    ),
  ] {
    stage.cx.update(|cx| {
      stage.mako.update(cx, |mako, cx| {
        mako.header_layout = Some(layout);
        cx.notify();
      })
    });
    stage.draw();
    assert_eq!(stage.label("screens").as_deref(), Some("Screens"));
    assert_eq!(stage.label("Alerts").as_deref(), Some("Alerts, needs a look"));
    let row = stage.find("screens".into()).unwrap().bounds();
    let chip = stage.find("update-chip".into()).unwrap().bounds();
    stage.press(&["-"]);
    assert_eq!(stage.find("update-chip".into()).unwrap().bounds(), chip);
    stage.press(&["+"]);
    for id in [
      "pause",
      "redraw",
      "update-chip",
      "window-close",
      "window-minimize",
      "window-maximize",
    ] {
      if let Some(control) = stage.find(id.into()) {
        let bounds = control.bounds();
        assert!(
          bounds.bottom() <= row.top() && bounds.left() >= px(0.0) && bounds.right() <= px(560.0),
          "{name} {id} {bounds:?}"
        );
      } else {
        assert!(id.starts_with("window-") && (layout == Layout::None || id != "window-close"));
      }
    }
    for id in ["Overview", "Lookup", "Changes", "Alerts", "Servers", "Options", "Help"] {
      let bounds = stage.find(id.into()).unwrap().bounds();
      assert!(
        bounds.left() >= px(24.0) && bounds.right() <= px(536.0),
        "{name} {id} {bounds:?}"
      );
      assert_eq!(bounds.top(), row.top(), "{name} {id}");
    }
    stage.save(&format!("header-{name}"));
  }
  stage.turn_theme(Mode::Light);
  stage.save("header-light");
  stage.click("Help");
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Help);
  stage.resize(1800.0, 860.0);
  assert_eq!(stage.center("Help".into()).y, stage.center("pause".into()).y);
  stage.save("header-wide");
  stage.turn_theme(Mode::Dark);
  stage.save("header-wide-dark");
}
