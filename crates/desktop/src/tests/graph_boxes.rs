//! The boxes of the graphs on Overview.

use mako_model::Metric::{Cpu, Gpu, Latency, Load, Memory};
use pretty_assertions::assert_eq;

use super::{graph_sizes::page, *};

const ALL: [&str; 7] = ["CPU", "Memory", "GPU", "Disk", "Network", "Latency", "Load"];

impl Stage {
  /// Whether the middle of the CPU graph has this color at this share of its scale.
  #[cfg(not(windows))] // Windows cannot draw an image in a test.
  pub(super) fn has_line(&mut self, share: f32, color: gpui_kit::Rgba) -> bool {
    let chart = self.area("chart-CPU");
    let scale = self
      .cx
      .update_window(self.window, |_, window, _| window.scale_factor())
      .unwrap();
    let image = self.cx.capture_screenshot(self.window).unwrap();
    let color = [color.r, color.g, color.b].map(|part| (part * 255.0).round() as u8);
    let x = (f32::from(chart.center().x) * scale) as u32;
    let y = (f32::from(chart.top() + chart.size.height * (1.0 - share)) * scale) as u32;
    (y - 4..=y + 4).any(|y| image.get_pixel(x, y).0[..3] == color)
  }

  /// Starts to drag a graph by its name.
  fn lift(&mut self, graph: &'static str) {
    let start = self.center(graph.into());
    self.pointer(start, false, true);
    self.pointer(start + gpui_kit::point(px(12.0), px(6.0)), true, false);
  }

  /// Ends a drag where nothing takes it.
  fn let_go(&mut self) {
    self.release(gpui_kit::point(px(2.0), px(2.0)));
  }

  /// Whether a graph has the times under it. With none, it runs to the foot of its box.
  fn has_times(&mut self, graph: &str) -> bool {
    let chart = self.area(&format!("chart-{graph}"));
    let foot = self.area(&format!("graph-{graph}")).bottom() - chart.bottom();
    assert!(foot.abs() < px(0.5) || foot > px(20.0), "{graph}: {foot:?}");
    foot > px(20.0)
  }
}

/// A host whose CPU was at the first value, and is at the second one now.
pub(super) fn steady(name: &str, color: Gem, (before, now): (f64, f64)) -> HostState {
  let host = Host::new(name, "box.lan", SourceType::Agent).unwrap().with_color(color);
  let mut state = HostState::new(host, None, Vec::new());
  state.apply(&Event::Connected("agent".into()));
  let end = mako_model::now();
  for ago in (0..=120).rev() {
    let snapshot = Snapshot::default().with_at(end - ago * 1000);
    let snapshot = snapshot.with_cpu(if ago == 0 { now } else { before });
    state.apply(&Event::Snapshot(Box::new(snapshot)));
  }
  state
}

#[test]
fn it_drops_a_graph_in_the_middle_of_a_box() {
  for mode in [Mode::Dark, Mode::Light] {
    let mut stage = Stage::with_size(1360.0, 1700.0, hosts());
    stage.turn_theme(mode);
    let rows = |stage: &Stage| stage.monitor.settings().overview().rows().to_vec();
    let first = rows(&stage);
    stage.lift("Memory");
    assert_eq!(stage.label("Onto: CPU").as_deref(), Some("Onto CPU, as a tab"));
    assert_eq!(stage.label("Here: Memory").as_deref(), Some("It is here now"));
    assert!(!stage.shows("Onto: Memory") && !stage.shows("Above: Memory"));
    stage.let_go();
    // The box that it came from takes nothing.
    stage.drag("Memory", "Here: Memory", "");
    assert_eq!(rows(&stage), first);
    stage.drag("Memory", "Onto: CPU", &format!("middle-one-{mode:?}"));
    assert_eq!(rows(&stage)[0], [[Cpu, Memory]]);
    assert!(stage.shows("chart-Memory") && !stage.shows("Onto: CPU"));
    stage.lift("GPU");
    assert_eq!(stage.label("Onto: CPU").as_deref(), Some("As a tab"));
    stage.let_go();
    stage.drag("GPU", "Onto: CPU", &format!("middle-tabs-{mode:?}"));
    assert_eq!(rows(&stage)[0], [[Cpu, Memory, Gpu]]);
    stage.lift("CPU");
    assert_eq!(stage.label("Onto: CPU").as_deref(), Some("It is here now"));
    assert_eq!(stage.label("Above: CPU").as_deref(), Some("Above"));
    stage.let_go();
    // It does not go to the end of its own tabs.
    stage.drag("CPU", "Onto: CPU", &format!("middle-own-{mode:?}"));
    assert_eq!(rows(&stage)[0], [[Cpu, Memory, Gpu]]);
  }
}

#[test]
fn it_gives_every_graph_its_own_box_at_first() {
  for (mode, scale) in [(Mode::Dark, 1.0), (Mode::Light, 1.0), (Mode::Dark, 1.5)] {
    let mut stage = Stage::with_size(1360.0, 1700.0, hosts());
    stage.turn_theme(mode);
    stage.scale_text(scale);
    let boxes = ALL.map(|graph| stage.area(&format!("graph-{graph}")));
    let heights = boxes.map(|area| f32::from(area.size.height).round());
    assert_eq!(heights, [360.0, 360.0, 210.0, 210.0, 210.0, 210.0, 210.0]);
    let share = boxes[0].size.width / (boxes[0].size.width + boxes[1].size.width);
    assert!((share - 0.64).abs() < 0.002, "{share}");
    assert!(ALL.iter().all(|graph| stage.label(&format!("tabs-{graph}")).is_none()));
    // Only the first box is wide and tall enough for the times and for what it shows.
    for graph in ALL {
      assert_eq!(stage.has_times(graph), graph == "CPU" && scale == 1.0, "{graph}");
      let about = stage.find(format!("about-{graph}"));
      assert_eq!(about.is_some(), graph == "CPU" && scale == 1.0);
    }
    stage.save(&format!("boxes-first-{mode:?}-{scale}"));
  }
}

#[test]
fn it_gives_the_times_to_a_box_with_room() {
  let config = |height: u32| {
    format!(
      "graphs = [[['cpu']], [['gpu', 'memory', 'disk', 'network', 'latency', 'load']]]\n\
      graph_sizes = [{{ row = [['cpu']], height = {height} }}]\n"
    )
  };
  // The page leaves 24 pixels on both sides of the box.
  for (width, height, scale, has_times) in [
    (608.0, 300, 1.0, true),
    (606.0, 300, 1.0, false),
    (608.0, 299, 1.0, false),
    (838.0, 300, 1.5, false),
    (888.0, 300, 1.5, true),
  ] {
    let mut stage = page(width, 1600.0, &config(height));
    stage.scale_text(scale);
    assert_eq!(stage.has_times("CPU"), has_times, "{width} {height} {scale}");
  }
}

#[test]
fn it_keeps_the_places_in_view_in_a_box_taller_than_the_window() {
  let config = "graphs = [[['gpu'], ['memory']], [['cpu']]]\n\
    graph_sizes = [{ row = [['cpu']], height = 1600 }]\n";
  let mut stage = page(1000.0, 1000.0, config);
  let scroll = stage.read(|mako| mako.scroll.clone());
  let view = scroll.bounds();
  stage.lift("Memory");
  // The places stay as the page moves under the pointer.
  for (name, scrolled) in [("head", 0.0), ("middle", -600.0), ("foot", -1500.0)] {
    stage.send(gpui_kit::PlatformInput::Scroll(gpui_kit::ScrollEvent {
      delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.0), px(scrolled) - scroll.offset().y)),
      position: view.center(),
      ..Default::default()
    }));
    assert_eq!(scroll.offset().y, px(scrolled));
    let graph = stage.area("graph-CPU");
    assert!(graph.size.height > view.size.height, "{graph:?}");
    let (above, onto, below) = (
      stage.area("Above: CPU"),
      stage.area("Onto: CPU"),
      stage.area("Below: CPU"),
    );
    assert!(
      above.top() >= view.top() && below.bottom() <= view.bottom(),
      "{name}: {above:?} {below:?}"
    );
    assert!(above.bottom() < onto.top() && onto.bottom() < below.top(), "{name}");
    assert!(onto.size.height > px(60.0), "{name}: {onto:?}");
    // The last step shows the foot of the box, and the places end there.
    assert_eq!(graph.bottom() < view.bottom(), name == "foot");
    assert!(below.bottom() < graph.bottom(), "{name}");
    stage.save(&format!("places-{name}"));
  }
  let onto = stage.center("Onto: CPU".into());
  stage.pointer(onto, true, false);
  stage.release(onto);
  assert_eq!(stage.monitor.settings().overview().rows()[1], [[Cpu, Memory]]);
}

#[cfg(not(windows))] // Windows cannot draw an image in a test.
#[test]
fn it_lifts_the_highest_host_in_a_small_box() {
  let palette = crate::palette::Palette::dark();
  let hosts = vec![
    steady("high", Gem::Pink, (90.0, 10.0)),
    steady("low", Gem::Lime, (40.0, 40.0)),
  ];
  let mut stage = Stage::with_size(1360.0, 1600.0, hosts);
  stage.turn_theme(Mode::Dark);
  let (high, low) = (palette.gem(Gem::Pink), palette.gem(Gem::Lime));
  assert!(stage.has_line(0.9, high) && stage.has_line(0.4, low));
  stage.resize(560.0, 2400.0);
  assert!(stage.has_line(0.9, high) && !stage.has_line(0.4, low));
  // With the first one hidden, the other is the highest.
  stage.click("legend-high");
  assert!(!stage.has_line(0.9, high) && stage.has_line(0.4, low));
}

#[test]
fn it_moves_a_graph_by_its_name() {
  let mut stage = Stage::with_size(1360.0, 1700.0, hosts());
  let rows = |stage: &Stage| stage.monitor.settings().overview().rows().to_vec();
  stage.drag("Load", "Left: Latency", "boxes-drag");
  assert_eq!(rows(&stage)[2], [[Load], [Latency]]);
  // On the name of another, they share its box.
  stage.drag("Memory", "CPU", "");
  assert_eq!(rows(&stage)[0], [[Cpu, Memory]]);
  assert!(stage.shows("tabs-CPU") && !stage.shows("about-CPU") && !stage.shows("highest-CPU"));
  stage.save("boxes-tabs");
  // A tab that leaves one behind takes the tabs with it, and the keyboard goes to the page.
  stage.click("CPU");
  stage.drag("Memory", "Right: CPU", "");
  assert_eq!(rows(&stage)[0], [[Cpu], [Memory]]);
  assert!(!stage.shows("tabs-CPU") && stage.shows("about-CPU"));
  let mako = stage.mako.clone();
  let is_page = stage
    .cx
    .update_window(stage.window, |_, window, cx| mako.read(cx).focus.is_focused(window));
  assert!(is_page.unwrap());
}

#[test]
fn it_names_the_host_with_the_highest_mean_and_its_value_now() {
  let hosts = vec![
    steady("dipped", Gem::Pink, (90.0, 10.0)),
    steady("peaked", Gem::Lime, (20.0, 100.0)),
    steady("same", Gem::Gold, (20.0, 100.0)),
  ];
  let mut stage = Stage::with_size(1360.0, 1600.0, hosts);
  let highest = |stage: &mut Stage| stage.label("highest-CPU");
  assert_eq!(highest(&mut stage).as_deref(), Some("Highest now: dipped, 10%"));
  stage.click("legend-dipped");
  // The first of two that are the same.
  assert_eq!(highest(&mut stage).as_deref(), Some("Highest now: peaked, 100%"));
  stage.click("legend-peaked");
  stage.click("legend-same");
  assert_eq!(highest(&mut stage), None);
  // No host has a GPU.
  assert!(!stage.shows("highest-GPU") && !stage.shows("gpu-note"));
}

#[test]
fn it_says_that_a_row_is_full() {
  for (width, height) in [(1360.0, 1700.0), (560.0, 3000.0)] {
    let mut stage = Stage::with_size(width, height, hosts());
    let before = stage.monitor.settings().overview().clone();
    stage.lift("CPU");
    for place in ["Left: Disk", "Right: Disk"] {
      assert_eq!(stage.label(place).as_deref(), Some("Row is full"), "{width}");
    }
    assert_eq!(stage.label("Onto: Disk").as_deref(), Some("Onto Disk, as a tab"));
    stage.let_go();
    stage.drag("CPU", "Left: Disk", &format!("full-{width}"));
    assert_eq!(*stage.monitor.settings().overview(), before);
    // A graph of the same row only changes its place there.
    stage.lift("GPU");
    assert_eq!(stage.label("Right: Disk").as_deref(), Some("Right"));
    stage.let_go();
  }
}
