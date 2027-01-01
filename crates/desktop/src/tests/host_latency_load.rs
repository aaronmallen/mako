//! The panels Latency and Load of the page of a host.

use mako_config::Panel;
use mako_model::Latency;
use pretty_assertions::assert_eq;

use super::*;

const REASONS: [(Latency, &str); 4] = [
  (Latency::Busy, "Too busy to time"),
  (Latency::Local, "This is the computer Mako runs on"),
  (Latency::NoAnswer, "No answer to the last ping"),
  (Latency::Pending, "Not measured yet"),
];

impl Stage {
  /// Sends one reading for each of these, a second apart, and sets the clock to the last.
  fn send_all(&mut self, snapshots: impl IntoIterator<Item = Snapshot>) {
    let start = mako_model::now();
    for (at, snapshot) in (1..).zip(snapshots) {
      let snapshot = snapshot.with_at(start + at * 1000);
      self.change_host(0, &Event::Snapshot(Box::new(snapshot)));
    }
    self.set_clock();
  }
}

/// The page of a host that sent nothing but this.
fn page(width: f32, source: SourceType, snapshot: &Snapshot) -> Stage {
  let mut stage = Stage::with_size(width, 3600.0, vec![host("pi", source, Gem::Lime, 1.0, snapshot)]);
  stage.open(Screen::Host("pi".into()));
  stage
}

#[test]
fn it_breaks_the_line_at_a_ping_with_no_answer() {
  let ping = |latency| Snapshot::default().with_latency(latency);
  for (width, mode) in [(1360.0, Mode::Dark), (1000.0, Mode::Light), (420.0, Mode::Dark)] {
    let first = ping(Latency::Milliseconds(0.5));
    let mut stage = page(width, SourceType::Agent, &first);
    stage.turn_theme(mode);
    let pings = [0.4, 0.5, 0.6].map(Latency::Milliseconds);
    let gap = [Latency::NoAnswer; 20];
    stage.send_all(pings.into_iter().chain(gap).chain(pings).map(ping));
    assert_eq!(stage.label("host-latency").unwrap(), "Latency to this host, 0.6 ms");
    assert_eq!(stage.label("latency-range").unwrap(), "Lowest 0.4 ms · highest 0.6 ms");
    assert_eq!(stage.label("latency-scale").unwrap(), "Top of graph: 4 ms");
    // Ten seconds back is in the gap.
    stage.point_at("chart-Latency", 1.0 - 10.0 / 120.0, 0.5);
    assert!(stage.tip().ends_with("Latency n/a"), "{}", stage.tip());
    let before = stage.area("panel-Latency");
    stage.save(&format!("latency-gap-{width}"));
    // The reason stands beside the value while the last one has no answer, and moves nothing.
    let last = ping(Latency::NoAnswer).with_at(mako_model::now() + 60_000);
    stage.change_host(0, &Event::Snapshot(Box::new(last)));
    stage.set_clock();
    assert_eq!(
      stage.label("host-latency").unwrap(),
      "Latency to this host, n/a, No answer to the last ping"
    );
    assert!(stage.shows("chart-Latency") && !stage.shows("latency-empty"));
    assert_eq!(stage.area("panel-Latency"), before);
    stage.save(&format!("latency-lost-{width}"));
  }
}

#[test]
fn it_gives_the_reason_in_place_of_the_graph_when_no_ping_had_an_answer() {
  for (latency, reason) in REASONS {
    let source = if latency == Latency::Local {
      SourceType::Local
    } else {
      SourceType::Agent
    };
    let mut stage = page(1360.0, source, &Snapshot::default().with_latency(latency));
    assert_eq!(
      stage.label("host-latency").unwrap(),
      format!("Latency to this host, n/a, {reason}")
    );
    assert_eq!(stage.label("latency-empty").unwrap(), format!("{reason}."));
    assert!(!stage.shows("chart-Latency") && !stage.shows("latency-range"));
    assert!(!stage.shows("chart-Network"));
  }
}

#[test]
fn it_graphs_the_load_of_the_last_minute() {
  let load = |one| {
    Snapshot::default()
      .with_core_count(16)
      .with_load(Some([one, 1.53, 1.41]))
  };
  for (width, mode) in [(1360.0, Mode::Dark), (1000.0, Mode::Light), (420.0, Mode::Dark)] {
    let mut stage = page(width, SourceType::Agent, &load(1.2));
    stage.turn_theme(mode);
    stage.send_all([1.2, 4.1, 2.0, 1.66].map(load));
    assert_eq!(stage.label("load-averages").unwrap(), "1m 1.66 · 5m 1.53 · 15m 1.41");
    assert_eq!(
      stage.label("load-scale").unwrap(),
      "Top of graph: 8. At 16 every core is busy."
    );
    stage.point_at("chart-Load", 0.999, 0.5);
    assert!(stage.tip().contains("Load 1.66"), "{}", stage.tip());
    stage.save(&format!("load-{width}"));
  }
  // A host that says nothing of its cores.
  let mut stage = page(1360.0, SourceType::Agent, &load(0.1).with_core_count(0));
  assert_eq!(stage.label("load-scale").unwrap(), "Top of graph: 0.5.");
}

#[test]
fn it_keeps_a_new_panel_hidden_that_somebody_hid() {
  let older = "[[hosts]]\nname = 'nas-01'\nsource = 'ssh'\naddress = '127.0.0.1:1'\npanels = ['cpu', 'network']\n";
  let open = |source: &str| {
    let mut stage = Stage::with_themes(source, &[], hosts());
    stage.open(Screen::Host("nas-01".into()));
    stage
  };
  let mut stage = open(older);
  assert!(stage.shows("panel-Latency") && stage.shows("panel-Load"));
  assert!(!stage.shows("panel-Memory"));
  stage.press(&["8"]);
  assert!(stage.shows("panel-Latency") && !stage.shows("panel-Load"));
  let saved = std::fs::read_to_string(stage.folder.path().join("config.toml")).unwrap();
  let mut again = open(&saved);
  assert!(again.shows("panel-Latency") && !again.shows("panel-Load"));
  again.press(&["7", "8"]);
  assert!(!again.shows("panel-Latency") && again.shows("panel-Load"));
  assert_eq!(
    again.monitor.settings().hosts()[0].panels(),
    Some(vec![Panel::Cpu, Panel::Network, Panel::Load])
  );
}

#[test]
fn it_says_when_a_host_reports_no_load() {
  let mut stage = page(1360.0, SourceType::Agent, &Snapshot::default().with_load(None));
  assert_eq!(
    stage.label("load-empty").unwrap(),
    "This host reports no load. Windows has none."
  );
  assert!(!stage.shows("chart-Load") && !stage.shows("load-averages"));
  stage.save("load-none");
}
