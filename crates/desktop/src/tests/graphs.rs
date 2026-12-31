use mako_config::GraphStyle;
use mako_model::Latency;
use pretty_assertions::assert_eq;

use super::*;

impl Stage {
  /// Moves the pointer to this share of the width and height of a graph.
  fn point_at(&mut self, chart: &'static str, x: f32, y: f32) {
    let area = self
      .cx
      .update_window(self.window, |_, window, _| window.find(chart).bounds())
      .unwrap();
    let at = gpui_kit::point(area.size.width * x, area.size.height * y);
    self.pointer(area.origin + at, false, false);
  }

  /// Sets the clock of Mako to the newest reading, however long the window took to open.
  fn set_clock(&mut self) {
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        let readings = mako.hosts.iter().flat_map(|host| host.live().iter());
        mako.captured_at = readings.map(|reading| reading.at()).max().unwrap_or_default();
        cx.notify();
      });
    });
    self.draw();
  }

  fn tip(&mut self) -> String {
    self.label("graph-tip").unwrap_or_default()
  }
}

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
fn it_draws_a_single_fast_spike_and_keeps_its_value_at_the_pointer() {
  let host = Host::new("peak", "peak.lan", SourceType::Agent).unwrap();
  let mut state = HostState::new(host, None, Vec::new());
  state.apply(&Event::Connected("agent".into()));
  let now = mako_model::now();
  for step in 0..=1200 {
    let cpu = if step == 600 { 100.0 } else { 0.0 };
    let snapshot = Snapshot::default().with_at(now - (1200 - step) * 100).with_cpu(cpu);
    state.apply(&Event::Snapshot(Box::new(snapshot)));
  }
  let mut stage = Stage::with_size(560.0, 1600.0, vec![state]);
  stage.set_clock();
  for style in ["Smooth", "Pixel"] {
    stage.press(&["o"]);
    stage.turn_options(OptionsPage::Graphs);
    stage.click(SharedString::from(format!("Graph style: {style}")));
    stage.press(&["m"]);
    stage.save(&format!("peak-{style}"));
    stage.point_at("chart-CPU", 0.5, 0.5);
    assert!(stage.tip().contains("peak 100%"), "{}", stage.tip());
  }
}

#[test]
fn it_draws_every_graph_in_the_style_from_options() {
  for (width, mode) in [(1200.0, Mode::Dark), (560.0, Mode::Light)] {
    let mut stage = Stage::with_size(width, 2400.0, broken_hosts());
    stage.turn_theme(mode);
    assert_eq!(stage.monitor.settings().graph_style(), GraphStyle::Smooth);
    for style in ["Smooth", "Pixel"] {
      stage.press(&["o"]);
      stage.turn_options(OptionsPage::Graphs);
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

#[test]
fn it_explains_missing_latency_without_an_interface() {
  for (latency, reason) in [
    (Latency::Busy, "Too busy to time"),
    (Latency::Local, "This is the computer Mako runs on"),
    (Latency::NoAnswer, "No answer to the last ping"),
    (Latency::Pending, "Not measured yet"),
  ] {
    let source = if latency == Latency::Local {
      SourceType::Local
    } else {
      SourceType::Agent
    };
    let snapshot = Snapshot::default().with_latency(latency);
    let mut stage = Stage::new(vec![host("pi", source, Gem::Lime, 1.0, &snapshot)]);
    stage.open(Screen::Host("pi".into()));
    assert_eq!(
      stage.label("host-latency").unwrap(),
      format!("Latency to this host, n/a, {reason}")
    );
    assert!(!stage.shows("chart-Latency"));
    assert!(!stage.shows("chart-Network"));
  }
}

#[test]
fn it_keeps_latency_separate_from_traffic() {
  let snapshot = Snapshot::default()
    .with_latency(Latency::Milliseconds(0.4))
    .with_interfaces(vec![Interface::new("a", 10., 20.), Interface::new("b", 100., 200.)]);
  for (width, mode, style) in [(560., Mode::Light, "Pixel"), (1200., Mode::Dark, "Smooth")] {
    let mut stage = Stage::with_size(
      width,
      3200.,
      vec![host("pi", SourceType::Agent, Gem::Lime, 1., &snapshot)],
    );
    stage.turn_theme(mode);
    for scale in ["Auto", "Shared", "Fixed"] {
      stage.press(&["o"]);
      stage.turn_options(OptionsPage::Graphs);
      stage.click(SharedString::from(format!("Network scale: {scale}")));
      stage.click(SharedString::from(format!("Graph style: {style}")));
      stage.click(if scale == "Fixed" {
        "Network rates in: Bits"
      } else {
        "Network rates in: Bytes"
      });
      stage.open(Screen::Host("pi".into()));
      stage.set_clock();
      stage.click("next-interface");
      stage.click("reset-totals");
      assert_eq!(stage.label("host-latency").unwrap(), "Latency to this host, 0.4 ms");
      assert_eq!(
        stage.label("latency-scale").unwrap(),
        "Top of graph: 4 ms. The interface above does not change it."
      );
      assert_eq!(
        stage.find("chart-Latency".into()).unwrap().bounds().size.height,
        px(80.)
      );
      stage.point_at("chart-Latency", 0.5, 0.5);
      assert_eq!(stage.tip(), "60s ago: Latency 0.4 ms, nearest");
      stage.save(&format!("host-latency-{width}"));
      stage.point_at("chart-Network", 0.5, 0.5);
      assert!(stage.tip().contains("Down") && !stage.tip().contains("Latency"));
    }
    stage.change_host(
      0,
      &Event::Snapshot(Box::new(
        snapshot
          .clone()
          .with_at(mako_model::now() + 1000)
          .with_latency(Latency::NoAnswer),
      )),
    );
    stage.set_clock();
    stage.point_at("chart-Latency", 0.999, 0.5);
    assert!(stage.tip().contains("Latency n/a"), "{}", stage.tip());
    assert!(stage.label("host-latency").unwrap().contains("No answer"));
  }
}

#[test]
fn it_keeps_the_box_in_view_at_each_text_size() {
  let mut stage = Stage::with_size(560.0, 1100.0, hosts());
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  for name in [crate::widget::PIXEL_FONT, crate::widget::TEXT_FONT] {
    for scale in [0.85, 1.5] {
      stage.fit_text(name, false, scale);
      stage.press(&["home"]);
      if stage.area("chart-CPU").bottom() > px(1100.0) {
        stage.press(&["pagedown"]);
      }
      for x in [0.02, 0.49, 0.98] {
        stage.point_at("chart-CPU", x, 0.5);
        let bounds = stage.area("graph-tip");
        assert!(
          bounds.left() >= px(0.0) && bounds.right() <= px(560.0) && bounds.bottom() <= px(1100.0),
          "{bounds:?}"
        );
      }
    }
  }
}

#[test]
fn it_keeps_the_box_inside_a_narrow_window_with_many_hosts() {
  let snapshot = Snapshot::default().with_core_count(4);
  let hosts = || {
    let host = |index: u8| {
      let name = format!("a-host-with-a-long-name-in-the-rack-{index}");
      let base = f64::from(index) * 7.0 + 10.0;
      host(
        &name,
        SourceType::Agent,
        Gem::ALL[usize::from(index) % 8],
        base,
        &snapshot,
      )
    };
    (0..12).map(host).collect::<Vec<_>>()
  };
  for (width, height, mode) in [(560.0, 860.0, Mode::Light), (1200.0, 1330.0, Mode::Dark)] {
    let mut stage = Stage::with_size(width, height, hosts());
    stage.turn_theme(mode);
    for (x, name) in [(0.02, "left"), (0.49, "middle"), (0.51, "past"), (0.98, "right")] {
      stage.point_at("chart-CPU", x, 0.5);
      stage.save(&format!("tip-many-{name}-{width}"));
      assert_eq!(stage.tip().matches("rack").count(), 12);
      let tip = stage.find("graph-tip".into()).unwrap().bounds();
      let line = stage.find("chart-CPU".into()).unwrap().bounds();
      let line = line.left() + line.size.width * x;
      assert!(
        tip.left() >= px(0.0) && tip.right() <= px(width),
        "{name} at {width}: {tip:?}"
      );
      assert!(
        tip.top() >= px(0.0) && tip.bottom() <= px(height),
        "{name} at {width}: {tip:?}"
      );
      assert!(tip.right() < line || tip.left() > line, "{name} at {width}: {tip:?}");
    }
  }
}

#[test]
fn it_loads_history_only_while_overview_shows() {
  const LATER: i64 = 13 * 60 * 1000;
  let mut stage = Stage::new(Vec::new());
  let host = Host::new("box", "127.0.0.1:1", SourceType::Ssh).unwrap();
  stage.monitor.add_host(host, "").unwrap();
  let mako = stage.mako.clone();
  let turn_clock = |stage: &mut Stage, by: i64| {
    stage.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.captured_at += by;
        mako.load_history(cx);
        mako.overview.loaded()
      })
    })
  };
  stage.cx.update(|cx| mako.update(cx, |mako, cx| mako.refresh(cx)));
  stage.draw();
  stage.click("24h");
  let (first, is_loading) = stage.read(|mako| mako.overview.loaded());
  assert!(first.is_some() && !is_loading);
  stage.press(&["?"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Help);
  assert_eq!(turn_clock(&mut stage, LATER), (first, false));
  // Mako is paused, so nothing but the way back can load the new span.
  assert!(stage.read(|mako| mako.paused));
  stage.press(&["m"]);
  let (second, is_loading) = stage.read(|mako| mako.overview.loaded());
  assert!(second > first && !is_loading);
  assert_eq!(turn_clock(&mut stage, 0), (second, false));
}

#[test]
fn it_shows_the_values_at_the_pointer_in_a_box() {
  let mut stage = Stage::with_size(1360.0, 1800.0, broken_hosts());
  stage.set_clock();
  stage.drag("GPU", "Right: CPU", "");
  assert_eq!(stage.tip(), "");
  stage.point_at("chart-CPU", 0.999, 0.01);
  let tip = stage.tip();
  assert!(tip.starts_with("now: workstation 66%, nearest; build-01 "), "{tip}");
  assert!(tip.contains("; gaps 45%; ") && !tip.contains("laptop 57%"), "{tip}");
  stage.save("tip-overview");
  // The host with the pause has no reading near here.
  stage.point_at("chart-CPU", 0.358, 0.5);
  let tip = stage.tip();
  assert!(tip.starts_with("77s ago: ") && !tip.contains("gaps"), "{tip}");
  stage.click("legend-workstation");
  stage.point_at("chart-GPU", 0.25, 0.5);
  let tip = stage.tip();
  assert!(tip.starts_with("90s ago: ") && tip.contains("media-box 57%"), "{tip}");
  assert!(!tip.contains("workstation") && !tip.contains("nas-01"), "{tip}");
  stage.save("tip-overview-gpu");
  for name in ["gaps", "media-box"] {
    stage.click(SharedString::from(format!("legend-{name}")));
  }
  stage.click("1h");
  assert_eq!(stage.tip(), "");
  stage.click("Live");
  stage.point_at("chart-CPU", 0.5, 0.5);
  assert_ne!(stage.tip(), "");
  stage.pointer(gpui_kit::point(px(2.0), px(2.0)), false, false);
  assert_eq!(stage.tip(), "");
}

#[test]
fn it_shows_the_values_at_the_pointer_on_the_page_of_a_host() {
  let page = |width, mode| {
    let mut stage = Stage::with_size(width, 2600.0, hosts());
    stage.set_clock();
    stage.turn_theme(mode);
    stage.open(Screen::Host("workstation".into()));
    stage
  };
  let mut stage = page(1200.0, Mode::Dark);
  for (chart, words) in [
    ("chart-Cpu", "60s ago: CPU 6"),
    ("chart-Gpu", "60s ago: GPU 57%, nearest"),
    ("chart-Memory", "60s ago: Memory 59%, nearest"),
    ("chart-Storage", "60s ago: Read 34.0 MB/s, nearest; Write 13.0 MB/s"),
    ("chart-Network", "60s ago: Down "),
  ] {
    stage.point_at(chart, 0.5, 0.05);
    let tip = stage.tip();
    assert!(tip.starts_with(words), "{chart}: {tip}");
    stage.save(&format!("tip-{chart}"));
  }
  stage.press(&["o"]);
  stage.turn_options(OptionsPage::Graphs);
  stage.click("Network rates in: Bits");
  stage.click("Graph style: Pixel");
  stage.open(Screen::Host("workstation".into()));
  assert_eq!(stage.tip(), "");
  stage.point_at("chart-Network", 0.5, 0.95);
  let tip = stage.tip();
  assert!(tip.contains("Mbit/s") && tip.find("Down") < tip.find("Up"), "{tip}");
  stage.save("tip-network-pixel");
  stage.press(&["5"]);
  assert_eq!(stage.tip(), "");
  stage.click(gpui_kit::ElementId::from(("core", 3_usize)));
  stage.point_at("chart-Cpu", 0.25, 0.5);
  assert_eq!(stage.tip(), "90s ago: CPU 18%, nearest");
  stage.open(Screen::Host("media-box".into()));
  assert_eq!(stage.tip(), "");
  let mut narrow = page(560.0, Mode::Light);
  narrow.point_at("chart-Storage", 0.7, 0.5);
  narrow.save("tip-host-narrow");
  let tip = narrow.find("graph-tip".into()).unwrap().bounds();
  assert!(tip.left() > px(0.0) && tip.right() < px(560.0), "{tip:?}");
}
