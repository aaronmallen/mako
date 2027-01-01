use pretty_assertions::assert_eq;

use super::{
  graph_widths::are_near,
  host_heights::full,
  panel_sizes::{THREE, page},
  *,
};

const SHARED: &str = "layout = [[['cpu'],['memory'],['storage']], [['network'],['gpu']], [['tasks']]]\nsizes = [{ row = [['cpu'],['memory'],['storage']], shares = [0.5, 0.25, 0.25] }]";
/// What three panels in a row have to share.
const ROOM: f32 = 1312.0 - 48.0;

impl Stage {
  fn panel_widths<const N: usize>(&mut self, panels: [&str; N]) -> [f32; N] {
    panels.map(|panel| self.area(&format!("panel-{panel}")).size.width.into())
  }

  fn panel_shares(&self) -> Option<Vec<f32>> {
    self.saved_layout().and_then(|layout| layout.shares(0))
  }
}

#[test]
fn it_ends_a_drag_when_the_edge_goes_away() {
  for way in ["narrow", "offline", "escape", "docs"] {
    let mut stage = page(1360.0, THREE, hosts());
    let end = stage.hold_side("width-0-0", 50.0);
    assert!(stage.shows("size-chip"));
    match way {
      "docs" => stage.press(&["d"]),
      "escape" => stage.press(&["escape"]),
      "narrow" => stage.resize(1000.0, 2400.0),
      _ => stage.change_host(0, &docs::offline()),
    }
    assert!(!stage.shows("size-chip"), "{way}");
    stage.release(end);
    assert_eq!(stage.panel_shares(), None, "{way}");
  }
  // The keyboard goes to the height of the row.
  let mut stage = page(1360.0, THREE, hosts());
  stage.focus_width(0, 0);
  stage.resize(1000.0, 2400.0);
  stage.draw();
  assert!(stage.has_height_focus(0));
}

#[test]
fn it_gives_the_room_of_a_hidden_panel_to_the_others() {
  let mut stage = page(1360.0, SHARED, hosts());
  let all = ["Cpu", "Memory", "Storage"];
  let [half, quarter] = [ROOM / 2.0, ROOM / 4.0];
  // A quarter of the row is under the least, and CPU gives way for both.
  assert!(quarter < 320.0);
  let wide = [half - 2.0 * (320.0 - quarter), 320.0, 320.0];
  assert!(are_near(stage.panel_widths(all), wide));
  let saved = stage.panel_shares();
  stage.press(&["3"]);
  let room = ROOM + 24.0;
  let two = stage.panel_widths(["Cpu", "Storage"]);
  assert!(are_near(two, [room * 2.0 / 3.0, room / 3.0]), "{two:?}");
  assert_eq!(stage.panel_shares(), saved);
  stage.save("panel-width-hidden");
  stage.press(&["3"]);
  assert!(are_near(stage.panel_widths(all), wide));
  // The hidden one keeps its quarter while a person makes the others equally wide.
  stage.press(&["3"]);
  stage.click_twice("width-0-0");
  stage.press(&["3"]);
  let shares = stage.panel_shares().unwrap();
  let expected = [0.375, 0.25, 0.375];
  assert!(
    shares
      .iter()
      .zip(expected)
      .all(|(share, other)| (share - other).abs() < 0.001),
    "{shares:?}"
  );
  let rest = (ROOM - 320.0) / 2.0;
  assert!(are_near(stage.panel_widths(all), [rest, 320.0, rest]));
}

#[test]
fn it_keeps_each_panel_wide_enough() {
  for (pair, scale) in [
    ([["cpu", "gpu"], ["Cpu", "Gpu"]], 1.0),
    ([["memory", "storage"], ["Memory", "Storage"]], 1.0),
    ([["network", "tasks"], ["Network", "Tasks"]], 1.0),
    ([["cpu", "memory"], ["Cpu", "Memory"]], 1.15),
    ([["network", "storage"], ["Network", "Storage"]], 1.15),
    ([["gpu", "tasks"], ["Gpu", "Tasks"]], 1.15),
  ] {
    let [names, panels] = pair;
    let mut stage = page(
      1360.0,
      &format!("layout = [[['{}'],['{}']]]", names[0], names[1]),
      full(),
    );
    if scale > 1.0 {
      stage.fit_text(crate::widget::PIXEL_FONT, false, scale);
    }
    let least = 320.0 * stage.read(|mako| mako.width_scale());
    for (by, narrow) in [(-1200.0, 0), (1200.0, 1)] {
      let end = stage.hold_side("width-0-0", by);
      let widths = stage.panel_widths(panels);
      assert!((widths[narrow] - least).abs() < 1.0, "{panels:?}: {widths:?} {least}");
      assert!(stage.label("size-chip").unwrap().ends_with(" · least"));
      let heights = panels.map(|panel| stage.panel_height(panel));
      assert_eq!(heights[0], heights[1], "{panels:?}");
      stage.save(&format!("panel-narrow-{}-{scale}", panels[narrow]));
      stage.release(end);
    }
  }
}

#[test]
fn it_keeps_the_shares_of_a_narrower_window() {
  let mut stage = page(1360.0, "layout = [[['cpu'],['tasks']]]", hosts());
  let end = stage.hold_side("width-0-0", -300.0);
  stage.release(end);
  let (wide, saved) = (stage.panel_widths(["Cpu", "Tasks"]), stage.panel_shares());
  assert!(wide[0] < wide[1]);
  stage.resize(960.0, 2400.0);
  let narrow = stage.panel_widths(["Cpu", "Tasks"]);
  assert!(are_near(narrow, [320.0, 960.0 - 48.0 - 24.0 - 320.0]), "{narrow:?}");
  stage.resize(800.0, 2400.0);
  assert_eq!(stage.panel_widths(["Cpu", "Tasks"]), [752.0, 752.0]);
  assert!(!stage.shows("width-0-0"));
  stage.resize(1360.0, 2400.0);
  assert_eq!(
    (stage.panel_widths(["Cpu", "Tasks"]), stage.panel_shares()),
    (wide, saved)
  );
}

#[test]
fn it_moves_a_width_with_the_keyboard() {
  let mut stage = page(1360.0, THREE, hosts());
  let all = ["Cpu", "Memory", "Storage"];
  let even = stage.panel_widths(all);
  stage.focus_edge(0);
  stage.press(&["right"]);
  assert!(stage.has_width_focus(0, 1));
  stage.press(&["shift-right", "left"]);
  let moved = stage.panel_widths(all);
  assert!(are_near(moved, [even[0], even[1] + 40.0, even[2] - 40.0]), "{moved:?}");
  let edge = stage.find("width-0-1".into()).unwrap();
  assert_eq!(edge.label(), Some("Width of Memory and Pools"));
  assert_eq!(edge.value(), Some("Memory 36 percent, Pools 30 percent"));
  assert_eq!(stage.panel_shares(), None);
  stage.cx.advance_clock(Duration::from_millis(500));
  stage.draw();
  assert!(stage.panel_shares().is_some());
  stage.press(&["escape"]);
  assert_eq!((stage.panel_widths(all), stage.panel_shares()), (even, None));
}

#[test]
fn it_moves_no_panel_on_the_first_resize() {
  let mut stage = page(1360.0, "", hosts());
  let others = ["Memory", "Storage", "Network", "Tasks"];
  let before = others.map(|panel| stage.area(&format!("panel-{panel}")));
  let end = stage.hold_side("width-0-0", 90.0);
  stage.release(end);
  let after = others.map(|panel| stage.area(&format!("panel-{panel}")));
  assert_eq!(
    before.map(|area| (area.left(), area.size)),
    after.map(|area| (area.left(), area.size))
  );
  let widths = stage.panel_widths(["Cpu", "Gpu"]);
  assert!(are_near(widths, [734.0, 554.0]), "{widths:?}");
  assert_eq!(stage.monitor.settings().hosts()[1].layout(), &None);
  // Even again, it is a host that nobody arranged.
  stage.click_twice("width-0-0");
  assert_eq!(stage.saved_layout(), None);
}

#[test]
fn it_moves_room_between_two_panels() {
  for mode in [Mode::Dark, Mode::Light] {
    let mut stage = page(
      1360.0,
      "layout = [[['cpu'],['tasks'],['network']], [['memory'],['storage']]]",
      full(),
    );
    stage.turn_theme(mode);
    let all = ["Cpu", "Tasks", "Network", "Memory"];
    let [cpu, tasks, network, memory] = stage.panel_widths(all);
    let over = stage.center("width-0-0".into());
    stage.pointer(over, false, false);
    stage.save(&format!("panel-width-over-{mode:?}"));
    let end = stage.hold_side("width-0-0", 90.0);
    let held = stage.panel_widths(all);
    assert!(are_near(held, [cpu + 90.0, tasks - 90.0, network, memory]), "{held:?}");
    let heights = ["Cpu", "Tasks", "Network"].map(|panel| stage.panel_height(panel));
    assert_eq!(heights, [heights[0]; 3]);
    stage.save(&format!("panel-width-held-{mode:?}"));
    stage.release(end);
    assert_eq!(stage.panel_widths(all), held);
  }
}

#[test]
fn it_shares_the_row_evenly_again_after_a_move() {
  let mut stage = page(1360.0, SHARED, hosts());
  assert!(stage.panel_shares().is_some());
  stage.drag("handle-Storage", "Above: Network", "");
  assert_eq!(stage.panel_shares(), None);
  let [cpu, memory] = stage.panel_widths(["Cpu", "Memory"]);
  assert_eq!(cpu, memory);
}
