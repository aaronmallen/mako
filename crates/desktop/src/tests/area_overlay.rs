//! The option "Area overlay".

use pretty_assertions::assert_eq;

use super::*;

#[test]
fn it_changes_at_once_and_is_saved() {
  let mut stage = Stage::new(hosts());
  stage.press(&["o"]);
  stage.turn_options(OptionsPage::Graphs);
  assert!(stage.monitor.settings().area_overlay());
  // It stands between "Graph smoothing" and "Graph titles".
  let tops = ["Graph smoothing: Off", "Area overlay: On", "Graph titles: On"].map(|name| stage.area(name).top());
  assert!(tops.is_sorted(), "{tops:?}");
  for (name, is_on) in [("Off", false), ("On", true)] {
    stage.click(SharedString::from(format!("Area overlay: {name}")));
    assert_eq!(stage.monitor.settings().area_overlay(), is_on);
    stage.save(&format!("area-option-{name}"));
  }
}

#[test]
fn it_keeps_a_choice_made_outside_mako() {
  const CHILD: &str = "MAKO_TEST_AREA_OVERLAY";
  if std::env::var_os(CHILD).is_none() {
    let name = std::thread::current().name().unwrap().to_owned();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
      .args(["--exact", &name])
      .env(CHILD, "1")
      .env("MAKO_AREA_OVERLAY", "false")
      .output()
      .unwrap();
    let said = String::from_utf8_lossy(&child.stdout);
    assert!(child.status.success() && said.contains("1 passed"), "{said}");
    return;
  }
  let mut stage = Stage::new(hosts());
  stage.press(&["o"]);
  stage.turn_options(OptionsPage::Graphs);
  assert_eq!(
    stage.label("area_overlay-outside").as_deref(),
    Some("Set outside Mako, by MAKO_AREA_OVERLAY")
  );
  stage.click("Area overlay: On");
  assert!(!stage.monitor.settings().area_overlay());
}
