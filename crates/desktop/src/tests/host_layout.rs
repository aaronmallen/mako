use mako_config::Panel;
use pretty_assertions::assert_eq;

use super::*;

const SIX: &str = "layout = [[['cpu','gpu','memory','storage','network','tasks']]]";
const THREE: &str = "layout = [[['cpu'],['gpu'],['memory']], [['storage'],['network']], [['tasks']]]";

fn apps(count: usize) -> Snapshot {
  let apps = (0..count)
    .map(|index| {
      App::default()
        .with_name(format!("app{index:03}"))
        .with_state(AppState::Running)
    })
    .collect();
  Snapshot::default()
    .with_at(mako_model::now())
    .with_tasks(Tasks::Apps(apps))
}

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

fn processes(count: u32) -> Snapshot {
  let rows = (0..count)
    .map(|id| Process::new(id, "compiler", "dev", 1., 1024))
    .collect();
  Snapshot::default()
    .with_at(mako_model::now())
    .with_tasks(Tasks::Processes(rows))
}

#[test]
fn it_brings_a_tab_forward_before_hiding_it_by_key_or_button() {
  for click in [false, true] {
    let mut stage = arranged("layout = [[['cpu','gpu'],['memory']]]");
    let press = |stage: &mut Stage, index: usize| {
      if click {
        stage.click(gpui_kit::ElementId::from(("panel", index)));
      } else {
        stage.press(&[&(index + 1).to_string()]);
      }
    };
    let state = |stage: &mut Stage| {
      stage
        .cx
        .update_window(stage.window, |_, window, _| {
          window
            .find(gpui_kit::ElementId::from(("panel", 1usize)))
            .label()
            .unwrap()
            .to_owned()
        })
        .unwrap()
    };
    let before = stage.monitor.settings();
    assert_eq!(state(&mut stage), "2 GPU, behind a tab");
    press(&mut stage, 1);
    assert_eq!(state(&mut stage), "2 GPU, shown");
    assert!(stage.shows("panel-Gpu"));
    assert_eq!(stage.monitor.settings(), before);
    press(&mut stage, 1);
    assert_eq!(state(&mut stage), "2 GPU, hidden");
    assert!(stage.shows("panel-Cpu") && !stage.shows("tab-Gpu"));
    assert!(
      !stage.monitor.settings().hosts()[0]
        .panels()
        .as_ref()
        .unwrap()
        .contains(&Panel::Gpu)
    );
    press(&mut stage, 1);
    assert!(stage.shows("panel-Gpu"));
    stage.click("tab-Cpu");
    assert_eq!(state(&mut stage), "2 GPU, behind a tab");
    press(&mut stage, 2);
    assert!(!stage.shows("panel-Memory"));
    stage.save("host-panel-buttons");
    press(&mut stage, 2);
    assert!(stage.shows("panel-Memory"));
  }
}

#[test]
fn it_filters_a_list_behind_a_tab_or_hidden() {
  for key in ["f", "/"] {
    let mut stage = arranged(SIX);
    stage.press(&[key]);
    assert!(stage.is_typing() && stage.shows("panel-Tasks"));
    stage.press(&["escape", "6"]);
    assert!(!stage.shows("tab-Tasks"));
    stage.press(&[key]);
    assert!(stage.is_typing() && stage.shows("panel-Tasks"));
  }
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
fn it_hands_the_wheel_to_the_page_at_the_end_of_the_list() {
  let mut stage = arranged("layout = [[['tasks'],['gpu']]]");
  stage.resize(1000., 850.);
  stage.change_host(1, &Event::Snapshot(Box::new(processes(50))));
  let table = stage.area("tasks");
  stage.turn_wheel(table.center(), -4000.);
  assert_eq!(stage.area("tasks"), table);
  stage.turn_wheel(table.center(), -100.);
  assert!(stage.area("tasks").top() < table.top());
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
fn it_keeps_the_list_height_for_apps_containers_and_processes_with_no_rows() {
  for layout in [
    "layout = [[['tasks'],['gpu']]]",
    "layout = [[['tasks','memory'],['gpu']]]",
  ] {
    let mut stage = arranged(layout);
    for snapshot in [processes(0), apps(0), apps(1).with_containers(Some(Vec::new()))] {
      let containers = snapshot.containers().is_some();
      stage.change_host(1, &Event::Snapshot(Box::new(snapshot)));
      if containers {
        stage.click("List: Containers");
      }
      assert_eq!(stage.label("tasks-empty").as_deref(), Some("Nothing to list."));
      assert!(stage.area("tasks").size.height >= px(300.));
    }
  }
}

#[test]
fn it_keeps_the_rows_short_beside_a_graph_and_full_length_alone() {
  let mut stage = arranged("layout = [[['tasks'],['gpu'],['memory']]]");
  stage.resize(1296., 1200.);
  for count in [3, 50] {
    stage.change_host(1, &Event::Snapshot(Box::new(processes(count))));
    let panel = stage.area("panel-Tasks");
    assert_eq!(panel.size.height, stage.area("panel-Gpu").size.height);
    assert!(panel.size.height < px(900.), "{panel:?}");
    stage.save(&format!("tasks-{count}"));
  }
  stage.resize(951., 1200.);
  assert!(stage.area("panel-Tasks").size.height > px(2300.));
  stage.resize(1296., 1200.);
  stage.press(&["2", "3"]);
  assert!(stage.area("panel-Tasks").size.height > px(2300.));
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
  focus(&mut stage, Panel::Cpu);
  stage.press(&["3"]);
  assert!(page_has_focus(&mut stage));
  assert!(!stage.shows("tab-Cpu"));
  stage.press(&["3"]);
  assert!(stage.shows("panel-Memory"));
}

#[test]
fn it_reveals_an_app_when_the_keyboard_reaches_it() {
  let mut stage = arranged("layout = [[['tasks'],['gpu']]]");
  stage.change_host(1, &Event::Snapshot(Box::new(apps(20))));
  stage.resize(1000., 1000.);
  stage.click("app-app000");
  for _ in 0..70 {
    if stage.find("app-app010".into()).unwrap().focused() == Some(true) {
      break;
    }
    stage.press(&["tab"]);
  }
  assert_eq!(stage.find("app-app010".into()).unwrap().focused(), Some(true));
  let app = stage.area("app-app010");
  assert!(
    app.top() >= stage.area("CPU").bottom() && app.bottom() <= stage.area("tasks").bottom(),
    "{app:?}"
  );
}

#[test]
fn it_scrolls_apps_under_the_heading_and_keeps_the_offset_across_tabs() {
  let mut stage = arranged("layout = [[['tasks','cpu'],['gpu']]]");
  stage.change_host(1, &Event::Snapshot(Box::new(apps(200))));
  stage.resize(1000., 950.);
  let head = stage.area("CPU");
  let first = stage.area("app-app000");
  stage.turn_wheel(first.center(), -140.);
  assert_eq!(stage.area("CPU"), head);
  let after = stage.area("app-app000").top();
  assert!(after < first.top(), "{first:?} {after:?}");
  stage.change_host(1, &Event::Snapshot(Box::new(apps(200))));
  stage.press(&["r", "r"]);
  stage.click("tab-Cpu");
  stage.click("tab-Tasks");
  assert_eq!(stage.area("app-app000").top(), after);
  stage.press(&["f"]);
  stage.write("app0");
  assert!(stage.area("app-app000").top() >= stage.area("CPU").bottom());
  stage.write("z");
  assert_eq!(
    stage.label("tasks-empty").as_deref(),
    Some("No name matches this filter.")
  );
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
