use gpui_kit::{Pixels, Point};
use pretty_assertions::assert_eq;

use super::*;

const NORMAL: &str = "graphs = [[['cpu', 'gpu', 'memory', 'disk'], ['network']], [['latency'], ['load']]]\n";

impl Stage {
  pub(super) fn click_twice(&mut self, edge: &str) {
    let position = self.center(SharedString::from(edge.to_owned()));
    for click_count in [1, 2] {
      self.send(gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
        button: gpui_kit::MouseButton::Left,
        click_count,
        position,
        ..Default::default()
      }));
      self.release(position);
    }
  }

  pub(super) fn focus_edge(&mut self, row: usize) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        let focus = mako.read(cx).sizing.edge_focus(row);
        window.focus(&focus, cx);
      })
      .unwrap();
    self.draw();
  }

  fn height_of(&mut self, graph: &str) -> f32 {
    self
      .find(format!("graph-{graph}"))
      // A row whose text ends at half a pixel gets a whole height with its first change.
      .map(|graph| f32::from(graph.bounds().size.height).round())
      .unwrap()
  }

  /// Holds an edge and moves the pointer down by this much, and says where it is then.
  pub(super) fn hold(&mut self, edge: &str, by: f32) -> Point<Pixels> {
    let start = self.center(SharedString::from(edge.to_owned()));
    self.pointer(start, false, true);
    let end = start + gpui_kit::point(px(0.0), px(by));
    self.pointer(end, true, false);
    end
  }

  /// The height that the file has for the first row.
  fn saved_height(&mut self) -> Option<u32> {
    self.monitor.settings().overview().height(0)
  }
}

pub(super) fn page(width: f32, height: f32, settings: &str) -> Stage {
  let folder = tempfile::tempdir().unwrap();
  std::fs::write(folder.path().join("config.toml"), settings).unwrap();
  Stage::with_folder(folder, size(px(width), px(height)), hosts(), Updates::off())
}

#[test]
fn it_changes_the_height_of_the_whole_row() {
  for mode in [Mode::Dark, Mode::Light] {
    let mut stage = page(1360.0, 1600.0, NORMAL);
    stage.turn_theme(mode);
    let (first, second) = (stage.height_of("CPU"), stage.height_of("Latency"));
    let at = stage.center("height-0-0".into());
    stage.save(&format!("size-rest-{mode:?}"));
    stage.pointer(at, false, false);
    stage.save(&format!("size-over-{mode:?}"));
    let end = stage.hold("height-0-0", 100.0);
    assert_eq!(stage.height_of("CPU"), first + 100.0);
    assert_eq!(stage.height_of("Network"), first + 100.0);
    assert_eq!(stage.height_of("Latency"), second);
    assert_eq!(stage.label("size-chip"), Some(format!("{} px", first + 100.0)));
    assert_eq!(stage.saved_height(), None);
    stage.save(&format!("size-held-{mode:?}"));
    stage.release(end);
    assert_eq!(stage.saved_height(), Some((first + 100.0) as u32));
    assert_eq!(stage.height_of("CPU"), first + 100.0);
    assert!(!stage.shows("size-chip"));
    // The edge of the other box does the same, and moves nothing else.
    let end = stage.hold("height-0-1", -50.0);
    stage.release(end);
    assert_eq!(stage.height_of("CPU"), first + 50.0);
    assert_eq!(stage.height_of("Latency"), second);
  }
}

#[test]
fn it_ends_a_drag_whose_button_came_up_elsewhere() {
  let mut stage = page(1360.0, 1600.0, NORMAL);
  let from = stage.height_of("CPU");
  let end = stage.hold("height-0-0", 60.0);
  stage.pointer(end + gpui_kit::point(px(0.0), px(90.0)), false, false);
  assert_eq!(stage.height_of("CPU"), from + 60.0);
  assert_eq!(stage.saved_height(), Some((from + 60.0) as u32));
}

#[test]
fn it_gives_a_row_its_normal_height_on_a_double_click() {
  let mut stage = page(1360.0, 1600.0, NORMAL);
  let from = stage.height_of("CPU");
  let end = stage.hold("height-0-0", 60.0);
  stage.release(end);
  stage.click_twice("height-0-0");
  assert_eq!((stage.height_of("CPU"), stage.saved_height()), (from, None));
}

#[test]
fn it_gives_each_line_of_a_wrapped_row_one_height() {
  let mut stage = page(560.0, 2400.0, NORMAL);
  assert!(stage.area("graph-Network").top() > stage.area("graph-CPU").bottom());
  let from = stage.height_of("Network");
  let end = stage.hold("height-0-1", 80.0);
  assert_eq!(stage.height_of("CPU"), from + 80.0);
  assert_eq!(stage.height_of("Network"), from + 80.0);
  stage.release(end);
  stage.resize(1360.0, 2400.0);
  assert_eq!(stage.height_of("CPU"), from + 80.0);
}

#[test]
fn it_moves_an_edge_with_the_keyboard_and_saves_once() {
  let mut stage = page(1360.0, 1600.0, &format!("vim_keys = true\n{NORMAL}"));
  stage.focus_edge(0);
  let from = stage.height_of("CPU");
  let path = stage.folder.path().join("config.toml");
  let before = std::fs::read(&path).unwrap();
  let edge = |stage: &mut Stage| stage.find("height-0-1".into()).unwrap();
  assert_eq!(edge(&mut stage).label(), Some("Height of the row with CPU and Network"));
  assert_eq!(edge(&mut stage).value(), Some("normal"));
  stage.press(&["down", "j", "shift-down", "up", "k", "shift-j"]);
  assert_eq!(stage.height_of("CPU"), from + 100.0);
  assert_eq!(
    edge(&mut stage).value(),
    Some(format!("{} pixels", from + 100.0)).as_deref()
  );
  stage.save("size-keys");
  assert_eq!(std::fs::read(&path).unwrap(), before);
  stage.cx.advance_clock(Duration::from_millis(500));
  stage.draw();
  assert_eq!(stage.saved_height(), Some((from + 100.0) as u32));
  stage.press(&["home"]);
  let least = stage.height_of("CPU");
  assert_eq!(
    edge(&mut stage).value(),
    Some(format!("{least} pixels, the least")).as_deref()
  );
  stage.press(&["end"]);
  assert_eq!(edge(&mut stage).value(), Some("1200 pixels, the greatest"));
  // Back to the height from before the first key, also in the file.
  stage.press(&["escape"]);
  assert_eq!((stage.height_of("CPU"), stage.saved_height()), (from, None));
  stage.press(&["down", "enter"]);
  assert_eq!((stage.height_of("CPU"), stage.saved_height()), (from, None));
  // Another edge saves this one at once.
  stage.press(&["down"]);
  stage.focus_edge(1);
  assert!(!stage.shows("size-chip"));
  stage.press(&["down"]);
  assert_eq!(stage.saved_height(), Some((from + 10.0) as u32));
  // So does another page.
  let from = stage.height_of("Latency");
  stage.press(&["?"]);
  assert_eq!(stage.monitor.settings().overview().height(1), Some(from as u32));
}

#[test]
fn it_puts_the_old_height_back_without_saving() {
  let mut stage = page(1360.0, 1600.0, NORMAL);
  let from = stage.height_of("CPU");
  // Escape stays on the page, and what the pointer does later changes nothing.
  let end = stage.hold("height-0-0", 60.0);
  stage.press(&["escape"]);
  assert_eq!(stage.height_of("CPU"), from);
  stage.pointer(end + gpui_kit::point(px(0.0), px(40.0)), true, false);
  stage.release(end);
  assert_eq!((stage.height_of("CPU"), stage.saved_height()), (from, None));
  // Another page.
  let end = stage.hold("height-0-0", 60.0);
  stage.press(&["?"]);
  stage.release(end);
  stage.press(&["m"]);
  assert_eq!((stage.height_of("CPU"), stage.saved_height()), (from, None));
  // A press with no move.
  let end = stage.hold("height-0-0", 0.0);
  stage.release(end);
  assert_eq!((stage.height_of("CPU"), stage.saved_height()), (from, None));
}

#[test]
fn it_reaches_one_edge_for_each_row_with_tab() {
  let mut stage = page(1360.0, 1600.0, NORMAL);
  // Latency and Load are alone in their boxes, and have no tab for the keyboard.
  stage.click("CPU");
  stage.press(&["tab"]);
  let is_on = |stage: &mut Stage, row| {
    let mako = stage.mako.clone();
    stage
      .cx
      .update_window(stage.window, |_, window, cx| {
        mako.read(cx).sizing.edge_focus(row).is_focused(window)
      })
      .unwrap()
  };
  assert!(is_on(&mut stage, 0));
  stage.press(&["tab"]);
  assert!(is_on(&mut stage, 1));
}

#[test]
fn it_resets_a_layout_that_only_has_sizes() {
  for name in ["", "MAKO_GRAPHS", "MAKO_OVERVIEW"] {
    if !name.is_empty() && std::env::var_os("MAKO_TEST_SIZES").is_none_or(|set| set != name) {
      if std::env::var_os("MAKO_TEST_SIZES").is_some() {
        continue;
      }
      let test = std::thread::current().name().unwrap().to_owned();
      let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &test])
        .env("MAKO_TEST_SIZES", name)
        .env(name, "cpu,gpu,memory,disk,network,latency,load")
        .output()
        .unwrap();
      let said = String::from_utf8_lossy(&child.stdout);
      assert!(child.status.success() && said.contains("1 passed"), "{said}");
      continue;
    }
    let is_outside = std::env::var_os("MAKO_TEST_SIZES").is_some();
    let mut stage = page(1360.0, 1600.0, "");
    let path = stage.folder.path().join("config.toml");
    let from = stage.height_of("CPU");
    let end = stage.hold("height-0-0", 60.0);
    stage.release(end);
    assert_eq!(stage.height_of("CPU"), from + 60.0);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert_eq!(saved.contains("graph_sizes"), !is_outside, "{saved}");
    stage.press(&["o"]);
    stage.turn_options(OptionsPage::Graphs);
    stage.save("size-reset");
    stage.click("reset-layout");
    // The choice made outside Mako is back with the next start, and the file says nothing of it.
    let saved = std::fs::read_to_string(&path).unwrap();
    assert_eq!(saved.contains("graph_sizes"), !is_outside, "{saved}");
    assert_eq!(*stage.monitor.settings().overview(), mako_config::Layout::default());
    stage.press(&["m"]);
    assert_eq!(stage.height_of("CPU"), 360.0);
  }
}

#[test]
fn it_says_why_a_size_was_not_saved_and_takes_it_back() {
  let mut stage = page(1360.0, 1600.0, NORMAL);
  let from = stage.height_of("CPU");
  let path = stage.folder.path().join("config.toml");
  std::fs::remove_file(&path).unwrap();
  std::fs::create_dir(&path).unwrap();
  let end = stage.hold("height-0-0", 60.0);
  stage.release(end);
  assert_eq!(stage.height_of("CPU"), from);
  let said = stage.label("size-error").unwrap();
  assert!(
    said.starts_with("The new size was not saved: ") && said.ends_with(" The old size is back."),
    "{said}"
  );
  stage.save("size-not-saved");
  stage.press(&["o"]);
  assert!(stage.shows("size-error"));
  stage.click("close-size-error");
  assert!(!stage.shows("size-error"));
}

#[test]
fn it_stops_at_both_limits() {
  for (width, scale) in [(1360.0, 1.0), (1360.0, 1.5), (560.0, 1.0)] {
    let mut stage = page(width, 1600.0, NORMAL);
    if scale > 1.0 {
      stage.fit_text(WIDE_FONT, scale);
    }
    let end = stage.hold("height-0-0", -900.0);
    let least = stage.height_of("CPU");
    assert_eq!(stage.height_of("Network"), least);
    let charts = [stage.area("chart-CPU"), stage.area("chart-Network")].map(|area| f32::from(area.size.height));
    assert!((120.0..121.0).contains(&charts[0].min(charts[1])), "{charts:?}");
    assert_eq!(stage.label("size-chip"), Some(format!("{least} px · least")));
    stage.save(&format!("size-least-{width}-{scale}"));
    stage.release(end);
    assert_eq!(stage.saved_height(), Some(least as u32));
    let end = stage.hold("height-0-0", 3000.0);
    assert_eq!(stage.height_of("CPU"), 1200.0);
    assert_eq!(stage.label("size-chip").as_deref(), Some("1200 px · greatest"));
    stage.save(&format!("size-greatest-{width}-{scale}"));
    stage.release(end);
    assert_eq!(stage.saved_height(), Some(1200));
  }
}

#[test]
fn it_tells_a_drag_of_an_edge_from_one_of_a_tab() {
  let mut stage = page(1360.0, 1600.0, NORMAL);
  stage.point_at("chart-CPU", 0.5, 0.5);
  assert!(stage.shows("graph-tip"));
  let start = stage.center("height-0-0".into());
  stage.pointer(start, false, true);
  assert!(!stage.shows("graph-tip"));
  // Over the graph above and the tabs below, with no marks and nothing to drop on.
  for to in ["chart-CPU", "Latency"] {
    let to = stage.center(to.into());
    stage.pointer(to, true, false);
    assert!(!stage.shows("graph-tip"));
    assert!(!stage.shows("Above: CPU"));
  }
  stage.release(start);
  let rows = stage.monitor.settings().overview().rows().to_vec();
  assert_eq!(rows[1].len(), 2);
  assert_eq!(rows[0].len(), 2);
  // A tab on its way takes the edges away.
  let start = stage.center("GPU".into());
  stage.pointer(start, false, true);
  stage.pointer(start + gpui_kit::point(px(12.0), px(6.0)), true, false);
  assert!(stage.shows("Above: CPU") && !stage.shows("height-0-0"));
  stage.release(start);
}
