//! The graphs, the heads and the cores of the panels of a host.

use pretty_assertions::assert_eq;

use super::{host_heights::full, panel_sizes::page, *};

const ALONE: &str = "layout = [[['cpu'],['gpu']], [['memory'],['storage']], [['network'],['tasks']]]";
/// The height of the head of a panel with one line.
const HEAD: f32 = 68.0;

impl Stage {
  /// A part whose id is a name and a number.
  pub(super) fn numbered(&mut self, name: &'static str, at: usize) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    self
      .cx
      .update_window(self.window, |_, window, _| {
        window.find(gpui_kit::ElementId::from((name, at))).bounds()
      })
      .unwrap()
  }

  /// From the top of a panel to its graph.
  fn head(&mut self, panel: &str) -> f32 {
    let top = self.area(&format!("panel-{panel}")).top();
    (self.area(&format!("chart-{panel}")).top() - top).into()
  }
}

/// These hosts, of which the first answers its pings.
fn answered(mut hosts: Vec<HostState>) -> Vec<HostState> {
  let snapshot = hosts[0].snapshot().clone().unwrap();
  let snapshot = snapshot.with_latency(mako_model::Latency::Milliseconds(0.4));
  hosts[0] = host("nas-01", SourceType::TrueNas, Gem::Blue, 38.0, &snapshot);
  hosts
}

/// A host with this many cores.
fn many(cores: usize) -> Vec<HostState> {
  let mut hosts = hosts();
  let snapshot = hosts[0].snapshot().clone().unwrap();
  let snapshot = snapshot
    .with_core_count(cores)
    .with_cores((0..cores).map(|core| core as f64).collect());
  hosts[0] = host("nas-01", SourceType::TrueNas, Gem::Blue, 38.0, &snapshot);
  hosts
}

#[test]
fn it_gives_each_graph_all_the_width_of_its_box() {
  for (kind, hosts) in [("full", full()), ("plain", hosts())] {
    let mut stage = page(1360.0, ALONE, answered(hosts));
    for (mode, width) in [(Mode::Dark, 1360.0), (Mode::Light, 1000.0), (Mode::Dark, 560.0)] {
      stage.turn_theme(mode);
      stage.resize(width, 5200.0);
      // The plain host has no GPU.
      for panel in ["Cpu", "Gpu", "Memory", "Storage", "Network", "Latency", "Load"] {
        if panel == "Gpu" && kind == "plain" {
          assert_eq!(stage.label("gpu-empty").as_deref(), Some("This host reports no GPU."));
          assert!(!stage.shows("chart-Gpu"));
          continue;
        }
        let (area, graph) = (
          stage.area(&format!("panel-{panel}")),
          stage.area(&format!("chart-{panel}")),
        );
        assert_eq!(
          (graph.left(), graph.right()),
          (area.left(), area.right()),
          "{panel} {width}"
        );
        assert!(graph.size.height >= px(240.0), "{panel} {width}: {graph:?}");
      }
      stage.click("List: Containers");
      assert_eq!(
        stage.area("panel-Tasks").size.width,
        stage.area("panel-Network").size.width
      );
      stage.save(&format!("graphs-{kind}-{width}"));
      stage.click("List: Apps");
    }
  }
}

#[test]
fn it_keeps_the_head_of_each_graph_on_one_line() {
  let mut named = hosts();
  let snapshot = named[0].snapshot().clone().unwrap();
  let snapshot = snapshot.with_interfaces(vec![Interface::new("enp5s0", 113.0e6, 9.9e6)]);
  named[0] = host("nas-01", SourceType::TrueNas, Gem::Blue, 38.0, &snapshot);
  let mut stage = page(1360.0, ALONE, answered(named));
  for panel in ["Cpu", "Memory", "Storage", "Network", "Latency", "Load"] {
    assert_eq!(stage.head(panel), HEAD, "{panel}");
  }
  stage.save("heads-two");
  // The numbered buttons stand on one line.
  let (first, last) = (stage.numbered("panel", 0), stage.numbered("panel", 7));
  assert_eq!(first.top(), last.top());
  // A title keeps its place when the rest of its head goes to a second line.
  let title = stage.area("handle-Network").top() - stage.area("panel-Network").top();
  stage.resize(560.0, 5200.0);
  assert!(stage.head("Network") > HEAD);
  assert!(stage.area("handle-Network").top() - stage.area("panel-Network").top() >= title - px(4.0));
  // The choice of graph goes under the name of a narrow panel, and not its value.
  let three = "layout = [[['cpu'],['memory'],['storage']]]";
  let mut stage = page(1360.0, three, hosts());
  assert!(stage.area("CPU graph: Total").top() >= stage.area("panel-Cpu").top() + px(HEAD - 8.0));
  assert_eq!(stage.head("Storage"), HEAD);
  stage.save("heads-three");
}

#[test]
fn it_puts_many_cores_in_narrow_columns() {
  let mut stage = page(1360.0, ALONE, many(96));
  for (width, scale, columns) in [(1360.0, 1.0, 4), (1000.0, 1.0, 3), (560.0, 1.0, 3), (1360.0, 1.5, 5)] {
    stage.resize(width, 5200.0);
    if scale > 1.0 {
      stage.fit_text(WIDE_FONT, scale);
    }
    let least = 116.0 * stage.read(|mako| mako.width_scale());
    let area = stage.area("panel-Cpu");
    let cores: Vec<_> = (0..96).map(|core| stage.numbered("core", core)).collect();
    assert!(
      cores.iter().all(|core| f32::from(core.size.width) >= least - 0.5
        && core.left() > area.left()
        && core.right() < area.right()
        && core.bottom() < area.bottom()),
      "{width} {scale}: {cores:?}"
    );
    let first = cores.iter().filter(|core| core.top() == cores[0].top()).count();
    assert_eq!(first, columns, "{width} {scale}");
    stage.save(&format!("cores-{width}-{scale}"));
  }
}
