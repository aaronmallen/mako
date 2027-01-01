use mako_config::Panel;
use pretty_assertions::assert_eq;

use super::*;

const NAMES: [&str; 6] = ["cpu", "gpu", "memory", "storage", "network", "tasks"];
/// The space between two rows.
const GAP: f32 = 24.0;

impl Stage {
  /// Puts the panels of the host in these rows, as `page` does, in the window that is there.
  fn arrange(&mut self, rows: &[&[&str]], height: Option<u32>) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("config.toml");
    std::fs::write(&path, settings(rows, height)).unwrap();
    let settings = mako_config::File::new(Some(path)).unwrap().load().unwrap();
    let settings = self.monitor.update_settings(|_| settings).unwrap();
    self.mako.update(&mut self.cx, |mako, _| mako.settings = settings);
    // The page reads the layout when it opens.
    self.open(Screen::Overview);
    self.open(Screen::Host("nas-01".into()));
  }
}

/// The page of a host with these rows. Each of them has this height.
fn page(width: f32, rows: &[&[&str]], height: Option<u32>, hosts: Vec<HostState>) -> Stage {
  let folder = tempfile::tempdir().unwrap();
  std::fs::write(folder.path().join("config.toml"), settings(rows, height)).unwrap();
  let mut stage = Stage::with_folder(folder, size(px(width), px(5000.0)), hosts, Updates::off());
  stage.open(Screen::Host("nas-01".into()));
  stage
}

/// A host with much to show: many cores, disks and apps, containers and two GPUs.
pub(super) fn full() -> Vec<HostState> {
  let mut hosts = hosts();
  let snapshot = hosts[0].snapshot().clone().unwrap();
  let gpus = hosts[1].snapshot().as_ref().unwrap().gpus()[0].clone();
  let app = |index| {
    App::default()
      .with_name(format!("app-{index:02}"))
      .with_state(AppState::Running)
  };
  let snapshot = snapshot
    .with_core_count(64)
    .with_cores((0..64).map(f64::from).collect())
    .with_gpus(vec![gpus.clone(), gpus])
    .with_tasks(Tasks::Apps((0..60).map(app).collect()))
    .with_volumes(
      (0..12)
        .map(|disk| Volume::new(format!("disk-{disk}"), 28 << 30, 48 << 30))
        .collect(),
    );
  hosts[0] = host("nas-01", SourceType::TrueNas, Gem::Blue, 38.0, &snapshot);
  hosts
}

fn panel(name: &str) -> Panel {
  Panel::ALL[NAMES.iter().position(|other| *other == name).unwrap()]
}

/// The settings of a host with these rows. Each of them has this height.
fn settings(rows: &[&[&str]], height: Option<u32>) -> String {
  let boxes = |row: &[&str]| {
    let boxes = row.iter().map(|tabs| {
      let tabs = tabs.split(' ').map(|tab| format!("'{tab}'"));
      format!("[{}]", tabs.collect::<Vec<_>>().join(","))
    });
    format!("[{}]", boxes.collect::<Vec<_>>().join(","))
  };
  let rows: Vec<_> = rows.iter().map(|row| boxes(row)).collect();
  let sizes = height.map(|height| {
    let sizes = rows.iter().map(|row| format!("{{ row = {row}, height = {height} }}"));
    format!("sizes = [{}]\n", sizes.collect::<Vec<_>>().join(","))
  });
  format!(
    "[[hosts]]\nname = 'nas-01'\nsource = 'ssh'\naddress = '127.0.0.1:1'\nlayout = [{}]\n{}",
    rows.join(","),
    sizes.unwrap_or_default()
  )
}

/// The box of a panel, with everything in it that the test can find.
fn whole(stage: &mut Stage, name: &str) -> gpui_kit::Bounds<gpui_kit::Pixels> {
  let panel = panel(name);
  let area = stage.area(&format!("panel-{panel:?}"));
  // The least graph is still there, and nothing under it leaves the box. The list has none, nor has a host with no GPU.
  if let Some(chart) = stage.find(format!("chart-{panel:?}")) {
    let chart = chart.bounds();
    assert!(
      chart.size.height >= px(60.0) && chart.bottom() < area.bottom(),
      "{name}: {chart:?} in {area:?}"
    );
  }
  area
}

#[test]
fn it_gives_a_list_beside_a_graph_the_height_of_the_row() {
  let heights = [None, Some(1), Some(900)].map(|height| {
    let mut stage = page(1360.0, &[&["tasks", "memory"], &["cpu"]], height, full());
    let (tasks, memory) = (whole(&mut stage, "tasks"), whole(&mut stage, "memory"));
    assert_eq!((tasks.top(), tasks.bottom()), (memory.top(), memory.bottom()));
    let list = stage.area("tasks");
    assert!(list.bottom() <= tasks.bottom(), "{list:?} in {tasks:?}");
    // The list goes on under its end.
    let last = stage.area("app-app-59");
    assert!(last.top() > tasks.bottom(), "{last:?}");
    f32::from(tasks.size.height)
  });
  assert!(heights[1] < heights[0], "{heights:?}");
  assert_eq!(heights[2], 900.0);
  // Alone in a row it is as long as what it lists.
  let alone = [None, Some(1), Some(4000)].map(|height| {
    let mut stage = page(1360.0, &[&["tasks"], &["cpu"]], height, full());
    stage.area("panel-Tasks").size.height
  });
  assert_eq!(alone, [alone[0]; 3]);
}

#[test]
fn it_gives_each_panel_a_low_the_normal_and_a_tall_height() {
  for (scale, width) in [(0.85, 1360.0), (1.0, 1360.0), (1.5, 1360.0), (1.0, 560.0)] {
    // One column is all that fits.
    let wraps = width < 1360.0 || scale > 1.0;
    let kinds: &[fn() -> Vec<HostState>] = if wraps || scale < 1.0 { &[full] } else { &[hosts, full] };
    for hosts in kinds {
      let mut stage = page(width, &[], None, hosts());
      if scale != 1.0 {
        stage.fit_text(crate::widget::PIXEL_FONT, false, scale);
      }
      for pair in [["cpu", "gpu"], ["memory", "storage"], ["network", "tasks"]] {
        let heights = [Some(1), None, Some(2400)].map(|height| {
          stage.arrange(&[&pair], height);
          let areas = pair.map(|name| whole(&mut stage, name));
          if !wraps {
            assert_eq!(areas[0].size.height, areas[1].size.height, "{pair:?}");
          } else {
            assert_eq!(areas[1].top(), areas[0].bottom() + px(GAP), "{pair:?}");
          }
          areas.map(|area| area.size.height)
        });
        let [low, normal, tall] = heights;
        // Processes and Apps are as long as their list once they stand alone in the window.
        let boxes = if !wraps || pair[1] != "tasks" { 2 } else { 1 };
        for index in 0..boxes {
          assert!(low[index] <= normal[index], "{pair:?} at {scale}: {heights:?}");
          assert_eq!(tall[index], px(2400.0), "{pair:?} at {scale}");
        }
      }
    }
  }
}

#[test]
fn it_keeps_the_height_when_a_panel_hides_or_comes_forward() {
  let mut stage = page(1360.0, &[&["cpu", "gpu memory"], &["network"]], Some(1200), full());
  let height = |stage: &mut Stage, panel: &str| f32::from(stage.area(panel).size.height);
  assert_eq!(height(&mut stage, "panel-Gpu"), 1200.0);
  stage.click("tab-Memory");
  assert_eq!(height(&mut stage, "panel-Memory"), 1200.0);
  assert_eq!(height(&mut stage, "panel-Cpu"), 1200.0);
  stage.press(&["1"]);
  assert!(!stage.shows("panel-Cpu"));
  assert_eq!(height(&mut stage, "panel-Memory"), 1200.0);
  stage.press(&["1"]);
  assert_eq!(height(&mut stage, "panel-Cpu"), 1200.0);
  // The big graph takes the room, and the small one of the latency has its own height.
  let small = stage.find("chart-Latency".into());
  assert!(small.is_none_or(|small| small.bounds().size.height == px(80.0)));
  assert!(height(&mut stage, "chart-Network") > 300.0);
}

#[test]
fn it_shows_low_and_tall_rows() {
  for (mode, width) in [(Mode::Dark, 1360.0), (Mode::Light, 560.0)] {
    for height in [1, 640] {
      let mut stage = page(
        width,
        &[&["cpu", "gpu"], &["memory", "storage"], &["network", "tasks"]],
        Some(height),
        full(),
      );
      stage.turn_theme(mode);
      stage.save(&format!("heights-{height}-{width}"));
    }
  }
}
