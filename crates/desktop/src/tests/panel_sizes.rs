use mako_config::{Layout, Panel};
use pretty_assertions::assert_eq;

use super::{host_heights::full, *};

const ALL: [&str; 8] = ["Cpu", "Gpu", "Memory", "Storage", "Network", "Latency", "Load", "Tasks"];
pub(super) const THREE: &str = "layout = [[['cpu'],['memory'],['storage']], [['network','gpu']], [['tasks']]]";

impl Stage {
  fn bounds(&mut self) -> Vec<gpui_kit::Bounds<gpui_kit::Pixels>> {
    let boxes = ALL.iter().filter_map(|panel| self.find(format!("panel-{panel}")));
    boxes.map(|panel| panel.bounds()).collect()
  }

  pub(super) fn panel_height(&mut self, panel: &str) -> f32 {
    // A screen at double scale has half pixels, and a saved height none.
    f32::from(self.area(&format!("panel-{panel}")).size.height).round()
  }

  /// Keeps the readings of the test, which the key for it takes from the monitor.
  fn pause(&mut self) {
    self.mako.update(&mut self.cx, |mako, _| mako.paused = true);
  }

  pub(super) fn saved_layout(&self) -> Option<Layout<Panel>> {
    self.monitor.settings().hosts()[0].layout().clone()
  }
}

/// The page of nas-01, which has these settings. Another host stands beside it.
pub(super) fn page(width: f32, settings: &str, hosts: Vec<HostState>) -> Stage {
  let folder = tempfile::tempdir().unwrap();
  let host = |name: &str, port: u8, more: &str| {
    format!("[[hosts]]\nname = '{name}'\nsource = 'ssh'\naddress = '127.0.0.1:{port}'\n{more}\n")
  };
  let settings = host("nas-01", 1, settings) + &host("workstation", 2, "");
  std::fs::write(folder.path().join("config.toml"), settings).unwrap();
  let mut stage = Stage::with_folder(folder, size(px(width), px(2400.0)), hosts, Updates::off());
  stage.open(Screen::Host("nas-01".into()));
  stage
}

#[test]
fn it_changes_the_height_of_the_whole_row() {
  for (mode, width) in [(Mode::Dark, 1360.0), (Mode::Light, 1360.0), (Mode::Dark, 560.0)] {
    let mut stage = page(width, THREE, hosts());
    stage.turn_theme(mode);
    let row = ["Cpu", "Memory", "Storage"];
    let before = row.map(|panel| stage.panel_height(panel));
    let network = stage.panel_height("Network");
    let edge = if width > 1000.0 { "height-0-0" } else { "height-0-1" };
    let over = stage.center(edge.into());
    stage.pointer(over, false, false);
    stage.save(&format!("panel-over-{mode:?}-{width}"));
    let end = stage.hold(edge, 300.0);
    let from = if width > 1000.0 { before[0] } else { before[1] };
    let held = row.map(|panel| stage.panel_height(panel));
    // A panel that needs more keeps it where each has its own line.
    assert_eq!(held, before.map(|height| height.max(from + 300.0)));
    assert_eq!(stage.panel_height("Network"), network);
    stage.save(&format!("panel-held-{mode:?}-{width}"));
    stage.release(end);
    assert_eq!(row.map(|panel| stage.panel_height(panel)), held);
    assert_eq!(stage.saved_layout().unwrap().height(0), Some((from + 300.0) as u32));
    assert_eq!(stage.monitor.settings().hosts()[1].layout(), &None);
  }
}

#[test]
fn it_ends_a_drag_when_the_panels_go_away() {
  for way in ["offline", "paused", "removed", "docs", "hide"] {
    let mut stage = page(1360.0, THREE, hosts());
    let saved = stage.saved_layout();
    let from = stage.panel_height("Cpu");
    if way == "paused" {
      stage.pause();
    }
    let end = stage.hold("height-0-0", 60.0);
    assert_eq!(stage.panel_height("Cpu"), from + 60.0);
    match way {
      "docs" => stage.press(&["d"]),
      "hide" => stage.press(&["5"]),
      "removed" => {
        stage.monitor.remove_host("nas-01").unwrap();
        stage.mako.update(&mut stage.cx, |mako, cx| {
          mako.hosts.retain(|host| host.host().name() != "nas-01");
          cx.notify();
        });
        stage.draw();
      }
      _ => stage.change_host(0, &docs::offline()),
    }
    assert!(!stage.shows("size-chip"), "{way}");
    stage.release(end);
    assert!(!stage.shows("size-error"), "{way}");
    if way != "removed" {
      assert_eq!(stage.saved_layout(), saved, "{way}");
    }
  }
}

#[test]
fn it_gives_a_list_alone_in_its_row_no_edge() {
  let mut stage = page(1360.0, "", hosts());
  assert!(stage.shows("height-2-0") && !stage.shows("height-3-0"));
  // Beside another it has one, until the window gets narrow. The keyboard then goes to the edge of the other.
  let mut stage = page(1360.0, "layout = [[['cpu'],['tasks']]]", hosts());
  assert!(stage.shows("height-0-1"));
  stage.resize(560.0, 2400.0);
  assert!(stage.shows("height-0-0") && !stage.shows("height-0-1"));
  let edge = stage.find("height-0-0".into()).unwrap();
  assert_eq!(edge.label(), Some("Height of the row with CPU and Apps"));
}

#[test]
fn it_moves_an_edge_with_the_keyboard() {
  let mut stage = page(1360.0, THREE, hosts());
  let from = stage.panel_height("Cpu");
  stage.focus_edge(0);
  stage.press(&["down", "shift-down", "up"]);
  assert_eq!(stage.panel_height("Cpu"), from + 50.0);
  let edge = stage.find("height-0-2".into()).unwrap();
  assert_eq!(edge.label(), Some("Height of the row with CPU, Memory and Pools"));
  assert_eq!(edge.value(), Some(format!("{} pixels", from + 50.0)).as_deref());
  stage.save("panel-keys");
  assert_eq!(stage.saved_layout().unwrap().height(0), None);
  stage.cx.advance_clock(Duration::from_millis(500));
  stage.draw();
  assert_eq!(stage.saved_layout().unwrap().height(0), Some((from + 50.0) as u32));
  stage.press(&["escape"]);
  assert_eq!(
    (stage.panel_height("Cpu"), stage.saved_layout().unwrap().height(0)),
    (from, None)
  );
  // Hidden panels change the rows, and so save what the keys chose.
  stage.press(&["down", "4"]);
  assert_eq!(stage.saved_layout().unwrap().height(0), Some((from + 10.0) as u32));
  // The keyboard leaves an edge that goes away.
  stage.press(&["d"]);
  stage.press(&["d"]);
  assert!(stage.shows("height-0-0"));
}

#[test]
fn it_moves_no_panel_on_the_first_resize() {
  // Network has two others beside it, and CPU none once the others hide.
  let others = &["2", "3", "4", "5", "7", "8"][..];
  for (keys, row, panel, width) in [(&[][..], 2, "Network", 1264.0 / 3.0), (others, 0, "Cpu", 644.0)] {
    let mut stage = page(1360.0, "", hosts());
    stage.press(keys);
    let before = stage.bounds();
    let shown = f32::from(stage.area(&format!("panel-{panel}")).size.width);
    assert!((shown - width).abs() <= 0.5, "{panel}: {shown}");
    let end = stage.hold(&format!("height-{row}-0"), 50.0);
    stage.release(end);
    let after = stage.bounds();
    for (before, after) in before.iter().zip(&after) {
      assert_eq!((before.left(), before.size.width), (after.left(), after.size.width));
      let by = after.top() - before.top();
      // A saved height has no half pixels.
      assert!(by == px(0.0) || (f32::from(by) - 50.0).abs() <= 0.5, "{by}");
    }
    assert!(stage.saved_layout().is_some());
    // The same once Mako reads the file again.
    let saved = std::fs::read_to_string(stage.folder.path().join("config.toml")).unwrap();
    std::fs::write(stage.folder.path().join("config.toml"), saved).unwrap();
    stage.open(Screen::Overview);
    stage.open(Screen::Host("nas-01".into()));
    assert_eq!(stage.bounds(), after);
    // At the normal height again it is a host that nobody arranged.
    stage.click_twice(&format!("height-{row}-0"));
    assert_eq!((stage.bounds(), stage.saved_layout()), (before, None));
  }
}

#[test]
fn it_puts_the_old_height_back_when_it_is_not_saved() {
  let mut stage = page(1360.0, "", hosts());
  let before = stage.bounds();
  let end = stage.hold("height-0-0", 60.0);
  stage.press(&["escape"]);
  stage.release(end);
  assert_eq!((stage.bounds(), stage.saved_layout()), (before.clone(), None));
  let path = stage.folder.path().join("config.toml");
  std::fs::remove_file(&path).unwrap();
  std::fs::create_dir(&path).unwrap();
  let end = stage.hold("height-0-0", 60.0);
  stage.release(end);
  assert!(stage.label("size-error").unwrap().ends_with(" The old size is back."));
  stage.click("close-size-error");
  assert_eq!((stage.bounds(), stage.saved_layout()), (before, None));
}

#[test]
fn it_resets_a_layout_that_only_has_sizes() {
  let mut stage = page(1360.0, "", hosts());
  let before = stage.bounds();
  assert!(!stage.shows("reset-host-layout"));
  stage.pause();
  let end = stage.hold("height-1-0", 60.0);
  stage.release(end);
  assert!(stage.read(|mako| mako.paused));
  assert_ne!(stage.bounds(), before);
  stage.save("panel-reset");
  stage.click("reset-host-layout");
  assert_eq!((stage.bounds(), stage.saved_layout()), (before, None));
  assert_eq!(
    stage.label("layout-reset").as_deref(),
    Some("The panels of nas-01 are back in their first order and size.")
  );
}

#[test]
fn it_stops_at_both_limits() {
  for (width, scale) in [(1360.0, 1.0), (1360.0, 1.5), (560.0, 1.0)] {
    for (row, chart) in [
      ("[['cpu'],['gpu']]", "Cpu"),
      ("[['memory'],['tasks']]", "Memory"),
      ("[['network']]", "Network"),
    ] {
      for (kind, hosts) in [("full", full()), ("plain", hosts())] {
        if kind == "plain" && (width, scale) != (1360.0, 1.0) {
          continue;
        }
        let mut stage = page(width, &format!("layout = [{row}]"), hosts);
        if kind == "full" {
          stage.resize(width, 6000.0);
        }
        if scale > 1.0 {
          stage.fit_text(WIDE_FONT, scale);
        }
        let end = stage.hold("height-0-0", -3000.0);
        let chip = stage.label("size-chip").unwrap();
        let least: f32 = chip.strip_suffix(" px · least").unwrap().parse().unwrap();
        // What the row says is what it gets, and its least graph is whole.
        let panels: Vec<_> = ["Cpu", "Gpu", "Memory", "Tasks", "Network"]
          .into_iter()
          .filter(|panel| row.contains(&panel.to_lowercase()))
          .filter(|panel| width > 1000.0 && scale == 1.0 || *panel != "Tasks")
          .collect();
        let heights: Vec<_> = panels.iter().map(|panel| stage.panel_height(panel)).collect();
        assert!(
          heights.iter().all(|height| *height == least),
          "{row} {kind} {scale}: {heights:?} {least}"
        );
        let low = stage.area(&format!("chart-{chart}")).size.height;
        assert!(low >= px(60.0), "{low}");
        if scale == 1.0 {
          stage.save(&format!("panel-least-{chart}-{kind}-{width}"));
        }
        stage.release(end);
        let end = stage.hold("height-0-0", 1400.0);
        assert_eq!(
          stage.label("size-chip"),
          Some(format!("{} px · greatest", least.max(1200.0)))
        );
        stage.release(end);
        assert_eq!(stage.panel_height(chart), least.max(1200.0));
      }
    }
  }
}

#[test]
fn it_tells_a_drag_of_an_edge_from_one_of_a_panel() {
  let mut stage = page(1360.0, THREE, hosts());
  let from = stage.panel_height("Cpu");
  for _ in 0..2 {
    let height = stage.panel_height("Cpu");
    let start = stage.center("height-0-0".into());
    stage.pointer(start, false, true);
    for to in ["chart-Cpu", "tab-Network"] {
      let to = stage.center(to.into());
      stage.pointer(to, true, false);
      assert!(!stage.shows("graph-tip") && !stage.shows("Above: Cpu"));
    }
    let end = start + gpui_kit::point(px(0.0), px(40.0));
    stage.pointer(end, true, false);
    stage.release(end);
    assert_eq!(stage.panel_height("Cpu"), height + 40.0);
    assert_eq!(stage.saved_layout().unwrap().rows()[0].len(), 3);
    // A title or a tab takes the edges away, and the row stays as high as it is.
    for handle in ["handle-Cpu", "tab-Gpu"] {
      let start = stage.center(handle.into());
      stage.pointer(start, false, true);
      stage.pointer(start + gpui_kit::point(px(12.0), px(40.0)), true, false);
      assert!(stage.shows("Above: Memory") && !stage.shows("height-0-0"));
      stage.release(start);
    }
  }
  assert_eq!(stage.panel_height("Cpu"), from + 80.0);
}
