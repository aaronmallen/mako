use mako_config::Panel;
use pretty_assertions::assert_eq;

use super::*;

const SIX: &str = "layout = [[['cpu','gpu','memory','storage','network','tasks']]]";
const THREE: &str = "layout = [[['cpu'],['gpu'],['memory']], [['storage'],['network']], [['tasks']]]";

fn arranged(line: &str) -> Stage {
  let source = format!(
    "[[hosts]]\nname = 'workstation'\nsource = 'ssh'\naddress = '127.0.0.1:1'\n{line}\n[[hosts]]\nname = 'nas-01'\nsource = 'ssh'\naddress = '127.0.0.1:2'\n{line}\n"
  );
  let mut stage = Stage::with_themes(&source, &[], hosts());
  stage.open(Screen::Host("workstation".into()));
  stage
}

fn focus(stage: &mut Stage, panel: Panel) {
  let handle = stage.read(|mako| mako.host_screen.panel_focus(panel));
  stage
    .cx
    .update_window(stage.window, |_, window, cx| window.focus(&handle, cx))
    .unwrap();
  stage.draw();
}

#[test]
fn it_fits_six_tabs_and_three_boxes_in_both_themes() {
  for (kind, line) in [("tabs", SIX), ("boxes", THREE)] {
    let mut stage = arranged(line);
    for mode in [Mode::Dark, Mode::Light] {
      stage.turn_theme(mode);
      for width in [560., 1000., 1360.] {
        stage.resize(width, 1400.);
        let cpu = stage.area("panel-Cpu");
        if line == SIX {
          for name in ["Cpu", "Gpu", "Memory", "Storage", "Network", "Tasks"] {
            let tab = stage.area(&format!("tab-{name}"));
            assert!(tab.left() >= cpu.left() && tab.right() <= cpu.right());
            assert!(tab.size.width >= px(120.) && tab.size.height >= px(48.));
          }
        } else {
          let memory = stage.area("panel-Memory");
          assert_eq!(cpu.top() == memory.top(), width == 1360.);
        }
        stage.save(&format!("host-{kind}-{mode:?}-{width}"));
      }
    }
  }
}

#[test]
fn it_keeps_readings_behind_tabs_and_clears_the_tip() {
  let mut stage = arranged("layout = [[['cpu','gpu'],['memory'],['storage']]]");
  stage.resize(1296., 1500.);
  let at = stage.area("chart-Cpu").center();
  stage.pointer(at, false, false);
  assert!(stage.label("graph-tip").unwrap().contains("CPU"));
  focus(&mut stage, Panel::Gpu);
  stage.press(&["enter"]);
  assert!(!stage.shows("graph-tip"));
  let at = stage.area("chart-Gpu").center();
  stage.pointer(at, false, false);
  assert!(stage.label("graph-tip").unwrap().contains("GPU 57%"));
  stage.open(Screen::Host("nas-01".into()));
  stage.click("tab-Gpu");
  assert_eq!(stage.label("gpu-empty").as_deref(), Some("This host reports no GPU."));
}

#[test]
fn it_keeps_tabs_per_host_without_writing_them() {
  let mut stage = arranged(SIX);
  let before = stage.monitor.settings();
  stage.click("tab-Gpu");
  assert!(stage.shows("panel-Gpu"));
  stage.open(Screen::Host("nas-01".into()));
  assert!(stage.shows("panel-Cpu"));
  stage.click("tab-Memory");
  stage.open(Screen::Host("workstation".into()));
  assert!(stage.shows("panel-Gpu"));
  assert_eq!(stage.monitor.settings(), before);
  stage.press(&["d", "d"]);
  assert!(stage.shows("panel-Gpu"));
  stage.click("tab-Memory");
  stage.press(&["3"]);
  assert!(stage.shows("panel-Gpu"));
  assert!(!stage.shows("tab-Memory"));
  stage.press(&["3"]);
  assert!(stage.shows("panel-Memory"));
  stage.press(&["f"]);
  assert!(stage.shows("panel-Tasks") && stage.is_typing());
  stage.click("tab-Cpu");
  assert!(!stage.is_typing());
  stage.press(&["1"]);
  assert!(stage.shows("panel-Tasks"));
}

#[test]
fn it_lays_out_unarranged_panels_in_pairs_and_tasks_alone() {
  let mut stage = arranged("");
  stage.resize(1360., 3000.);
  let mut top = stage.area("panel-Cpu").top();
  for (left, right) in [
    ("panel-Cpu", Some("panel-Gpu")),
    ("panel-Memory", Some("panel-Storage")),
    ("panel-Network", None),
    ("panel-Tasks", None),
  ] {
    let area = stage.area(left);
    assert_eq!((area.left(), area.top()), (px(24.), top));
    assert_eq!(area.size.width, px(if left == "panel-Tasks" { 1312. } else { 644. }));
    if let Some(right) = right {
      let other = stage.area(right);
      assert_eq!((other.left(), other.top(), other.size.width), (px(692.), top, px(644.)));
    }
    top = area.bottom() + px(24.);
  }
  stage.press(&["2"]);
  assert_eq!(stage.area("panel-Memory").left(), px(692.));
  stage.resize(560., 5000.);
  let cpu = stage.area("panel-Cpu");
  assert_eq!(cpu.size.width, px(512.));
  assert_eq!(stage.area("panel-Memory").top(), cpu.bottom() + px(24.));
}

#[test]
fn it_opens_tabs_by_keyboard_and_returns_focus_when_the_bar_goes() {
  let page_has_focus = |stage: &mut Stage| {
    let handle = stage.read(|mako| mako.focus.clone());
    stage
      .cx
      .update_window(stage.window, |_, window, _| handle.is_focused(window))
      .unwrap()
  };
  let mut stage = arranged("layout = [[['cpu','gpu','memory']]]");
  focus(&mut stage, Panel::Gpu);
  stage.press(&["enter"]);
  assert!(stage.shows("panel-Gpu"));
  stage.press(&["2"]);
  assert!(page_has_focus(&mut stage));
  assert!(stage.shows("panel-Cpu"));
  focus(&mut stage, Panel::Memory);
  stage.press(&["space"]);
  assert!(stage.shows("panel-Memory"));
  stage.press(&["1"]);
  assert!(page_has_focus(&mut stage));
  assert!(!stage.shows("tab-Memory"));
  stage.press(&["1"]);
  assert!(stage.shows("panel-Cpu"));
}

#[test]
fn it_wraps_at_the_two_widths_without_changing_the_layout() {
  let mut stage = arranged(THREE);
  let before = stage.monitor.settings();
  for width in [1296., 1295., 952., 951., 1296.] {
    stage.resize(width, 3200.);
    let [cpu, gpu, memory] = ["panel-Cpu", "panel-Gpu", "panel-Memory"].map(|id| stage.area(id));
    assert_eq!(cpu.top() == gpu.top(), width >= 952.);
    assert_eq!(cpu.top() == memory.top(), width >= 1296.);
    if width < 1296. {
      assert_eq!(memory.size.width, px(width - 48.));
    }
    assert_eq!(stage.area("panel-Tasks").size.width, px(width - 48.));
  }
  assert_eq!(stage.monitor.settings(), before);
}
