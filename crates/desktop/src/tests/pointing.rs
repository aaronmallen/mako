//! What lights up on Overview when somebody points at a time or a host.

use pretty_assertions::assert_eq;

use super::{graph_boxes::steady, *};

const GRAPHS: [&str; 7] = ["CPU", "Memory", "GPU", "Disk", "Network", "Latency", "Load"];

impl Stage {
  /// What the heads of all graphs say of a host.
  fn heads(&mut self) -> Vec<String> {
    let heads = GRAPHS
      .iter()
      .filter_map(|graph| self.label(&format!("highest-{graph}")));
    heads.collect()
  }

  /// Whether every graph lights up this host.
  fn lights(&mut self, name: &str) -> bool {
    let start = format!("{name}, ");
    let heads = self.heads();
    heads.len() == GRAPHS.len() && heads.iter().all(|head| head.starts_with(&start))
  }

  /// Whether no graph lights up a host, and each names the highest one now.
  fn lights_none(&mut self) -> bool {
    let heads = self.heads();
    !heads.is_empty() && heads.iter().all(|head| head.starts_with("Highest now: "))
  }

  fn point_away(&mut self) {
    self.pointer(gpui_kit::point(px(2.0), px(2.0)), false, false);
  }

  /// Moves the pointer to the right end of a row of the table.
  fn point_at_row(&mut self, name: &str) {
    let row = self.area(&format!("host-{name}"));
    let end = gpui_kit::point(row.right() - px(3.0), row.center().y);
    self.pointer(end, false, false);
  }
}

fn stage() -> Stage {
  Stage::with_size(1360.0, 2000.0, hosts())
}

#[test]
fn it_ends_when_the_page_or_the_host_goes() {
  let mut stage = stage();
  stage.point_at_row("nas-01");
  assert!(stage.lights("nas-01"));
  stage.open(Screen::Help);
  stage.point_away();
  stage.open(Screen::Overview);
  assert!(stage.lights_none());
  stage.tab_to("nas-01");
  assert!(stage.lights("nas-01"));
  stage.open(Screen::Help);
  stage.open(Screen::Overview);
  assert!(stage.lights_none());
  for part in ["host-nas-01", "legend-nas-01"] {
    let at = stage.center(part.into());
    stage.pointer(at, false, false);
    assert!(stage.lights("nas-01"));
    let mut gone = None;
    stage.change_hosts(|hosts| {
      let at = hosts.iter().position(|host| host.host().name() == "nas-01").unwrap();
      gone = Some((at, hosts.remove(at)));
    });
    assert!(stage.heads().iter().all(|head| !head.contains("nas-01")));
    stage.point_away();
    stage.change_hosts(|hosts| {
      let (at, host) = gone.unwrap();
      hosts.insert(at, host);
    });
    assert!(stage.lights_none());
  }
}

#[test]
fn it_keeps_the_order_of_the_rows_under_the_pointer_or_the_keyboard() {
  let hosts = vec![
    steady("one", Gem::Pink, (90.0, 90.0)),
    steady("two", Gem::Lime, (50.0, 50.0)),
  ];
  let mut stage = Stage::with_size(1360.0, 2000.0, hosts);
  let cpu = |stage: &mut Stage, cpu| {
    let snapshot = Snapshot::default().with_at(mako_model::now()).with_cpu(cpu);
    stage.change_host(0, &Event::Snapshot(Box::new(snapshot)));
  };
  let is_first = |stage: &mut Stage| stage.area("host-one").top() < stage.area("host-two").top();
  stage.click("sort-CPU");
  assert!(is_first(&mut stage));
  stage.point_at_row("two");
  cpu(&mut stage, 10.0);
  assert!(is_first(&mut stage));
  stage.point_away();
  assert!(!is_first(&mut stage));
  stage.press(&["down"]);
  cpu(&mut stage, 95.0);
  assert!(!is_first(&mut stage));
  stage.press(&["escape"]);
  assert!(is_first(&mut stage));
}

#[test]
fn it_lights_nothing_for_a_host_that_is_offline_or_hidden() {
  let mut stage = stage();
  let point = |stage: &mut Stage, name: &str| {
    let at = stage.center(format!("legend-{name}").into());
    stage.pointer(at, false, false);
    assert!(stage.lights_none(), "the entry of {name}");
    stage.point_at_row(name);
    assert!(stage.lights_none(), "the row of {name}");
    stage.point_away();
    stage.tab_to(name);
    assert!(stage.lights_none(), "the keyboard on {name}");
  };
  point(&mut stage, "laptop");
  stage.click("legend-nas-01");
  point(&mut stage, "nas-01");
  // The line comes back under the keyboard.
  stage.press(&["space"]);
  assert!(stage.lights("nas-01"));
}

#[test]
fn it_lights_up_a_host_in_every_graph() {
  let mut stage = stage();
  assert!(stage.lights_none());
  let entry = stage.center("legend-nas-01".into());
  stage.pointer(entry, false, false);
  assert!(stage.lights("nas-01"));
  // It has no GPU, and nobody measured its latency.
  assert_eq!(stage.label("highest-GPU").as_deref(), Some("nas-01, n/a"));
  assert_eq!(stage.label("highest-Latency").as_deref(), Some("nas-01, n/a"));
  stage.point_away();
  assert!(stage.lights_none());
  stage.point_at_row("media-box");
  assert!(stage.lights("media-box"));
  stage.point_away();
  assert!(stage.lights_none());
  stage.tab_to("workstation");
  assert!(stage.lights("workstation"));
  // The pointer wins over the keyboard, until it leaves.
  stage.point_at_row("nas-01");
  assert!(stage.lights("nas-01"));
  stage.point_away();
  assert!(stage.lights("workstation"));
  stage.press(&["down"]);
  let row = stage.read(|mako| mako.overview.selected().unwrap().to_owned());
  assert!(stage.lights(&row));
  // A click anywhere on the row still opens the host.
  let name = stage.area("host-media-box").origin + gpui_kit::point(px(50.0), px(20.0));
  stage.pointer(name, false, true);
  stage.release(name);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host("media-box".into()));
}

#[cfg(not(windows))] // Windows cannot draw an image in a test.
#[test]
fn it_lifts_the_line_of_the_host_and_fades_the_others() {
  let palette = crate::palette::Palette::dark();
  let hosts = vec![
    steady("high", Gem::Pink, (90.0, 90.0)),
    steady("low", Gem::Lime, (40.0, 40.0)),
  ];
  let (high, low) = (palette.gem(Gem::Pink), palette.gem(Gem::Lime));
  // With and without room for the times, where the highest host has the wide line at rest.
  for (width, has_low) in [(1360.0, true), (560.0, false)] {
    let mut stage = Stage::with_size(width, 2400.0, hosts.clone());
    stage.turn_theme(Mode::Dark);
    assert!(stage.has_line(0.9, high));
    assert_eq!(stage.has_line(0.4, low), has_low);
    let entry = stage.center("legend-low".into());
    stage.pointer(entry, false, false);
    assert!(stage.has_line(0.4, low) && !stage.has_line(0.9, high));
  }
}

#[test]
fn it_looks_as_drawn_when_somebody_points() {
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    for width in [1360.0, 560.0] {
      let mut stage = Stage::with_size(width, 2400.0, hosts());
      stage.turn_theme(mode);
      stage.point_at("chart-CPU", 0.3, 0.4);
      stage.save(&format!("pointing-time-{name}-{width}"));
      stage.point_at_row("nas-01");
      stage.save(&format!("pointing-row-{name}-{width}"));
      stage.point_away();
      stage.tab_to("nas-01");
      stage.save(&format!("pointing-keyboard-{name}-{width}"));
    }
  }
}

#[test]
fn it_says_what_every_graph_had_at_the_pointer() {
  let hosts = vec![
    steady("before", Gem::Pink, (90.0, 10.0)),
    steady("after", Gem::Lime, (20.0, 100.0)),
  ];
  let mut stage = Stage::with_size(1360.0, 2000.0, hosts);
  for chart in ["chart-Memory", "chart-CPU"] {
    stage.point_at(chart, 0.5, 0.5);
    assert_eq!(
      stage.label("highest-CPU").as_deref(),
      Some("Highest at the pointer: before, 90%")
    );
  }
  let (tip, chart) = (stage.area("graph-tip"), stage.area("chart-CPU"));
  assert!(chart.contains(&tip.origin), "{tip:?} outside {chart:?}");
  assert_eq!(
    stage.label("legend-after").as_deref(),
    Some("after, CPU 20%, line shown")
  );
  // Both at once: the time of the pointer, and the host with the keyboard.
  stage.tab_to("after");
  stage.point_at("chart-Memory", 0.5, 0.5);
  assert_eq!(stage.label("highest-CPU").as_deref(), Some("after, 20%"));
  stage.point_away();
  assert_eq!(stage.label("highest-CPU").as_deref(), Some("after, 100%"));
}

#[test]
fn it_starts_and_ends_the_table_at_the_edge_of_its_content() {
  let mut stage = stage();
  let (row, head) = (stage.area("host-nas-01"), stage.area("sort-Host"));
  assert_eq!(head.left() - row.left(), ui::gap::EDGE);
  assert_eq!(row.right() - stage.area("sort-Load").right(), ui::gap::EDGE);
}
