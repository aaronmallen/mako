use mako_config::GraphStyle;
use pretty_assertions::assert_eq;

use super::*;

/// Hosts with a pause in their readings, a reading that stands alone, and values at both ends of the graph.
fn broken_hosts() -> Vec<HostState> {
  let mut hosts = hosts();
  let host = Host::new("gaps", "gaps.lan", SourceType::Agent)
    .unwrap()
    .with_color(Gem::Lime);
  let mut state = HostState::new(host, None, Vec::new());
  state.apply(&Event::Connected("agent".into()));
  let now = mako_model::now();
  let snapshot = hosts[1].snapshot().clone().unwrap();
  for (ago, cpu) in [
    (118, 0.0),
    (110, 100.0),
    (102, 100.0),
    (94, 0.0),
    (60, 100.0),
    (30, 0.0),
    (8, 50.0),
    (0, 45.0),
  ] {
    let snapshot = snapshot.clone().with_at(now - ago * 1000).with_cpu(cpu);
    state.apply(&Event::Snapshot(Box::new(snapshot)));
  }
  hosts.insert(0, state);
  hosts
}

#[test]
fn it_draws_every_graph_in_the_style_from_options() {
  for (width, mode) in [(1200.0, Mode::Dark), (560.0, Mode::Light)] {
    let mut stage = Stage::with_size(width, 2400.0, broken_hosts());
    stage.turn_theme(mode);
    assert_eq!(stage.monitor.settings().graph_style(), GraphStyle::Smooth);
    for style in ["Smooth", "16-bit"] {
      stage.press(&["o"]);
      stage.click(SharedString::from(format!("Graph style: {style}")));
      stage.save(&format!("graphs-options-{width}"));
      stage.press(&["m"]);
      stage.save(&format!("graphs-overview-{style}-{width}"));
      for host in ["gaps", "workstation"] {
        stage.open(Screen::Host(host.into()));
        stage.save(&format!("graphs-{host}-{style}-{width}"));
      }
    }
    assert_eq!(stage.monitor.settings().graph_style(), GraphStyle::SixteenBit);
  }
}
