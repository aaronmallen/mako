use pretty_assertions::assert_eq;

use super::{
  host_heights::full,
  panel_sizes::{THREE, page},
  *,
};

const ALONE: &str = "layout = [[['cpu'],['gpu']], [['memory'],['storage']], [['network'],['tasks']]]";
const PANELS: [&str; 8] = ["Cpu", "Gpu", "Memory", "Storage", "Network", "Latency", "Load", "Tasks"];

impl Stage {
  /// The page of nas-01 with the titles off.
  fn without_titles(width: f32, settings: &str, hosts: Vec<HostState>) -> Self {
    let mut stage = page(width, settings, hosts);
    stage.turn_titles("Off");
    stage
  }

  fn turn_titles(&mut self, to: &str) {
    self.press(&["o"]);
    self.turn_options(OptionsPage::Graphs);
    self.click(SharedString::from(format!("Graph titles: {to}")));
    self.open(Screen::Host("nas-01".into()));
  }
}

#[test]
fn it_drags_a_panel_by_its_icon() {
  for place in ["Above", "Left", "Onto", "Right", "Below"] {
    let mut stage = Stage::without_titles(1360.0, ALONE, hosts());
    stage.drag("handle-Storage", &format!("{place}: Cpu"), "");
    let rows = stage.saved_layout().unwrap().rows().to_vec();
    let storage = rows
      .iter()
      .flatten()
      .find(|tabs| tabs.contains(&mako_config::Panel::Storage));
    assert_eq!(storage.unwrap().len(), if place == "Onto" { 2 } else { 1 }, "{place}");
    let from = rows.iter().find(|row| row.contains(&vec![mako_config::Panel::Memory]));
    assert_eq!(from.unwrap().len(), 1, "{place}");
    // A box with tabs has one of them as its handle.
    assert_eq!(stage.shows("handle-Storage"), place != "Onto");
    assert_eq!(stage.shows("tab-Storage"), place == "Onto");
  }
  // The controls beside an icon start no drag.
  let mut stage = Stage::without_titles(1360.0, ALONE, hosts());
  for control in ["CPU graph: Total", "next-interface", "List: Apps"] {
    let start = stage.center(control.into());
    stage.pointer(start, false, true);
    stage.pointer(start + gpui_kit::point(px(12.0), px(6.0)), true, false);
    assert!(!stage.shows("Above: Memory"), "{control}");
    stage.release(start);
  }
}

#[test]
fn it_gives_a_panel_its_icon_when_its_last_neighbor_leaves() {
  let mut stage = Stage::without_titles(1360.0, THREE, hosts());
  assert!(stage.shows("tab-Network") && !stage.shows("handle-Network"));
  stage.drag("tab-Gpu", "Above: Cpu", "");
  assert!(!stage.shows("tab-Network"));
  assert_eq!(stage.label("handle-Network").as_deref(), Some("Network"));
}

#[test]
fn it_keeps_only_the_icon_of_each_panel() {
  for mode in [Mode::Dark, Mode::Light] {
    for (kind, hosts) in [("full", full()), ("plain", hosts())] {
      let mut stage = page(1360.0, ALONE, hosts);
      stage.resize(1360.0, 3600.0);
      stage.turn_theme(mode);
      let before = PANELS.map(|panel| stage.area(&format!("handle-{panel}")).size);
      stage.mako.update(&mut stage.cx, |mako, _| mako.paused = true);
      stage.turn_titles("Off");
      let names = ["CPU", "GPU", "Memory", "Pools", "Network", "Latency", "Load", "Apps"];
      for (panel, name) in PANELS.into_iter().zip(names) {
        let handle = stage.area(&format!("handle-{panel}"));
        assert_eq!(handle.size, size(px(44.0), px(44.0)), "{panel}");
        assert_eq!(stage.label(&format!("handle-{panel}")).as_deref(), Some(name));
        let area = stage.area(&format!("panel-{panel}"));
        assert!(
          area.contains(&handle.origin) && area.contains(&handle.bottom_right()),
          "{panel}"
        );
      }
      assert!(stage.shows("next-interface"));
      stage.save(&format!("icons-{kind}-{mode:?}"));
      let at = stage.center("handle-Memory".into());
      stage.pointer(at, false, false);
      stage.cx.advance_clock(Duration::from_secs(1));
      stage.draw();
      stage.save(&format!("icons-tip-{mode:?}"));
      stage.turn_titles("On");
      assert_eq!(PANELS.map(|panel| stage.area(&format!("handle-{panel}")).size), before);
    }
  }
}

#[test]
fn it_names_a_panel_with_nothing_to_show() {
  let mut few = hosts();
  let snapshot = few[0].snapshot().clone().unwrap();
  let snapshot = snapshot
    .with_interfaces(Vec::new())
    .with_disk_read(None)
    .with_disk_write(None);
  few[0] = host("nas-01", SourceType::TrueNas, Gem::Blue, 38.0, &snapshot);
  let mut stage = Stage::without_titles(1360.0, ALONE, few);
  for (panel, name) in [("Gpu", "GPU"), ("Storage", "Pools"), ("Network", "Network")] {
    assert_eq!(stage.label(&format!("handle-{panel}")).as_deref(), Some(name));
  }
  stage.save("icons-nothing");
}

#[test]
fn it_wraps_beside_the_icons() {
  for (width, scale) in [(480.0, 1.0), (1360.0, 1.5)] {
    let mut stage = Stage::without_titles(width, ALONE, full());
    if scale > 1.0 {
      stage.fit_text(WIDE_FONT, scale);
    }
    for (panel, parts) in [
      ("Cpu", &["CPU graph: Busiest core", "chart-Cpu"][..]),
      ("Network", &["next-interface", "chart-Network"]),
      ("Tasks", &["List: Containers"]),
    ] {
      let area = stage.area(&format!("panel-{panel}"));
      for part in parts {
        let part = stage.area(part);
        assert!(
          part.left() >= area.left() && part.right() <= area.right(),
          "{panel}: {part:?} in {area:?}"
        );
      }
    }
    stage.resize(width, 5200.0);
    stage.save(&format!("icons-{width}-{scale}"));
  }
}
