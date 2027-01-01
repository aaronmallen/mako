#[cfg(target_os = "linux")]
use gpui_kit::Role;
use pretty_assertions::assert_eq;

use super::*;
#[cfg(target_os = "linux")]
use crate::icon::orb::dock::{self, Home};

/// Puts Mako into a system of its own and waits until the dock has the color.
#[cfg(target_os = "linux")]
fn install(stage: &mut Stage, files: dock::Files) {
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.orb.dock = dock::Dock::new(files);
      cx.notify();
    })
  });
  stage.draw();
}

/// Lets the pause after a pick pass.
#[cfg(target_os = "linux")]
fn settle(stage: &mut Stage) {
  stage.cx.advance_clock(dock::PAUSE);
  stage.cx.run_until_parked();
  stage.draw();
}

#[test]
fn it_changes_the_orb_and_returns_to_mako_green() {
  let mut stage = Stage::with_themes("orb = '#6cc6ff'", &[], hosts());
  stage.turn_theme(Mode::Dark);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  assert_eq!(stage.label("orb").unwrap(), "Color of the orb: #6cc6ff");
  stage.click("orb");
  stage.capture("orb-list");
  stage.click("orb-Blue");
  assert_eq!(stage.monitor.settings().orb(), Some(Gem::Blue));
  assert_eq!(stage.label("orb").unwrap(), "Color of the orb: Blue");
  stage.turn_theme(Mode::Light);
  stage.capture("orb-blue");
  stage.click("orb");
  stage.click("orb-Mako green");
  assert_eq!(stage.monitor.settings().orb(), None);
  assert_eq!(stage.label("orb").unwrap(), "Color of the orb: Mako green");
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.orb.failed = true;
      cx.notify();
    })
  });
  stage.draw();
  assert!(stage.shows("orb-warning"));
}

#[test]
fn it_draws_the_orb_in_the_header_once_for_each_scale_and_color() {
  fn header(stage: &mut Stage) -> std::sync::Arc<gpui_kit::RenderImage> {
    stage.draw();
    stage.cx.update(|cx| stage.mako.read(cx).orb.header.clone())
  }
  let mut stage = Stage::new(hosts());
  for (scale, edge) in [(1.0, 34), (1.5, 51), (2.0, 68)] {
    stage.cx.simulate_window_scale_factor_change(stage.window, scale);
    stage.cx.run_until_parked();
    let drawn = header(&mut stage);
    assert_eq!(drawn.size(0).width.0, edge);
    stage.capture(&format!("orb-header-{edge}"));
    assert_eq!(header(&mut stage).id, drawn.id);
  }
  let green = header(&mut stage);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.click("orb");
  stage.click("orb-Blue");
  assert_ne!(header(&mut stage).id, green.id);
}

#[cfg(target_os = "linux")]
#[test]
fn it_puts_the_color_in_the_dock_and_says_when_that_failed() {
  let mut stage = Stage::new(hosts());
  let place = dock::tests::Place::new();
  let data = place.files.data.clone();
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  let shot = |stage: &mut Stage, name: &str| {
    for (mode, end) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
      stage.turn_theme(mode);
      stage.capture(&format!("orb-dock-{name}-{end}"));
    }
  };
  shot(&mut stage, "missing");
  let (files, _root) = place.split();
  install(&mut stage, files);
  shot(&mut stage, "green");
  let pick = |stage: &mut Stage, name: &str| {
    stage.click("orb");
    stage.click(SharedString::from(format!("orb-{name}")));
  };
  let launcher = data.join("applications/mako.desktop");
  pick(&mut stage, "Blue");
  assert!(!launcher.exists());
  settle(&mut stage);
  assert!(launcher.exists() && !stage.shows("orb-warning"));
  shot(&mut stage, "blue");
  // A file in the place of the folder stops each write.
  std::fs::rename(data.join("applications"), data.join("away")).unwrap();
  std::fs::write(data.join("applications"), "").unwrap();
  pick(&mut stage, "Gold");
  settle(&mut stage);
  assert_eq!(stage.find("orb-warning".into()).unwrap().role(), Some(Role::Status));
  assert!(
    stage
      .label("orb-warning")
      .unwrap()
      .starts_with("The dock still has the old color")
  );
  assert_eq!(stage.monitor.settings().orb(), Some(Gem::Gold));
  shot(&mut stage, "failed");
  // The same color again is another try.
  std::fs::remove_file(data.join("applications")).unwrap();
  std::fs::rename(data.join("away"), data.join("applications")).unwrap();
  pick(&mut stage, "Gold");
  settle(&mut stage);
  assert!(!stage.shows("orb-warning"));
  let stuck = data.join("mako/orb-stuck.png");
  std::fs::create_dir(&stuck).unwrap();
  pick(&mut stage, "Mako green");
  settle(&mut stage);
  assert!(
    stage
      .label("orb-warning")
      .unwrap()
      .starts_with("The dock may keep the old color")
  );
  shot(&mut stage, "green-failed");
  std::fs::remove_dir(&stuck).unwrap();
  pick(&mut stage, "Mako green");
  settle(&mut stage);
  assert!(!launcher.exists() && !stage.shows("orb-warning"));
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.orb.dock.home = Home::Foreign;
      cx.notify();
    })
  });
  shot(&mut stage, "foreign");
}

#[cfg(target_os = "linux")]
#[test]
fn it_puts_the_last_color_in_the_dock_also_when_mako_quits_right_after_the_pick() {
  let mut stage = Stage::new(hosts());
  let place = dock::tests::Place::new();
  let data = place.files.data.clone();
  let (files, _root) = place.split();
  install(&mut stage, files);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.click("orb");
  stage.click("orb-Blue");
  assert!(!data.exists());
  stage.cx.update(|cx| cx.shutdown());
  assert!(data.join("applications/mako.desktop").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn it_says_that_a_color_adds_the_appimage_to_the_app_menu() {
  let mut stage = Stage::new(hosts());
  let (files, _root) = dock::tests::Place::with_appimage("Mako.AppImage").split();
  let launcher = files.data.join("applications/dev.aaronmallen.mako.desktop");
  install(&mut stage, files);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.capture("orb-appimage-green");
  stage.click("orb");
  stage.click("orb-Blue");
  settle(&mut stage);
  assert!(launcher.exists());
  stage.capture("orb-appimage-blue");
  stage.resize(560.0, 1330.0);
  stage.capture("orb-appimage-narrow");
}
