use mako_model::Latency;
use pretty_assertions::assert_eq;

use super::*;

const LAB: [&str; 12] = [
  "nas-01",
  "workstation",
  "media-box",
  "pi",
  "build-01",
  "htpc",
  "backup-box",
  "nas-02",
  "nas-03",
  "old-nas",
  "laptop",
  "router",
];

impl Stage {
  /// The hosts in the row and in the list, by where they are.
  pub(super) fn legend(&mut self) -> (Vec<String>, Vec<String>) {
    let (shown, _) = self.read(|mako| mako.overview.legend.counts());
    let names = self.read(|mako| {
      let names = mako.hosts.iter().map(|host| host.host().name().clone());
      names.collect::<Vec<_>>()
    });
    let mut found: Vec<_> = names
      .into_iter()
      .filter_map(|name| Some((self.entry(&name)?, name)))
      .collect();
    let mut rest = found.split_off(shown);
    found.sort_by_key(|(bounds, _)| bounds.left());
    rest.sort_by_key(|(bounds, _)| bounds.top());
    let names = |found: Vec<(_, String)>| found.into_iter().map(|(_, name)| name).collect();
    (names(found), names(rest))
  }

  /// How far the page is scrolled down.
  pub(super) fn page_offset(&mut self) -> gpui_kit::Pixels {
    -self.read(|mako| mako.scroll.offset().y)
  }

  /// Changes the hosts that Mako shows.
  pub(super) fn change_hosts(&mut self, change: impl FnOnce(&mut Vec<HostState>)) {
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        change(&mut mako.hosts);
        cx.notify();
      });
    });
    self.draw();
  }

  fn entry(&mut self, name: &str) -> Option<gpui_kit::Bounds<gpui_kit::Pixels>> {
    self.find(format!("legend-{name}")).map(|entry| entry.bounds())
  }

  /// What has the keyboard, by the name of its host or as `more` or `page`.
  pub(super) fn holder(&mut self) -> String {
    let names = self.read(|mako| {
      let names = mako.hosts.iter().map(|host| host.host().name().clone());
      names.collect::<Vec<_>>()
    });
    let mako = self.mako.clone();
    let is_page = self
      .cx
      .update_window(self.window, |_, window, cx| mako.read(cx).focus.is_focused(window))
      .unwrap();
    let mut has_focus = |id: String| self.find(id).is_some_and(|found| found.focused() == Some(true));
    if has_focus("more-hosts".into()) {
      return "more".into();
    }
    if let Some(name) = names.into_iter().find(|name| has_focus(format!("legend-{name}"))) {
      return name;
    }
    if is_page { "page" } else { "elsewhere" }.into()
  }

  fn is_listing(&mut self) -> bool {
    let is_open = self.read(|mako| mako.overview.legend.is_open());
    assert_eq!(self.shows("more-hosts-list"), is_open);
    is_open
  }

  /// Presses Tab until this has the keyboard.
  pub(super) fn tab_to(&mut self, holder: &str) {
    for _ in 0..60 {
      if self.holder() == holder {
        return;
      }
      self.press(&["tab"]);
    }
    panic!("Tab never comes to {holder}");
  }
}

fn lab(names: &[&str]) -> Vec<HostState> {
  let snapshot = Snapshot::default()
    .with_core_count(4)
    .with_interfaces(vec![Interface::new("eno1", 124.9e6, 8e6)])
    .with_load(Some([12345.67, 2.0, 2.0]));
  let host = |(index, name): (usize, &&str)| {
    host(
      name,
      SourceType::Agent,
      Gem::ALL[index % 8],
      17.0 + 6.0 * index as f64,
      &snapshot,
    )
  };
  names.iter().enumerate().map(host).collect()
}

fn offline() -> Event {
  Event::Disconnected {
    cause: Cause::NoAnswer,
    reason: "No route to host (os error 113)".into(),
    stop: None,
  }
}

#[test]
fn it_closes_the_list_on_a_press_or_a_focus_elsewhere() {
  let mut stage = Stage::with_size(900.0, 700.0, lab(&LAB));
  stage.click("more-hosts");
  assert!(stage.is_listing());
  stage.click("more-hosts");
  assert!(!stage.is_listing());
  stage.click("more-hosts");
  let bounds = stage.find("more-hosts-list".into()).unwrap().bounds();
  stage.pointer(bounds.bottom_left() + gpui_kit::point(px(-40.0), px(0.0)), false, true);
  assert!(!stage.is_listing());
  stage.tab_to("more");
  stage.press(&["enter"]);
  assert!(stage.is_listing());
  stage.press(&["tab"]);
  let (row, rest) = stage.legend();
  assert_eq!(stage.holder(), rest[0]);
  stage.press(&["shift-tab"]);
  assert_eq!((stage.holder(), stage.is_listing()), ("more".into(), true));
  stage.press(&["shift-tab"]);
  assert_eq!(
    (stage.holder(), stage.is_listing()),
    (row[row.len() - 1].clone(), false)
  );
  stage.tab_to("more");
  stage.press(&["enter"]);
  for name in &rest {
    stage.press(&["tab"]);
    assert_eq!((&stage.holder(), stage.is_listing()), (name, true));
  }
  stage.press(&["tab"]);
  assert_eq!((stage.holder(), stage.is_listing()), ("elsewhere".into(), false));
}

#[test]
fn it_closes_the_list_with_escape_and_leaves_the_page_where_it_is() {
  let mut stage = Stage::with_size(900.0, 500.0, lab(&LAB));
  stage.turn_wheel(gpui_kit::point(px(450.0), px(450.0)), -60.0);
  let offset = stage.page_offset();
  assert_eq!(offset, px(60.0));
  stage.tab_to("more");
  stage.press(&["space", "tab", "tab", "escape"]);
  assert_eq!((stage.holder(), stage.is_listing()), ("more".into(), false));
  assert_eq!(stage.page_offset(), offset);
  stage.press(&["escape"]);
  assert_eq!((stage.holder(), stage.page_offset()), ("page".into(), px(0.0)));
}

#[test]
fn it_fills_the_row_and_lists_the_rest_in_the_order_of_servers() {
  let mut stage = Stage::new(lab(&LAB));
  let (row, rest) = stage.legend();
  assert_eq!((row.len(), rest.len()), (6, 0));
  assert_eq!(stage.label("more-hosts").unwrap(), "6 more hosts");
  stage.click("more-hosts");
  let (row, rest) = stage.legend();
  assert_eq!((row.len(), rest.len()), (6, 6));
  assert_eq!([row, rest].concat(), LAB);
  for (width, shown) in [(1200.0, 5), (560.0, 1), (2560.0, 12)] {
    stage.resize(width, 900.0);
    assert_eq!(stage.read(|mako| mako.overview.legend.counts()), (shown, 12 - shown));
  }
  assert!(!stage.shows("more-hosts"));
}

#[test]
fn it_fits_the_last_host_to_the_pixel() {
  // The entries of both hosts, the space between them and the padding of the page.
  let width = 168.0 + 8.0 + 207.0 + 48.0;
  let mut stage = Stage::with_size(width, 700.0, lab(&LAB[..2]));
  assert_eq!(stage.entry("nas-01").unwrap().left(), px(24.0));
  assert_eq!(stage.entry("workstation").unwrap().right(), px(width - 24.0));
  assert!(!stage.shows("more-hosts"));
  stage.resize(width - 1.0, 700.0);
  assert_eq!(stage.label("more-hosts").unwrap(), "1 more host");
  assert_eq!(stage.entry("workstation"), None);
  // No room for a whole entry, and still the first host shows.
  stage.resize(170.0 + 48.0, 700.0);
  assert!(stage.shows("legend-nas-01"));
  let mut only = Stage::with_size(120.0 + 48.0, 700.0, lab(&LAB[..1]));
  assert_eq!(only.entry("nas-01").unwrap().size.width, px(120.0));
}

#[test]
fn it_gives_the_keyboard_to_the_next_host_when_one_goes_away() {
  let mut stage = Stage::with_size(900.0, 700.0, lab(&LAB));
  let without = |stage: &mut Stage, name: &str| {
    stage.change_hosts(|hosts| hosts.retain(|host| host.host().name() != name));
  };
  stage.tab_to("nas-01");
  without(&mut stage, "nas-01");
  assert_eq!(stage.holder(), "workstation");
  stage.tab_to("more");
  stage.press(&["enter", "tab", "tab"]);
  let (_, rest) = stage.legend();
  assert_eq!(stage.holder(), rest[1]);
  without(&mut stage, &rest[1]);
  assert_eq!(stage.holder(), rest[2]);
  stage.tab_to("router");
  without(&mut stage, "router");
  assert_eq!((stage.holder(), stage.is_listing()), ("laptop".into(), true));
  // The last one in the list, whose button goes with it.
  let shown = stage.legend().0.len();
  stage.change_hosts(|hosts| {
    let last = hosts.pop().unwrap();
    hosts.truncate(shown);
    hosts.push(last);
  });
  assert_eq!(stage.holder(), "laptop");
  let (row, _) = stage.legend();
  without(&mut stage, "laptop");
  assert_eq!(stage.holder(), row[shown - 1]);
  assert!(!stage.shows("more-hosts"));
  stage.change_hosts(Vec::clear);
  assert_eq!(stage.holder(), "page");
  stage.press(&["?"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Help);
}

#[test]
fn it_hides_a_host_in_the_list_and_moves_nothing() {
  let mut stage = Stage::new(lab(&LAB));
  stage.click("more-hosts");
  let before = LAB.map(|name| stage.entry(name));
  let button = stage.find("more-hosts".into()).unwrap().bounds();
  stage.click("legend-old-nas");
  assert!(stage.is_listing());
  assert_eq!(LAB.map(|name| stage.entry(name)), before);
  assert_eq!(stage.find("more-hosts".into()).unwrap().bounds(), button);
  assert_eq!(stage.label("more-hosts").unwrap(), "6 more hosts, 1 hidden");
  let label = stage.label("legend-old-nas").unwrap();
  assert!(
    label.starts_with("old-nas, CPU ") && label.ends_with(", line hidden"),
    "{label}"
  );
  stage.click("legend-old-nas");
  assert_eq!(stage.label("more-hosts").unwrap(), "6 more hosts");
}

#[test]
fn it_keeps_each_entry_where_it_is_whatever_a_host_says() {
  let mut stage = Stage::with_one_box(1360.0, 1330.0, lab(&LAB[..7]));
  stage.press(&["o"]);
  stage.turn_options(OptionsPage::Graphs);
  stage.press(&["down"; 14]);
  stage.click("Network rates in: Bits");
  stage.press(&["m"]);
  let before = LAB.map(|name| stage.entry(name));
  assert!(before[4].is_some());
  let check = |stage: &mut Stage, label: &str, end: &str| {
    let spoken = stage.label(&format!("legend-{label}")).unwrap();
    assert!(spoken.contains(end), "{spoken}");
    assert_eq!(LAB.map(|name| stage.entry(name)), before, "{spoken}");
  };
  stage.click("Network");
  check(&mut stage, "nas-01", "Network ");
  stage.click("Load");
  check(&mut stage, "pi", "pi, Load 12345.67, line shown");
  stage.click("CPU");
  stage.change_host(1, &offline());
  check(&mut stage, "workstation", "workstation, offline, line shown");
  // No reading of it is near the start of the graph.
  let area = stage.find("chart-CPU".into()).unwrap().bounds();
  stage.change_hosts(|hosts| {
    let host = Host::new("media-box", "media-box.lan", SourceType::Agent).unwrap();
    hosts[2] = HostState::new(host, None, Vec::new());
    hosts[2].apply(&Event::Connected("agent".into()));
    let snapshot = Snapshot::default().with_at(mako_model::now()).with_cpu(66.0);
    hosts[2].apply(&Event::Snapshot(Box::new(snapshot)));
  });
  check(&mut stage, "media-box", "media-box, CPU 66%, line shown");
  stage.pointer(area.origin + gpui_kit::point(px(200.0), px(50.0)), false, false);
  check(&mut stage, "media-box", "media-box, CPU n/a, line shown");
}

#[test]
fn it_looks_as_drawn_in_every_state() {
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    let mut names = LAB;
    names[7] = "rack-02-storage-shelf-07";
    let mut stage = Stage::with_size(1360.0, 700.0, lab(&names));
    stage.turn_theme(mode);
    stage.change_host(1, &offline());
    stage.click("legend-workstation");
    stage.click("legend-media-box");
    stage.change_hosts(|hosts| {
      let host = Host::new("pi", "pi.lan", SourceType::Ssh).unwrap();
      hosts[3] = HostState::new(host, None, Vec::new());
    });
    stage.click("more-hosts");
    stage.click("legend-nas-03");
    stage.press(&["tab"]);
    stage.save(&format!("legend-pointer-{name}"));
    stage.tab_to("more");
    stage.press(&["enter", "tab", "tab"]);
    assert_eq!(stage.holder(), "rack-02-storage-shelf-07");
    assert!(stage.shows("full-name"));
    stage.save(&format!("legend-list-{name}"));
    stage.resize(560.0, 400.0);
    stage.save(&format!("legend-narrow-{name}"));
  }
}

#[test]
fn it_moves_the_keyboard_with_the_size_of_the_window() {
  let mut stage = Stage::new(lab(&LAB));
  stage.tab_to("htpc");
  stage.resize(1200.0, 1330.0);
  assert_eq!(stage.holder(), "more");
  stage.press(&["enter", "tab"]);
  assert_eq!((stage.holder(), stage.is_listing()), ("htpc".into(), true));
  // All of them fit, so the list closes and stays closed.
  stage.resize(2560.0, 1330.0);
  assert_eq!((stage.holder(), stage.is_listing()), ("router".into(), false));
  stage.resize(1200.0, 1330.0);
  assert_eq!((stage.holder(), stage.is_listing()), ("more".into(), false));
  stage.resize(2560.0, 1330.0);
  assert_eq!(stage.holder(), "router");
}

#[test]
fn it_reaches_the_last_host_in_the_smallest_window() {
  let mut stage = Stage::with_size(560.0, 400.0, lab(&LAB));
  let mako = stage.mako.clone();
  stage
    .cx
    .update(|cx| mako.update(cx, |mako, _| mako.error = Some("The disk is full. ".repeat(12).into())));
  stage.draw();
  let last = |stage: &mut Stage, why: &str| {
    let list = stage.find("more-hosts-list".into()).unwrap().bounds();
    assert!(
      list.top() >= px(8.0) && list.bottom() <= px(392.0) && list.left() >= px(8.0) && list.right() <= px(552.0),
      "{why}: {list:?}"
    );
    let last = stage.entry("router").unwrap();
    assert!(
      last.top() >= list.top() && last.bottom() <= list.bottom(),
      "{why}: {last:?} in {list:?}"
    );
  };
  for offset in [0.0, 150.0] {
    let mako = stage.mako.clone();
    let place = gpui_kit::point(px(0.0), px(-offset));
    stage
      .cx
      .update(|cx| mako.update(cx, |mako, _| mako.scroll.set_offset(place)));
    stage.tab_to("more");
    stage.press(&["enter"]);
    let start = stage.page_offset();
    let middle = stage.center("more-hosts-list".into());
    assert!(stage.shows("more-hosts-bar"));
    for _ in 0..12 {
      stage.turn_wheel(middle, -120.0);
    }
    assert_eq!(stage.page_offset(), start);
    last(&mut stage, "wheel");
    stage.press(&["escape", "enter"]);
    stage.tab_to("router");
    last(&mut stage, "keyboard");
    stage.press(&["escape"]);
  }
}

#[test]
fn it_shows_latency_and_explains_only_the_current_gap() {
  for (latency, reason) in [
    (Latency::Busy, "Too busy to time"),
    (Latency::Local, "This is the computer Mako runs on"),
    (Latency::NoAnswer, "No answer to the last ping"),
    (Latency::Pending, "Not measured yet"),
  ] {
    let local = latency == Latency::Local;
    let source = if local { SourceType::Local } else { SourceType::Agent };
    let snapshot = Snapshot::default().with_latency(latency);
    let mut stage = Stage::with_one_box(560.0, 900.0, vec![host("pi", source, Gem::ALL[0], 1.0, &snapshot)]);
    stage.click("Latency");
    let empty = if local {
      "No other host to measure yet"
    } else {
      "No latency in this time"
    };
    assert_eq!(stage.label("latency-empty").unwrap(), empty);
    assert_eq!(
      stage.label("legend-pi").unwrap(),
      format!("pi, Latency n/a, {reason}, line shown")
    );
    stage.tab_to("pi");
    assert_eq!(stage.label("full-name").unwrap(), reason);
    stage.save("latency-narrow");
    let chart = stage.center("chart-Latency".into());
    stage.pointer(chart, false, false);
    assert_eq!(stage.label("legend-pi").unwrap(), "pi, Latency n/a, line shown");
    assert!(stage.label("graph-tip").unwrap().contains("pi n/a"));
    let entry = stage.entry("pi").unwrap().center();
    stage.pointer(entry, false, false);
    assert_eq!(stage.label("full-name").unwrap(), reason);
  }
}

#[test]
fn it_shows_latency_in_the_past_independently_of_the_last_reply() {
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    let mut hosts = Vec::new();
    for (label, past, now) in [
      ("old", Latency::Milliseconds(23.0), Latency::NoAnswer),
      ("new", Latency::Pending, Latency::Milliseconds(0.4)),
    ] {
      let snapshot = Snapshot::default().with_latency(past);
      let mut state = host(label, SourceType::Agent, Gem::ALL[hosts.len()], 1.0, &snapshot);
      state.apply(&Event::Snapshot(Box::new(
        snapshot.with_at(mako_model::now()).with_latency(now),
      )));
      hosts.push(state);
    }
    let mut stage = Stage::with_one_box(1360.0, 1330.0, hosts);
    stage.turn_theme(mode);
    stage.click("Latency");
    assert!(stage.label("legend-old").unwrap().contains("No answer"));
    assert!(stage.label("legend-new").unwrap().contains("0.4 ms"));
    stage.save(&format!("latency-{name}"));
    stage.press(&["o"]);
    stage.turn_options(OptionsPage::Graphs);
    stage.click("Graph smoothing: High");
    stage.press(&["m"]);
    stage.click("Latency");
    stage.save(&format!("latency-high-{name}"));
    let chart = stage.center("chart-Latency".into());
    stage.pointer(chart, false, false);
    assert_eq!(stage.label("legend-old").unwrap(), "old, Latency 23 ms, line shown");
    assert_eq!(stage.label("legend-new").unwrap(), "new, Latency n/a, line shown");
    assert!(stage.label("graph-tip").unwrap().ends_with("new n/a"));
    stage.click("1h");
    assert_eq!(stage.label("latency-empty").unwrap(), "No latency in this time");
    assert_eq!(stage.label("legend-old").unwrap(), "old, Latency n/a, line shown");
  }
}

#[test]
fn it_shows_the_whole_name_of_a_cut_one() {
  let whole = "rack-02-storage-shelf7";
  let cut = "rack-02-storage-shelf-7";
  let long = "the-old-tower-under-the-stairs-".repeat(6);
  let mut stage = Stage::with_size(560.0, 700.0, lab(&[cut, whole, &long]));
  assert_eq!(stage.entry(cut).unwrap().size.width, px(293.0));
  let check = |stage: &mut Stage, name: &str| {
    assert_eq!(stage.label("full-name").unwrap(), name);
    let (layer, entry) = (
      stage.find("full-name".into()).unwrap().bounds(),
      stage.entry(name).unwrap(),
    );
    assert!(layer.left() >= px(8.0) && layer.right() <= px(552.0), "{layer:?}");
    // The layer stands on a whole pixel.
    assert!(
      (entry.top() - layer.bottom() - px(6.0)).abs() < px(1.0),
      "{layer:?} over {entry:?}"
    );
  };
  let over = stage.center(format!("legend-{cut}").into());
  stage.pointer(over, false, false);
  check(&mut stage, cut);
  stage.save("legend-full-name");
  stage.pointer(gpui_kit::point(px(2.0), px(690.0)), false, false);
  assert!(!stage.shows("full-name"));
  stage.tab_to(cut);
  check(&mut stage, cut);
  stage.press(&["tab", "enter", "tab"]);
  assert_eq!((stage.holder(), stage.shows("full-name")), (whole.into(), false));
  stage.press(&["tab"]);
  check(&mut stage, &long);
  assert!(stage.find("full-name".into()).unwrap().bounds().size.height > px(60.0));
  stage.save("legend-full-name-long");
}
