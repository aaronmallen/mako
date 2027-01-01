use mako_config::{Layout, Panel, Place};
use pretty_assertions::assert_eq;

use super::*;

const EIGHT: &str = "layout = [[['cpu','gpu','memory','storage','network','latency','load','tasks']]]";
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

fn begin(stage: &mut Stage, id: &'static str) {
  let start = stage.center(id.into());
  stage.pointer(start, false, true);
  stage.pointer(start + gpui_kit::point(px(12.), px(6.)), true, false);
}

fn drop_on(stage: &mut Stage, target: &str) {
  let end = stage.center(target.to_owned().into());
  stage.pointer(end, true, false);
  stage.pointer(end, true, false);
  stage.release(end);
}

fn focus(stage: &mut Stage, panel: Panel) {
  let handle = stage.read(|mako| mako.host_screen.panel_focus(panel));
  stage
    .cx
    .update_window(stage.window, |_, window, cx| window.focus(&handle, cx))
    .unwrap();
  stage.draw();
}

fn focus_reset(stage: &mut Stage) {
  for _ in 0..80 {
    if stage.find("reset-host-layout".into()).unwrap().focused() == Some(true) {
      return;
    }
    stage.press(&["tab"]);
  }
  panic!("Tab did not reach Reset layout");
}

fn layout(stage: &Stage) -> Option<Layout<Panel>> {
  stage.monitor.settings().hosts()[0].layout().clone()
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
fn it_does_not_drag_controls_graphs_or_rows() {
  let mut stage = arranged("");
  stage.resize(1360., 3400.);
  for id in [
    "CPU graph: Total",
    "chart-Cpu",
    "next-interface",
    "reset-totals",
    "CPU",
    "tasks",
    "handle-Cpu",
  ] {
    if id == "handle-Cpu" {
      stage.click(id);
    } else {
      begin(&mut stage, id);
    }
    assert!(!stage.shows("Above: Gpu"), "{id}");
    stage.release(gpui_kit::point(px(1.), px(1.)));
    assert_eq!(layout(&stage), None);
  }
  let core = stage
    .cx
    .update_window(stage.window, |_, window, _| {
      window
        .find(gpui_kit::ElementId::from(("core", 0usize)))
        .bounds()
        .center()
    })
    .unwrap();
  stage.pointer(core, false, true);
  stage.pointer(core + gpui_kit::point(px(12.), px(6.)), true, false);
  assert!(!stage.shows("Above: Gpu"));
  stage.release(core);
  stage.press(&["f"]);
  begin(&mut stage, "task-filter");
  assert!(!stage.shows("Above: Gpu"));
  stage.release(gpui_kit::point(px(1.), px(1.)));
  stage.press(&["escape"]);
  stage.change_host(1, &Event::Snapshot(Box::new(apps(3).with_containers(Some(Vec::new())))));
  begin(&mut stage, "app-app000");
  assert!(!stage.shows("Above: Gpu"));
  stage.release(gpui_kit::point(px(1.), px(1.)));
  stage.click("List: Containers");
  stage.drag("handle-Tasks", "Onto: Cpu", "");
  assert!(stage.shows("tab-Tasks") && stage.shows("panel-Tasks"));
}

#[test]
fn it_does_not_offer_reset_without_a_valid_layout() {
  for source in ["", "layout = [[['cpu'],['cpu']]]"] {
    let mut stage = arranged(source);
    assert!(!stage.shows("reset-host-layout"));
    assert!(stage.shows("handle-Cpu"));
    stage.press(&["d"]);
    assert!(!stage.shows("reset-host-layout"));
  }
}

#[test]
fn it_drags_titles_and_tabs_to_each_place() {
  let mut stage = arranged("");
  stage.resize(1360., 2800.);
  let mut expected = Layout::first(&Panel::FIRST, &Panel::ALL);
  for (from, tab, to, onto, place) in [
    ("handle-Gpu", Panel::Gpu, "Onto: Cpu", Panel::Cpu, Place::Tabs),
    (
      "handle-Memory",
      Panel::Memory,
      "Before: Gpu",
      Panel::Gpu,
      Place::Before(Panel::Gpu),
    ),
    (
      "tab-Cpu",
      Panel::Cpu,
      "After: Gpu",
      Panel::Gpu,
      Place::After(Panel::Gpu),
    ),
    ("tab-Memory", Panel::Memory, "Left: Cpu", Panel::Cpu, Place::Left),
    ("handle-Storage", Panel::Storage, "Right: Cpu", Panel::Cpu, Place::Right),
    (
      "handle-Tasks",
      Panel::Tasks,
      "Above: Memory",
      Panel::Memory,
      Place::Above,
    ),
    (
      "handle-Network",
      Panel::Network,
      "Below: Tasks",
      Panel::Tasks,
      Place::Below,
    ),
    ("tab-Gpu", Panel::Gpu, "Onto: Network", Panel::Network, Place::Tabs),
  ] {
    stage.drag(from, to, if tab == Panel::Gpu { "panel-drag" } else { "" });
    expected = expected.moved(tab, onto, place).unwrap();
    assert_eq!(layout(&stage).as_ref(), Some(&expected), "{from} to {to}");
    assert!(stage.find(format!("panel-{tab:?}")).is_some());
    assert!(!stage.shows("Above: Cpu"));
  }
  assert_eq!(stage.monitor.settings().hosts()[1].layout(), &None);
}

#[test]
fn it_draws_low_graphs() {
  for smoothing in ["Off", "High"] {
    for (height, chart) in [(1, Some(60.0)), (900, None)] {
      let sizes = format!("sizes = [{{ row = [['network'], ['memory']], height = {height} }}]");
      let mut stage = arranged(&format!("layout = [[['network'],['memory']]]\n{sizes}"));
      stage.press(&["o"]);
      stage.turn_options(OptionsPage::Graphs);
      stage.click(SharedString::from(format!("Graph smoothing: {smoothing}")));
      stage.open(Screen::Host("workstation".into()));
      let (network, memory) = (stage.area("panel-Network"), stage.area("panel-Memory"));
      assert_eq!(network.size.height, memory.size.height);
      let area = stage.area("chart-Network");
      match chart {
        Some(chart) => assert_eq!(area.size.height, px(chart)),
        None => assert_eq!(network.size.height, px(height as f32)),
      }
      stage.pointer(area.center(), false, false);
      let mark = stage.area("tip-nearest").center();
      assert!(area.contains(&mark), "{mark:?} is not in {area:?}");
      stage.save(&format!("low-host-{smoothing}-{height}"));
    }
  }
}

#[test]
fn it_drops_in_a_narrow_window_using_the_wide_rows() {
  let mut stage = arranged("");
  stage.resize(560., 4200.);
  stage.drag("handle-Tasks", "Above: Memory", "");
  let first = Layout::first(&Panel::FIRST, &Panel::ALL);
  assert_eq!(layout(&stage), first.moved(Panel::Tasks, Panel::Memory, Place::Above));
  stage.resize(1360., 2400.);
  assert_eq!(stage.area("panel-Cpu").top(), stage.area("panel-Gpu").top());
  assert!(stage.area("panel-Tasks").top() < stage.area("panel-Memory").top());
}

#[test]
fn it_ends_a_drag_without_a_drop_when_a_panel_or_the_page_goes_away() {
  let mut stage = arranged("");
  for keys in [&["2"][..], &["d", "d"], &["escape"], &[]] {
    begin(&mut stage, "handle-Gpu");
    assert!(stage.shows("Above: Cpu"));
    stage.press(keys);
    stage.release(gpui_kit::point(px(2.), px(2.)));
    stage.draw();
    assert!(!stage.shows("Above: Cpu"));
    assert_eq!(layout(&stage), None);
    if !stage.shows("handle-Gpu") {
      stage.press(&["2"]);
    }
  }
}

#[test]
fn it_filters_a_list_behind_a_tab_or_hidden() {
  for key in ["f", "/"] {
    let mut stage = arranged(EIGHT);
    stage.press(&[key]);
    assert!(stage.is_typing() && stage.shows("panel-Tasks"));
    stage.press(&["escape", "6"]);
    assert!(!stage.shows("tab-Tasks"));
    stage.press(&[key]);
    assert!(stage.is_typing() && stage.shows("panel-Tasks"));
  }
}

#[test]
fn it_fits_eight_tabs_and_three_boxes_in_both_themes() {
  for (kind, line) in [("tabs", EIGHT), ("boxes", THREE)] {
    let mut stage = arranged(line);
    for mode in [Mode::Dark, Mode::Light] {
      stage.turn_theme(mode);
      for width in [560., 1000., 1360.] {
        stage.resize(width, 1400.);
        let cpu = stage.area("panel-Cpu");
        if line == EIGHT {
          for name in ["Cpu", "Gpu", "Memory", "Storage", "Network", "Latency", "Load", "Tasks"] {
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
fn it_keeps_a_drag_during_readings_and_uses_the_panels_shown_at_drop() {
  let mut stage = arranged("");
  stage.resize(1360., 3000.);
  let graph = stage.area("chart-Cpu").center();
  stage.pointer(graph, false, false);
  assert!(stage.shows("graph-tip"));
  begin(&mut stage, "handle-Tasks");
  stage.pointer(graph, true, false);
  assert!(!stage.shows("graph-tip"));
  for count in [3, 4, 5] {
    stage.change_host(1, &Event::Snapshot(Box::new(processes(count))));
    assert!(stage.shows("Above: Cpu"));
  }
  stage.press(&["2"]);
  assert!(!stage.shows("Above: Gpu"));
  drop_on(&mut stage, "Above: Cpu");
  let shown = Panel::ALL
    .into_iter()
    .filter(|panel| *panel != Panel::Gpu)
    .collect::<Vec<_>>();
  let first = Layout::first(&Panel::FIRST, &shown);
  assert_eq!(layout(&stage), first.moved(Panel::Tasks, Panel::Cpu, Place::Above));
  assert_eq!(stage.monitor.settings().hosts()[0].panels(), Some(shown));
  stage.press(&["2"]);
  assert_eq!(
    stage.area("panel-Gpu").top(),
    stage.area("panel-Cpu").bottom() + px(24.)
  );
}

#[test]
fn it_keeps_notes_and_their_focus_on_a_reset_click() {
  let mut lab = notes::Lab::new(1200., None);
  let stage = &mut lab.stage;
  stage
    .monitor
    .change_layout("box", &Panel::ALL, |layout| {
      layout.moved(Panel::Gpu, Panel::Cpu, Place::Tabs)
    })
    .unwrap();
  stage.open(Screen::Overview);
  stage.open(Screen::Host("box".into()));
  if !stage.read(|mako| mako.docs.is_open()) {
    stage.press(&["d"]);
  }
  stage.press(&["e"]);
  let field = stage.read(|mako| mako.docs.notes_field()).unwrap();
  let before = stage.cx.update(|cx| field.read(cx).value().to_string());
  stage.write("Keep");
  stage.click("reset-host-layout");
  stage.write(" this");
  assert_eq!(
    stage.cx.update(|cx| field.read(cx).value().to_string()),
    format!("Keep this{before}")
  );
  assert_eq!(layout(stage), None);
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
  let mut stage = arranged(EIGHT);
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
fn it_keeps_the_first_layout_when_saving_fails() {
  let mut stage = arranged("");
  std::fs::remove_file(stage.folder.path().join("config.toml")).unwrap();
  stage.drag("handle-Gpu", "Onto: Cpu", "");
  assert_eq!(layout(&stage), None);
  assert!(stage.shows("handle-Gpu") && !stage.shows("tab-Gpu"));
  assert!(
    stage
      .label("settings-error")
      .unwrap()
      .starts_with("The settings were not saved: ")
  );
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
fn it_keeps_the_reset_button_and_focus_when_the_write_fails() {
  let mut stage = arranged(EIGHT);
  let before = layout(&stage);
  focus_reset(&mut stage);
  std::fs::remove_file(stage.folder.path().join("config.toml")).unwrap();
  stage.press(&["enter"]);
  assert!(stage.shows("settings-error"));
  assert_eq!(layout(&stage), before);
  assert_eq!(stage.find("reset-host-layout".into()).unwrap().focused(), Some(true));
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
fn it_lays_out_unarranged_panels_in_pairs_then_three_and_tasks_alone() {
  let mut stage = arranged("");
  stage.resize(1360., 3000.);
  let mut top = stage.area("panel-Cpu").top();
  for row in [
    &["panel-Cpu", "panel-Gpu"][..],
    &["panel-Memory", "panel-Storage"],
    &["panel-Network", "panel-Latency", "panel-Load"],
    &["panel-Tasks"],
  ] {
    let width = (1312. - 24. * (row.len() as f32 - 1.)) / row.len() as f32;
    let areas: Vec<_> = row.iter().map(|panel| stage.area(panel)).collect();
    for (place, area) in areas.iter().enumerate() {
      let left = 24. + place as f32 * (width + 24.);
      assert_eq!(area.top(), top, "{row:?}");
      // A screen at double scale has half pixels.
      assert!((f32::from(area.left()) - left).abs() <= 0.5, "{row:?}: {area:?}");
      assert!((f32::from(area.size.width) - width).abs() <= 0.5, "{row:?}: {area:?}");
    }
    top = areas[0].bottom() + px(24.);
  }
  stage.press(&["2"]);
  assert_eq!(stage.area("panel-Memory").left(), px(692.));
  // Six are left, so no row has three.
  let [network, latency, load] = ["panel-Network", "panel-Latency", "panel-Load"].map(|id| stage.area(id));
  assert_eq!(latency.top(), load.top());
  assert!(network.top() < latency.top());
  // Where three do not fit, the third goes under the other two.
  stage.press(&["2"]);
  stage.resize(1000., 5000.);
  let [network, latency, load] = ["panel-Network", "panel-Latency", "panel-Load"].map(|id| stage.area(id));
  assert_eq!(network.top(), latency.top());
  assert_eq!(load.top(), network.bottom() + px(24.));
  assert!(load.bottom() < stage.area("panel-Tasks").top());
  stage.press(&["2"]);
  stage.resize(560., 5000.);
  let cpu = stage.area("panel-Cpu");
  assert_eq!(cpu.size.width, px(512.));
  assert_eq!(stage.area("panel-Memory").top(), cpu.bottom() + px(24.));
}

#[test]
fn it_moves_no_panel_when_reset_layout_comes_or_goes() {
  let snapshot = hosts()[0].snapshot().clone().unwrap();
  for length in [6, 11, 16, 24, 40, 60] {
    let name = "n".repeat(length);
    let [with, without] = [THREE, ""].map(|layout| {
      let source = format!("[[hosts]]\nname = '{name}'\nsource = 'ssh'\naddress = '127.0.0.1:1'\n{layout}");
      let state = host(&name, SourceType::Ssh, Gem::Blue, 38.0, &snapshot);
      let mut stage = Stage::with_themes(&source, &[], vec![state]);
      stage.open(Screen::Host(name.clone()));
      [1360.0, 1200.0, 1000.0, 800.0, 560.0].map(|width| {
        stage.resize(width, 1400.0);
        assert_eq!(stage.shows("reset-host-layout"), !layout.is_empty());
        stage.area("panel-Cpu").top()
      })
    });
    assert_eq!(with, without, "{length}");
  }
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
fn it_refuses_a_fourth_box_including_a_hidden_one() {
  for hidden in [false, true] {
    let mut stage = arranged("layout = [[['cpu','gpu'],['memory'],['storage']]]");
    stage.resize(1360., 2600.);
    if hidden {
      stage.press(&["4"]);
    }
    let before = layout(&stage).unwrap();
    begin(&mut stage, "handle-Network");
    let reason = if hidden {
      "Row is full. It also holds a hidden panel"
    } else {
      "Row is full"
    };
    assert_eq!(stage.label("Right: Cpu").as_deref(), Some(reason));
    drop_on(&mut stage, "Right: Cpu");
    stage.drag("tab-Gpu", "Left: Memory", "");
    assert_eq!(layout(&stage).as_ref(), Some(&before));
    stage.drag("handle-Memory", "Left: Cpu", "");
    let left = before.moved(Panel::Memory, Panel::Cpu, Place::Left).unwrap();
    assert_eq!(layout(&stage).as_ref(), Some(&left));
    stage.drag("handle-Memory", "Right: Cpu", "");
    assert_eq!(layout(&stage), left.moved(Panel::Memory, Panel::Cpu, Place::Right));
  }
}

#[test]
fn it_resets_during_a_drag_and_drops_into_the_first_rows() {
  let mut stage = arranged(THREE);
  stage.resize(1360., 3000.);
  begin(&mut stage, "handle-Tasks");
  focus_reset(&mut stage);
  stage.press(&["enter"]);
  assert_eq!(layout(&stage), None);
  drop_on(&mut stage, "Above: Memory");
  assert_eq!(
    layout(&stage),
    Layout::first(&Panel::FIRST, &Panel::ALL).moved(Panel::Tasks, Panel::Memory, Place::Above)
  );
}

#[test]
fn it_resets_in_live_and_all_docs_and_returns_keyboard_focus_to_the_name() {
  for keys in [&[][..], &["d", "1"], &["d", "2"], &["d", "3"]] {
    let mut stage = arranged(EIGHT);
    stage.press(keys);
    focus_reset(&mut stage);
    stage.press(&["enter"]);
    assert_eq!(layout(&stage), None, "{keys:?}");
    assert!(!stage.shows("reset-host-layout"));
    assert_eq!(
      stage.find("host-name".into()).unwrap().focused(),
      Some(true),
      "{keys:?}"
    );
    assert_eq!(
      stage.label("layout-reset").as_deref(),
      Some("The panels of workstation are back in their first order and size.")
    );
  }
}

#[test]
fn it_resets_only_the_middle_host_and_keeps_the_panel_order_while_paused() {
  let mut source = String::from("panel_order = ['memory','gpu','cpu']\n");
  for (i, name) in ["one", "workstation", "nas-01"].into_iter().enumerate() {
    source.push_str(&format!(
      "[[hosts]]\nname = '{name}'\nsource = 'ssh'\naddress = '127.0.0.1:{}'\n{EIGHT}\n",
      i + 1
    ));
  }
  let mut stage = Stage::with_themes(&source, &[], hosts());
  stage.open(Screen::Host("workstation".into()));
  let before = stage.monitor.settings();
  stage.click("reset-host-layout");
  let after = stage.monitor.settings();
  assert_eq!(before.overview(), after.overview());
  for i in [0, 2] {
    assert_eq!(before.hosts()[i], after.hosts()[i]);
  }
  assert_eq!(after.hosts()[1].layout(), &None);
  assert_eq!(stage.area("panel-Memory").top(), stage.area("panel-Gpu").top());
  assert!(stage.area("panel-Cpu").top() > stage.area("panel-Memory").top());
  stage.press(&["1", "1"]);
  let edited = before.hosts()[1].clone().with_description("Changed".into());
  stage.monitor.edit_host("workstation", edited, "").unwrap();
  let saved = std::fs::read_to_string(stage.folder.path().join("config.toml")).unwrap();
  let mut again = Stage::with_themes(&saved, &[], hosts());
  again.open(Screen::Host("workstation".into()));
  assert!(!again.shows("reset-host-layout"));
}

#[test]
fn it_resets_with_all_panels_hidden_and_keeps_them_hidden() {
  let mut stage = arranged(THREE);
  stage.press(&["1", "2", "3", "4", "5", "6", "7", "8"]);
  assert_eq!(
    stage.label("no-panels").as_deref(),
    Some("All eight panels are hidden. Press 1 to 8 to bring one back.")
  );
  stage.click("reset-host-layout");
  assert_eq!(layout(&stage), None);
  assert_eq!(stage.monitor.settings().hosts()[0].panels(), Some(vec![]));
  assert!(!stage.shows("panel-Cpu"));
  stage.press(&["1"]);
  assert!(stage.shows("panel-Cpu") && !stage.shows("reset-host-layout"));
}

#[test]
fn it_resets_without_a_reading_even_when_the_host_is_down() {
  use mako_model::{Update, UpdateOrders, UpdateState};
  for events in [
    vec![],
    vec![Event::Connected("up".into())],
    vec![docs::offline()],
    vec![Event::Disconnected {
      cause: Cause::NoAnswer,
      reason: "Stopped".into(),
      stop: Some(Stop::KeyOwner),
    }],
    vec![
      Event::Connected("up".into()),
      docs::greeting(Some(true), Some(UpdateOrders::Accepted)),
      Event::Update(Update {
        attempt: 1,
        state: UpdateState::Installing,
      }),
      docs::offline(),
    ],
  ] {
    let name = "a".repeat(60);
    let state = docs::made(&name, SourceType::Agent, &events);
    let source = format!("[[hosts]]\nname = '{name}'\nsource = 'ssh'\naddress = '127.0.0.1:1'\n{EIGHT}");
    let mut stage = Stage::with_themes(&source, &[], vec![state]);
    stage.open(Screen::Host(name));
    stage.resize(560., 1200.);
    for id in ["host-name", "reset-host-layout", "Docs"] {
      assert!(stage.area(id).right() <= px(560.));
    }
    stage.save("reset-narrow");
    stage.click("reset-host-layout");
    assert_eq!(layout(&stage), None);
  }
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
fn it_scrolls_a_drag_from_processes_to_above_cpu() {
  let mut stage = arranged("");
  stage.resize(1360., 860.);
  stage.press(&["end"]);
  let page = stage.read(|mako| mako.scroll.clone());
  let mut edge = page.bounds().center();
  edge.x = stage.area("panel-Cpu").center().x;
  edge.y = page.bounds().top() + px(30.);
  let start = page.offset();
  stage.pointer(edge, false, false);
  stage.draw();
  assert_eq!(page.offset(), start);
  begin(&mut stage, "handle-Tasks");
  stage.pointer(edge, true, false);
  stage.wait("CPU scrolled under the pointer", |stage| {
    stage.area("panel-Cpu").top() < edge.y
      && stage.area("panel-Cpu").bottom() > edge.y + px(180.)
      && stage.area("Above: Cpu").contains(&edge)
  });
  stage.release(edge);
  assert_eq!(
    layout(&stage),
    Layout::first(&Panel::FIRST, &Panel::ALL).moved(Panel::Tasks, Panel::Cpu, Place::Above)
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
fn it_scrolls_down_until_the_pointer_leaves_the_edge_or_the_drag_ends() {
  let mut stage = arranged("");
  stage.resize(1360., 860.);
  let page = stage.read(|mako| mako.scroll.clone());
  let middle = page.bounds().center();
  let mut edge = middle;
  edge.y = page.bounds().bottom() - px(4.);
  begin(&mut stage, "handle-Cpu");
  stage.pointer(edge, true, false);
  stage.wait("the page moved", |_| page.offset().y < px(-60.));
  stage.pointer(middle, true, false);
  let stopped = page.offset();
  stage.draw();
  assert_eq!(page.offset(), stopped);
  stage.send(gpui_kit::PlatformInput::Scroll(gpui_kit::ScrollEvent {
    delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-80.))),
    position: middle,
    ..Default::default()
  }));
  assert!(stage.shows("Above: Gpu"));
  assert!(page.offset().y < stopped.y);
  stage.pointer(edge, true, false);
  stage.press(&["escape"]);
  let stopped = page.offset();
  stage.draw();
  assert_eq!(page.offset(), stopped);
  stage.release(edge);
  assert_eq!(layout(&stage), None);
}

#[test]
fn it_stops_a_drag_on_disconnect() {
  let mut stage = arranged("");
  begin(&mut stage, "handle-Gpu");
  stage.change_host(
    1,
    &Event::Disconnected {
      cause: Cause::NoAnswer,
      reason: "No route".into(),
      stop: None,
    },
  );
  stage.change_host(1, &Event::Connected("agent".into()));
  stage.change_host(1, &Event::Snapshot(Box::new(processes(3))));
  assert!(!stage.shows("Above: Cpu"));
  stage.release(gpui_kit::point(px(10.), px(10.)));
  assert_eq!(layout(&stage), None);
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
