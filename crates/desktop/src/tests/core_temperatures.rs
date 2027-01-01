//! The temperature of each core on the page of a host.

use mako_config::Temperature;
use pretty_assertions::assert_eq;

use super::{drawn_names::was_drawn, panel_sizes::page, *};

const ALONE: &str = "layout = [[['cpu'],['gpu']], [['memory'],['storage']], [['network'],['tasks']]]";
const TIP: &str = "This host reports a temperature for each core. This is the highest";

impl Stage {
  fn change_unit(&mut self, unit: Temperature) {
    let mako = self.mako.clone();
    let change = |_, window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
      mako.update(cx, |mako, cx| {
        mako.change_settings(|settings| settings.with_temperature(unit), window, cx);
      });
    };
    self.cx.update_window(self.window, change).unwrap();
    self.draw();
  }

  /// What a screen reader says for a core.
  fn core(&mut self, core: usize) -> String {
    let find = |_, window: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
      let core = window.find(gpui_kit::ElementId::from(("core", core)));
      core.label().unwrap().to_owned()
    };
    self.cx.update_window(self.window, find).unwrap()
  }
}

/// These readings for the first cores of a host, and one for its whole CPU. Each other core has 50 °C.
fn hosts_at(whole: f64, count: usize, first: &[Option<f64>]) -> Vec<HostState> {
  let mut hosts = hosts();
  let snapshot = hosts[0].snapshot().clone().unwrap();
  let rest = std::iter::repeat_n(Some(50.0), count - first.len());
  let snapshot = snapshot
    .with_core_count(count)
    .with_cores((0..count).map(|core| core as f64).collect())
    .with_temperatures(Some(whole), first.iter().copied().chain(rest).collect());
  hosts[0] = host("nas-01", SourceType::TrueNas, Gem::Blue, 38.0, &snapshot);
  hosts
}

#[test]
fn it_keeps_many_cores_in_line() {
  let readings = [Some(84.4), None, Some(84.5), Some(85.0), Some(101.0)];
  let mut stage = page(1360.0, ALONE, hosts_at(60.0, 96, &readings));
  for (width, scale, font, unit, columns) in [
    (1360.0, 1.0, TEXT_FONT, Temperature::Celsius, 3),
    (1000.0, 1.0, TEXT_FONT, Temperature::Fahrenheit, 2),
    (560.0, 1.0, TEXT_FONT, Temperature::Kelvin, 2),
    (560.0, 1.5, TEXT_FONT, Temperature::Fahrenheit, 1),
    (1360.0, 1.5, WIDE_FONT, Temperature::Fahrenheit, 4),
  ] {
    let name = format!("{width} {scale} {font}");
    stage.turn_theme(if width == 1000.0 { Mode::Light } else { Mode::Dark });
    stage.resize(width, 7200.0);
    stage.fit_text(font, scale);
    stage.change_unit(unit);
    let least = 168.0 * stage.read(|mako| mako.width_scale());
    let panel = stage.area("panel-Cpu");
    let cores: Vec<_> = (0..96).map(|core| stage.numbered("core", core)).collect();
    let places: Vec<_> = (0..96).map(|core| stage.numbered("core-temperature", core)).collect();
    for (core, place) in cores.iter().zip(&places) {
      assert!(f32::from(core.size.width) >= least - 0.5, "{name}: {core:?}");
      assert!(core.left() > panel.left() && core.right() < panel.right(), "{name}");
      assert!(place.left() > core.left() && place.right() < core.right(), "{name}");
      assert_eq!(core.size.height, cores[0].size.height, "{name}");
    }
    // The second core has no reading.
    assert!(
      places.iter().all(|place| place.size.width == places[0].size.width),
      "{name}: {places:?}"
    );
    let first = cores.iter().filter(|core| core.top() == cores[0].top()).count();
    assert_eq!(first, columns, "{name}");
    let (title, head) = (stage.area("handle-Cpu"), stage.area("cpu-temperature"));
    assert!(title.right() <= head.left() && head.right() < panel.right(), "{name}");
    assert!(head.bottom() <= stage.area("chart-Cpu").top(), "{name}");
    stage.save(&format!("core-temperatures-{width}-{scale}-{unit:?}"));
  }
}

#[test]
fn it_looks_as_before_with_one_temperature() {
  let mut stage = page(1360.0, ALONE, hosts());
  assert_eq!(stage.core(4), "Graph core 4");
  assert!(!stage.shows("cpu-temperature"));
  stage.save("core-temperatures-none");
}

#[test]
fn it_names_the_hottest_core() {
  let readings = [Some(61.0), None, Some(63.0)];
  let mut stage = page(1360.0, ALONE, hosts_at(60.0, 16, &readings));
  assert_eq!(stage.label("cpu-temperature").unwrap(), "hottest c2 63°C");
  let over = stage.center("cpu-temperature".into());
  was_drawn(TIP);
  stage.pointer(over, false, false);
  stage.cx.advance_clock(Duration::from_secs(1));
  stage.draw();
  stage.save("core-temperatures-tip");
  assert!(was_drawn(TIP));
  let mut stage = page(1360.0, ALONE, hosts_at(70.0, 16, &readings));
  assert_eq!(stage.label("cpu-temperature").unwrap(), "70°C");
  stage.save("core-temperatures-whole");
}

#[test]
fn it_says_the_temperature_of_a_core() {
  let mut stage = page(1360.0, ALONE, hosts_at(60.0, 16, &[Some(61.0), None]));
  assert_eq!(
    [0, 1].map(|core| stage.core(core)),
    ["Graph core 0, 61°C", "Graph core 1"]
  );
  for (core, words) in [
    (
      0_usize,
      "Graph shows core c0, now at 61°C. Click it again to go back to the total",
    ),
    (1, "Graph shows core c1. Click it again to go back to the total"),
  ] {
    was_drawn(words);
    stage.click(("core", core));
    stage.save(&format!("core-temperatures-chosen-{core}"));
    assert!(was_drawn(words), "{words}");
  }
  stage.change_unit(Temperature::Fahrenheit);
  assert_eq!(stage.core(0), "Graph core 0, 142°F");
  assert_eq!(stage.label("cpu-temperature").unwrap(), "hottest c0 142°F");
}
