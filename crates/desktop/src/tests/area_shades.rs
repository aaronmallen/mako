//! What "Area overlay" changes in the pictures of graphs.

use gpui_kit::Rgba;
use image::RgbaImage;
use pretty_assertions::assert_eq;

use super::*;
use crate::palette::{Palette, hex, mix};

/// The graphs of Overview that are small in every window. The one of the CPU is large in a wide window.
const SMALL: [&str; 6] = [
  "chart-Memory",
  "chart-GPU",
  "chart-Disk",
  "chart-Network",
  "chart-Latency",
  "chart-Load",
];

/// What the window shows with the option on and then off, and nothing else done between the two.
struct Pair {
  off: RgbaImage,
  on: RgbaImage,
  scale: f32,
}

impl Pair {
  /// Checks that the two differ in each of these areas, and at no other place.
  #[track_caller]
  fn assert_changed_in(&self, areas: &[Bounds<gpui_kit::Pixels>]) {
    let mut has_changed = vec![false; areas.len()];
    for (x, y, pixel) in self.on.enumerate_pixels() {
      if pixel != self.off.get_pixel(x, y) {
        let at = [x, y].map(|place| px((place as f32 + 0.5) / self.scale));
        let at = gpui_kit::point(at[0], at[1]);
        let area = areas.iter().position(|area| area.contains(&at));
        has_changed[area.unwrap_or_else(|| panic!("{at:?} changed"))] = true;
      }
    }
    assert_eq!(has_changed, vec![true; areas.len()]);
  }

  /// Checks the middle of a graph: a line in this color and width at this share of the height, shaded only with the
  /// option on, and the same pixels from the top down to the foot of the line.
  #[track_caller]
  fn assert_shaded(&self, chart: Bounds<gpui_kit::Pixels>, share: f32, (color, width): (Rgba, f32), panel: Rgba) {
    let [on, off] = [&self.on, &self.off].map(|image| self.column(image, chart));
    let foot = on.iter().rposition(|shown| *shown == hex(color)).unwrap();
    assert_eq!(on[..=foot], off[..=foot]);
    // An edge between two pixels of the screen has a color of its own.
    let wide = on.iter().filter(|shown| **shown == hex(color)).count() as f32 / self.scale;
    assert!(wide > width - 1.0 && wide <= width, "{wide} of {width} pixels");
    let under = (on.len() as f32 * (1.0 - share + 0.05)) as usize;
    assert_eq!(off[under], hex(panel));
    let shaded = hex(mix(panel, color, 0.18));
    let mut pairs = on[under].to_be_bytes().into_iter().zip(shaded.to_be_bytes());
    assert!(
      pairs.all(|(one, other)| one.abs_diff(other) <= 2),
      "{:06x} is not {shaded:06x}",
      on[under]
    );
  }

  /// The pixels in the middle of a graph, from its top to its foot.
  fn column(&self, image: &RgbaImage, chart: Bounds<gpui_kit::Pixels>) -> Vec<u32> {
    let at = |place: gpui_kit::Pixels| (f32::from(place) * self.scale) as u32;
    let rows = at(chart.top())..at(chart.bottom());
    rows
      .map(|y| {
        let [red, green, blue, _] = image.get_pixel(at(chart.center().x), y).0;
        u32::from_be_bytes([0, red, green, blue])
      })
      .collect()
  }
}

impl Stage {
  fn both(&mut self, name: &str) -> Pair {
    let [on, off] = [true, false].map(|is_on| {
      self.turn_area_overlay(is_on);
      self.capture(&format!("area-{name}-{}", if is_on { "on" } else { "off" }));
      self.cx.capture_screenshot(self.window).unwrap()
    });
    let scale = self
      .cx
      .update_window(self.window, |_, window, _| window.scale_factor())
      .unwrap();
    Pair {
      off,
      on,
      scale,
    }
  }

  /// Turns "Area overlay" on or off, and stays on the page.
  fn turn_area_overlay(&mut self, is_on: bool) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.update(cx, |mako, cx| {
          mako.change_settings(|settings| settings.with_area_overlay(is_on), window, cx)
        });
      })
      .unwrap();
    self.draw();
  }
}

/// A host that has every reading, each the same at all times. `percent` is its CPU, its memory and the rest that has a whole.
fn level(name: &str, color: Gem, percent: u32) -> HostState {
  let part = f64::from(percent);
  let host = Host::new(name, "box.lan", SourceType::Agent).unwrap().with_color(color);
  let mut state = HostState::new(host, None, Vec::new());
  state.apply(&Event::Connected("agent".into()));
  let snapshot = Snapshot::default()
    .with_cpu(part)
    .with_disk_read(Some(part * 1e6))
    .with_disk_write(Some(1e6))
    .with_gpus(vec![Gpu::new("A card", part)])
    .with_interfaces(vec![Interface::new("eno1", part * 1e6, 1e6)])
    .with_latency(mako_model::Latency::Milliseconds(part / 30.0))
    .with_load(Some([part / 30.0; 3]))
    .with_memory(Memory::default().with_total(100).with_used(percent.into()))
    .with_volumes(vec![Volume::new("tank", percent.into(), 100)]);
  let now = mako_model::now();
  for ago in (0..=120).rev() {
    let snapshot = snapshot.clone().with_at(now - ago * 1000);
    state.apply(&Event::Snapshot(Box::new(snapshot)));
  }
  state
}

#[test]
fn it_shades_small_graphs_and_a_host_that_is_pointed_at() {
  for (mode, palette) in [(Mode::Dark, Palette::dark()), (Mode::Light, Palette::light())] {
    let (high, low) = (palette.gem(Gem::Pink), palette.gem(Gem::Lime));
    for (width, is_small) in [(1360.0, false), (560.0, true)] {
      let mut stage = Stage::with_size(
        width,
        2400.0,
        vec![level("high", Gem::Pink, 90), level("low", Gem::Lime, 40)],
      );
      stage.turn_theme(mode);
      stage.set_clock();
      let (cpu, small) = (stage.area("chart-CPU"), SMALL.map(|id| stage.area(id)));
      let all = [&[cpu][..], &small].concat();
      let rest = stage.both(&format!("rest-{width}-{mode:?}"));
      if is_small {
        rest.assert_shaded(cpu, 0.9, (high, 3.0), palette.panel);
        rest.assert_changed_in(&all);
      } else {
        // A large graph has no shaded area until somebody points at a host.
        rest.assert_changed_in(&small);
      }
      let entry = stage.center("legend-low".into());
      stage.pointer(entry, false, false);
      let pointed = stage.both(&format!("pointed-{width}-{mode:?}"));
      pointed.assert_shaded(cpu, 0.4, (low, 3.0), palette.panel);
      pointed.assert_changed_in(&all);
    }
  }
}

#[test]
fn it_shades_the_graphs_of_a_host() {
  for (mode, palette) in [(Mode::Dark, Palette::dark()), (Mode::Light, Palette::light())] {
    let mut stage = Stage::with_size(1360.0, 2400.0, vec![level("high", Gem::Pink, 90)]);
    stage.turn_theme(mode);
    stage.open(Screen::Host("high".into()));
    stage.set_clock();
    let memory = stage.area("chart-Memory");
    let panels = ["Cpu", "Gpu", "Memory", "Storage", "Network", "Latency", "Load"]
      .map(|name| stage.area(&format!("panel-{name}")));
    let pair = stage.both(&format!("host-{mode:?}"));
    pair.assert_shaded(memory, 0.9, (palette.gem(Gem::Pink), 2.0), palette.panel);
    pair.assert_changed_in(&panels);
  }
}

#[test]
fn it_shades_the_sample_of_the_theme_editor() {
  let mut stage = Stage::with_size(1360.0, 2400.0, hosts());
  stage.turn_theme(Mode::Dark);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.click("theme_dark-copy");
  stage.click("make-copy");
  stage.wait("no sample", |stage| stage.shows("theme-sample"));
  let sample = stage.area("theme-sample");
  let pair = stage.both("sample");
  pair.assert_changed_in(&[sample]);
}
