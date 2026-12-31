use pretty_assertions::assert_eq;

use super::*;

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
