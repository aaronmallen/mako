//! Rows of panels that end at one height.

use gpui_kit::{Bounds, Pixels};
use mako_model::{Facts, Inventory, Look, Part};
use pretty_assertions::assert_eq;

use super::{docs::made, *};

/// The room below the graph in a panel of Overview: the times, the space around them and the edge.
const FOOT: f32 = 48.5;

impl Stage {
  pub(super) fn area(&mut self, id: &str) -> Bounds<Pixels> {
    self.draw();
    self.find(id.into()).unwrap_or_else(|| panic!("no {id}")).bounds()
  }

  fn assert_even(&mut self, ids: &[&str]) {
    let areas: Vec<_> = ids.iter().map(|id| self.area(id)).collect();
    for (id, area) in ids.iter().zip(&areas) {
      assert_eq!((area.top(), area.bottom()), (areas[0].top(), areas[0].bottom()), "{id}");
    }
  }

  fn height(&mut self, id: &str) -> f32 {
    self.area(id).size.height.into()
  }
}

/// How far below the top of a graph of Overview a line at this share should be.
fn line_at(height: f32, share: f32, style: &str) -> f32 {
  if style == "Smooth" {
    return height - 1.0 - (height - 3.0) * share;
  }
  let steps = (height * 70.0 / 240.0).round();
  height - 1.5 - (height - 3.0) * (share * steps).round() / steps
}

/// Two hosts whose CPU never moves, at 30% and 60%. Neither has a GPU, and their names fill a few lines.
fn steady_hosts() -> Vec<HostState> {
  [
    ("the-old-tower-under-the-stairs", 30.0),
    ("the-small-box-behind-the-television", 60.0),
  ]
  .map(|(name, cpu)| {
    let now = mako_model::now();
    let at = |ago: i64| Snapshot::default().with_at(now - ago * 1000).with_cpu(cpu);
    let events: Vec<_> = (0..=120).rev().map(|ago| Event::Snapshot(Box::new(at(ago)))).collect();
    let mut state = made(name, SourceType::Agent, &[Event::Connected("agent".into())]);
    events.iter().for_each(|event| state.apply(event));
    state
  })
  .into()
}

#[test]
fn it_ends_the_graphs_of_a_row_at_one_height() {
  for (width, mode) in [(1360.0, Mode::Dark), (1120.0, Mode::Light)] {
    let mut stage = Stage::with_size(width, 1700.0, hosts());
    stage.turn_theme(mode);
    let alone = stage.area("graph-CPU").size.height;
    assert_eq!(stage.height("chart-CPU"), 240.0);
    stage.drag("GPU", "Right: CPU", "");
    stage.assert_even(&["graph-CPU", "graph-GPU"]);
    let heights = ["chart-CPU", "chart-GPU"].map(|chart| stage.height(chart));
    assert!(
      heights[0].min(heights[1]) == 240.0 && heights[0] != heights[1],
      "{heights:?}"
    );
    stage.save(&format!("rows-overview-two-{width}"));
    stage.drag("Load", "Right: GPU", &format!("rows-overview-drag-{width}"));
    let row = ["graph-CPU", "graph-GPU", "graph-Load"];
    stage.assert_even(&row);
    assert!(stage.height("chart-Load") > 240.0);
    for chart in ["chart-CPU", "chart-Load"] {
      let (area, panel) = (stage.area(chart), stage.area("graph-CPU"));
      assert!(area.size.height >= px(240.0), "{chart}: {area:?}");
      assert!(
        (panel.bottom() - area.bottom() - px(FOOT)).abs() < px(3.0),
        "{chart}: {area:?} in {panel:?}"
      );
    }
    stage.save(&format!("rows-overview-three-{width}"));
    let tab = stage.center("GPU".into());
    stage.pointer(tab, false, true);
    stage.pointer(tab + gpui_kit::point(px(12.0), px(6.0)), true, false);
    let (panel, tabs) = (stage.area("graph-Load"), stage.area("tabs-Load"));
    let (above, below) = (stage.area("Above: Load"), stage.area("Below: Load"));
    assert_eq!(above.top() - tabs.bottom(), px(6.0));
    assert_eq!(panel.bottom() - below.bottom(), px(8.0));
    stage.release(gpui_kit::point(px(2.0), px(2.0)));
    stage.drag("Load", "Memory", "");
    stage.drag("GPU", "Memory", "");
    stage.click("CPU");
    assert_eq!(stage.area("graph-CPU").size.height, alone);
  }
}

#[test]
fn it_ends_the_notes_and_the_facts_at_one_height() {
  for disks in [0, 40] {
    let facts = Facts::default()
      .with_addresses(Part::Read((0..disks).map(|end| format!("192.0.2.{end}")).collect()))
      .with_system(Part::Read("Debian 13 (trixie)".into()));
    let look = Look::new(mako_model::now(), Inventory::default().with_facts(facts));
    let host = made("box", SourceType::Agent, &[Event::Look(Ok(Box::new(look)))]);
    let mut stage = Stage::with_size(1200.0, 1200.0, vec![host]);
    stage.open(Screen::Host("box".into()));
    stage.press(&["d"]);
    stage.assert_even(&["panel-notes", "panel-facts"]);
    stage.save(&format!("rows-docs-{disks}"));
  }
}

#[test]
fn it_ends_the_panels_of_a_host_at_one_height() {
  let mut stage = Stage::with_size(1200.0, 2600.0, hosts());
  for (host, mode) in [("workstation", Mode::Dark), ("nas-01", Mode::Light)] {
    stage.turn_theme(mode);
    stage.open(Screen::Host(host.into()));
    stage.assert_even(&["panel-Cpu", "panel-Gpu"]);
    stage.assert_even(&["panel-Memory", "panel-Storage"]);
    let charts = ["chart-Cpu", "chart-Memory", "chart-Storage", "chart-Network"];
    let heights = charts.map(|chart| stage.height(chart));
    assert!(heights.iter().all(|height| *height >= 120.0), "{heights:?}");
    assert_eq!(heights[1].min(heights[2]), 120.0);
    assert!(heights[1].max(heights[2]) > 120.0, "{heights:?}");
    stage.save(&format!("rows-{host}"));
  }
  stage.open(Screen::Host("workstation".into()));
  let gap = |stage: &mut Stage| stage.area("panel-Gpu").bottom() - stage.area("chart-Gpu").bottom();
  let foot = gap(&mut stage);
  assert!(stage.height("chart-Gpu") > 120.0);
  stage.press(&["1"]);
  // With no CPU beside it, the GPU shares its row with the memory.
  stage.assert_even(&["panel-Gpu", "panel-Memory"]);
  assert_eq!(gap(&mut stage), foot);
  stage.resize(800.0, 2600.0);
  assert_eq!(stage.height("chart-Gpu"), 120.0);
  assert_eq!(stage.height("chart-Memory"), 120.0);
}

#[test]
fn it_marks_the_lines_of_a_graph_that_grew() {
  let mut stage = Stage::with_size(1300.0, 1500.0, steady_hosts());
  stage.drag("GPU", "Right: CPU", "");
  let mut heights = Vec::new();
  for style in ["Smooth", "Pixel"] {
    stage.press(&["o"]);
    stage.turn_options(OptionsPage::Graphs);
    stage.click(SharedString::from(format!("Graph style: {style}")));
    stage.press(&["m"]);
    for width in [1300.0, 800.0] {
      stage.resize(width, 1500.0);
      let area = stage.area("chart-CPU");
      let height = f32::from(area.size.height);
      heights.push(height);
      for (level, share, name) in [(0.57, 0.3, "stairs"), (0.53, 0.6, "television")] {
        let at = gpui_kit::point(area.size.width * 0.5, area.size.height * level);
        stage.pointer(area.origin + at, false, false);
        let tip = stage.label("graph-tip").unwrap_or_default();
        let nearest = tip.split("; ").find(|line| line.ends_with(", nearest"));
        assert!(
          nearest.is_some_and(|line| line.contains(name)),
          "{width} {style}: {tip}"
        );
        let square = f32::from(stage.area("tip-nearest").center().y - area.top());
        let line = line_at(height, share, style);
        assert!((square - line).abs() < 1.0, "{width} {style}: {square} is not {line}");
      }
      stage.save(&format!("rows-tip-{style}-{width}"));
    }
  }
  assert!(
    heights.iter().all(|height| *height > 240.0) && heights[0] != heights[1],
    "{heights:?}"
  );
  assert_eq!(heights[..2], heights[2..]);
}
