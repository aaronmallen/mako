//! Which names of graphs and panels Mako draws. gpui keeps no list of the text in a window, so `Recorder` stands between
//! Mako and the fonts and writes down each line that somebody lays out.

use std::{borrow::Cow, cell::RefCell};

use gpui_kit::{
  Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla, LineLayout, MissingGlyphSink, Pixels,
  PlatformTextSystem, RenderGlyphParams, Size, TextRenderingMode,
};
use mako_config::Panel;
use mako_model::Metric;

use super::{panel_sizes::page, *};
use crate::screens::overview::name;

thread_local! { static LINES: RefCell<Vec<Line>> = RefCell::default(); }

/// A text, with its font and size.
type Line = (String, FontId, Pixels);

pub(super) struct Recorder(pub(super) Arc<dyn PlatformTextSystem>);

impl PlatformTextSystem for Recorder {
  fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> gpui_kit::Result<()> {
    self.0.add_fonts(fonts)
  }

  fn advance(&self, font: FontId, glyph: GlyphId) -> gpui_kit::Result<Size<f32>> {
    self.0.advance(font, glyph)
  }

  fn all_font_names(&self) -> Vec<String> {
    self.0.all_font_names()
  }

  fn font_id(&self, font: &Font) -> gpui_kit::Result<FontId> {
    self.0.font_id(font)
  }

  fn font_metrics(&self, font: FontId) -> FontMetrics {
    self.0.font_metrics(font)
  }

  fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
    self.0.glyph_dilation_for_color(color)
  }

  fn glyph_for_char(&self, font: FontId, letter: char) -> Option<GlyphId> {
    self.0.glyph_for_char(font, letter)
  }

  fn glyph_raster_bounds(&self, glyph: &RenderGlyphParams) -> gpui_kit::Result<Bounds<DevicePixels>> {
    self.0.glyph_raster_bounds(glyph)
  }

  fn layout_line(&self, text: &str, size: Pixels, runs: &[FontRun]) -> LineLayout {
    if let Some(run) = runs.first() {
      LINES.with_borrow_mut(|lines| lines.push((text.to_owned(), run.font_id, size)));
    }
    self.0.layout_line(text, size, runs)
  }

  fn prewarm_fonts(&self, fonts: &[FontId]) {
    self.0.prewarm_fonts(fonts);
  }

  fn rasterize_glyph(
    &self,
    glyph: &RenderGlyphParams,
    bounds: Bounds<DevicePixels>,
  ) -> gpui_kit::Result<(Size<DevicePixels>, Vec<u8>)> {
    self.0.rasterize_glyph(glyph, bounds)
  }

  fn recommended_rendering_mode(&self, font: FontId, size: Pixels) -> TextRenderingMode {
    self.0.recommended_rendering_mode(font, size)
  }

  fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
    self.0.set_missing_glyph_sink(sink);
  }

  fn typographic_bounds(&self, font: FontId, glyph: GlyphId) -> gpui_kit::Result<Bounds<f32>> {
    self.0.typographic_bounds(font, glyph)
  }
}

impl Stage {
  /// Turns "Graph titles" on or off, and stays on the page.
  pub(super) fn turn_graph_titles(&mut self, is_on: bool) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.update(cx, |mako, cx| {
          mako.change_settings(|settings| settings.with_graph_titles(is_on), window, cx)
        });
      })
      .unwrap();
    self.draw();
  }

  /// Holds a tab over another box.
  fn carry(&mut self, tab: &str, onto: &str) {
    let start = self.center(tab.to_owned().into());
    self.pointer(start, false, true);
    self.pointer(start + gpui_kit::point(px(12.0), px(6.0)), true, false);
    let end = self.center(onto.to_owned().into());
    for _ in 0..2 {
      self.pointer(end, true, false);
    }
  }

  /// Every line of text on the page now, once for each font and size.
  fn lines(&mut self) -> Vec<Line> {
    // gpui lays out no line that the last two frames had. In another size, each line is new.
    self.scale_text(1.25);
    self.draw();
    LINES.take();
    self.scale_text(1.0);
    LINES.take()
  }

  /// The names among the lines of the page, but for those that it has anyway.
  fn names(&mut self, names: &[String], own: &[Line]) -> Vec<String> {
    let lines = self.lines();
    let found = lines
      .iter()
      .filter(|line| names.contains(&line.0) && !own.contains(line));
    let mut found: Vec<_> = found.map(|line| line.0.clone()).collect();
    found.sort();
    found.dedup();
    found
  }
}

/// Whether Mako drew this text since the last look.
pub(super) fn was_drawn(text: &str) -> bool {
  LINES.take().iter().any(|line| line.0 == text)
}

fn config(panel: Panel) -> String {
  format!("{panel:?}").to_lowercase()
}

/// The hosts, with nas-01 as one that has all there is to show, or as one with processes and little else. Neither has the
/// choice between apps and containers, which says "Apps" too.
fn kinds() -> [Vec<HostState>; 2] {
  let desk = hosts()[1].snapshot().clone().unwrap();
  let apps = hosts()[0].snapshot().clone().unwrap().with_containers(None);
  let few = desk.clone().with_gpus(Vec::new()).with_interfaces(Vec::new());
  [apps.with_gpus(desk.gpus().clone()), few.with_load(None)].map(|snapshot| {
    let mut hosts = hosts();
    hosts[0] = host("nas-01", SourceType::TrueNas, Gem::Blue, 38.0, &snapshot);
    hosts
  })
}

/// Opens the page of nas-01 with these rows and panels.
fn open(has_titles: bool, rows: &str, panels: &[Panel], hosts: Vec<HostState>) -> Stage {
  let panels: Vec<_> = panels.iter().map(|panel| config(*panel)).collect();
  let mut stage = page(1360.0, &format!("layout = {rows}\npanels = {panels:?}"), hosts);
  stage.turn_graph_titles(has_titles);
  stage
}

#[test]
fn it_draws_no_name_of_a_graph_with_titles_off() {
  let names = Metric::ALL.map(|metric| name(metric).to_owned());
  let all = Metric::ALL.map(|metric| format!("{metric:?}").to_lowercase());
  let alone: Vec<_> = all.iter().map(|metric| [[metric]]).collect();
  for has_titles in [false, true] {
    let expected = if has_titles { sorted(&names) } else { Vec::new() };
    let open = |rows: String, hosts: Vec<HostState>| {
      let config = format!("graph_titles = {has_titles}\ngraphs = {rows}\n");
      Stage::with_themes(&config, &[], hosts)
    };
    let mut stage = open(format!("{alone:?}"), hosts());
    // The longer name that a screen reader hears, such as "CPU usage".
    let titles = Metric::ALL.map(|metric| {
      let label = stage.label(&format!("graph-{}", name(metric))).unwrap();
      label.split_once(". ").unwrap().0.to_owned()
    });
    let wanted = [&names[..], &titles].concat();
    // The table of hosts has such names in its head, which all look like "Cores" there.
    let lines = stage.lines();
    let cores = lines.iter().find(|line| line.0 == "Cores").unwrap();
    let table: Vec<_> = lines
      .iter()
      .filter(|line| (line.1, line.2) == (cores.1, cores.2))
      .cloned()
      .collect();
    assert_eq!(stage.names(&wanted, &table), expected, "alone, titles: {has_titles}");
    // With no host there is no table, so nothing else on the page has such a name.
    let mut stage = open(format!("{alone:?}"), Vec::new());
    assert_eq!(stage.names(&wanted, &[]), expected, "alone, titles: {has_titles}");
    let mut stage = open(format!("[[{all:?}]]"), Vec::new());
    for front in &names {
      stage.click(SharedString::from(front.clone()));
      assert!(stage.find(format!("chart-{front}")).is_some());
      for name in &names {
        assert_eq!(stage.label(name).as_ref(), Some(name));
      }
      assert_eq!(
        stage.names(&wanted, &[]),
        expected,
        "{front} in front, titles: {has_titles}"
      );
    }
    // What the pointer carries has its name, and nothing else has.
    let mut stage = open(format!("[[{:?}], [{:?}]]", &all[..3], &all[3..]), Vec::new());
    stage.carry(&names[1], &names[4]);
    let expected = if has_titles { expected } else { vec![names[1].clone()] };
    assert_eq!(stage.names(&wanted, &[]), expected, "a drag");
  }
}

#[test]
fn it_draws_no_name_in_the_places_of_a_drag_with_titles_off() {
  const WORDS: [&str; 6] = ["Above", "As a tab", "Below", "Onto", "Right after", "Right before"];

  let layout = "layout = [[['cpu'], ['memory']], [['storage']]]\npanels = ['cpu', 'memory', 'storage']";
  for has_titles in [false, true] {
    let overview = Stage::with_themes(
      "graphs = [[['cpu'], ['memory']], [['disk', 'gpu', 'network', 'latency', 'load']]]\n",
      &[],
      hosts(),
    );
    for (mut stage, moving, onto, place, full, short) in [
      (
        overview,
        "Disk",
        "graph-CPU",
        "Onto: CPU",
        "Onto CPU, as a tab",
        "As a tab",
      ),
      (
        page(1360.0, layout, hosts()),
        "handle-Storage",
        "panel-Cpu",
        "Onto: Cpu",
        "Onto CPU, as a tab",
        "As a tab",
      ),
      (
        page(560.0, layout, hosts()),
        "handle-Storage",
        "panel-Cpu",
        "Above: Cpu",
        "Above CPU and Memory",
        "Above the row",
      ),
      (
        page(560.0, layout, hosts()),
        "handle-Storage",
        "panel-Cpu",
        "Left: Cpu",
        "Right before CPU. To its left in a wide window",
        "Right before it. To its left in a wide window",
      ),
    ] {
      stage.turn_graph_titles(has_titles);
      stage.carry(moving, onto);
      // A screen reader hears the name.
      assert_eq!(stage.label(place).as_deref(), Some(full));
      let lines = stage.lines();
      let words: Vec<_> = lines
        .iter()
        .map(|line| line.0.as_str())
        .filter(|line| WORDS.iter().any(|word| line.starts_with(word)))
        .collect();
      assert!(words.contains(&if has_titles { full } else { short }), "{words:?}");
      let is_named = words
        .iter()
        .any(|line| ["CPU", "Memory"].iter().any(|name| line.contains(name)));
      assert_eq!(is_named, has_titles, "{words:?}");
      stage.save(&format!("places-{has_titles}-{}", place.replace(": ", "-")));
    }
  }
}

#[test]
fn it_draws_no_name_of_a_panel_with_titles_off() {
  for has_titles in [false, true] {
    for hosts in kinds() {
      let mut names = Vec::new();
      // What each panel draws beside its name, such as "CPU" over a column of the list.
      let mut own = Vec::new();
      for panel in Panel::ALL {
        let rows = format!("[[[{:?}]]]", config(panel));
        let mut stage = open(has_titles, &rows, &[panel], hosts.clone());
        let name = stage.label(&format!("panel-{panel:?}")).unwrap();
        let lines = stage.lines();
        let is_drawn = lines.iter().any(|line| line.0 == name);
        assert_eq!(is_drawn, has_titles, "{panel:?} alone");
        own.push(lines.into_iter().filter(|line| line.0 != name).collect::<Vec<_>>());
        names.push(name);
      }
      let all = Panel::ALL.map(config);
      let mut stage = open(has_titles, &format!("[[{all:?}]]"), &Panel::ALL, hosts.clone());
      for (index, front) in Panel::ALL.into_iter().enumerate() {
        stage.click(SharedString::from(format!("tab-{front:?}")));
        assert!(stage.find(format!("panel-{front:?}")).is_some());
        for (panel, name) in Panel::ALL.into_iter().zip(&names) {
          assert_eq!(stage.label(&format!("tab-{panel:?}")).as_ref(), Some(name));
        }
        let drawn = stage.names(&names, &own[index]);
        let expected = if has_titles { sorted(&names) } else { Vec::new() };
        assert_eq!(drawn, expected, "{front:?} in front");
      }
      // What the pointer carries has its name, and nothing else has.
      let rows = format!("[[{:?}], [{:?}]]", &all[..3], &all[3..]);
      let mut stage = open(has_titles, &rows, &Panel::ALL, hosts.clone());
      let [moving, onto] = [Panel::ALL[1], Panel::ALL[4]];
      stage.carry(&format!("tab-{moving:?}"), &format!("tab-{onto:?}"));
      let own = [&own[0][..], &own[3]].concat();
      let expected = if has_titles {
        sorted(&names)
      } else {
        vec![names[1].clone()]
      };
      assert_eq!(stage.names(&names, &own), expected, "a drag");
    }
  }
}

fn sorted(names: &[String]) -> Vec<String> {
  let mut names = names.to_vec();
  names.sort();
  names
}
