use pretty_assertions::assert_eq;

use super::*;

const TWO: &str = "graphs = [[['cpu', 'gpu', 'memory', 'disk'], ['network']], [['latency'], ['load']]]\n";
const THREE: &str = "graphs = [[['cpu'], ['memory', 'disk'], ['network']], [['latency', 'gpu', 'load']]]\n";

impl Stage {
  /// Holds the edge after a box and moves the pointer right by this much, and says where it is then.
  pub(super) fn hold_side(&mut self, edge: &str, by: f32) -> gpui_kit::Point<gpui_kit::Pixels> {
    let start = self.center(SharedString::from(edge.to_owned()));
    self.pointer(start, false, true);
    let end = start + gpui_kit::point(px(by), px(0.0));
    self.pointer(end, true, false);
    end
  }

  pub(super) fn focus_width(&mut self, row: usize, place: usize) {
    self.with_focus(
      |mako| mako.sizing.width_focus(row, place),
      |focus, window, cx| window.focus(&focus, cx),
    );
    self.draw();
  }

  pub(super) fn has_height_focus(&mut self, row: usize) -> bool {
    self.with_focus(
      |mako| mako.sizing.edge_focus(row),
      |focus, window, _| focus.is_focused(window),
    )
  }

  pub(super) fn has_width_focus(&mut self, row: usize, place: usize) -> bool {
    self.with_focus(
      |mako| mako.sizing.width_focus(row, place),
      |focus, window, _| focus.is_focused(window),
    )
  }

  fn saved_shares(&mut self) -> Option<Vec<f32>> {
    self.monitor.settings().overview().shares(0)
  }

  fn with_focus<T>(
    &mut self,
    of: impl FnOnce(&Mako) -> gpui_kit::FocusHandle,
    act: impl FnOnce(gpui_kit::FocusHandle, &mut gpui_kit::Window, &mut gpui_kit::App) -> T,
  ) -> T {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        let focus = of(mako.read(cx));
        act(focus, window, cx)
      })
      .unwrap()
  }

  fn widths<const N: usize>(&mut self, graphs: [&str; N]) -> [f32; N] {
    graphs.map(|graph| self.area(&format!("graph-{graph}")).size.width.into())
  }
}

/// Whether these are the same but for the rounding of a share and a pixel.
pub(super) fn are_near<const N: usize>(left: [f32; N], right: [f32; N]) -> bool {
  left.iter().zip(right).all(|(left, right)| (left - right).abs() < 1.0)
}

#[test]
fn it_ends_a_drag_when_the_row_wraps() {
  let mut stage = super::graph_sizes::page(1360.0, 1600.0, TWO);
  let end = stage.hold_side("width-0-0", 100.0);
  stage.resize(600.0, 1600.0);
  assert!(!stage.shows("width-0-0") && !stage.shows("size-chip"));
  stage.pointer(end, true, false);
  stage.release(end);
  assert_eq!(stage.saved_shares(), None);
  // The keyboard goes to the height of the row.
  stage.resize(1360.0, 1600.0);
  stage.focus_width(0, 0);
  stage.resize(600.0, 1600.0);
  stage.draw();
  assert!(stage.has_height_focus(0));
}

#[test]
fn it_keeps_each_graph_wide_enough() {
  for (rows, names, scale) in [
    (TWO, ["CPU", "Network", "Latency"], 1.0),
    (TWO, ["CPU", "Network", "Latency"], 1.5),
  ] {
    let mut stage = super::graph_sizes::page(1360.0, 1600.0, rows);
    if scale > 1.0 {
      stage.fit_text(WIDE_FONT, scale);
    }
    let least = 280.0 * stage.read(|mako| mako.width_scale());
    for (by, narrow, name) in [(-900.0, 0, "CPU"), (900.0, 1, "Network")] {
      let end = stage.hold_side("width-0-0", by);
      let widths = stage.widths([names[0], names[1]]);
      assert!((widths[narrow] - least).abs() < 1.0, "{widths:?} {least}");
      let chip = stage.label("size-chip").unwrap();
      assert!(chip.ends_with(" · least"), "{chip}");
      let value = stage.find("width-0-0".into()).unwrap().value().unwrap().to_owned();
      assert!(value.ends_with(&format!(", {name} is as narrow as it gets")), "{value}");
      stage.save(&format!("width-least-{name}-{scale}"));
      stage.release(end);
    }
  }
}

#[test]
fn it_keeps_the_shares_of_a_narrower_window() {
  let mut stage = super::graph_sizes::page(1360.0, 1600.0, TWO);
  let end = stage.hold_side("width-0-0", -300.0);
  stage.release(end);
  let (wide, saved) = (stage.widths(["CPU", "Network"]), stage.saved_shares());
  // Still side by side, with no graph under the least.
  stage.resize(800.0, 1600.0);
  let narrow = stage.widths(["CPU", "Network"]);
  assert!(are_near(narrow, [280.0, 800.0 - 48.0 - 24.0 - 280.0]), "{narrow:?}");
  assert_eq!(stage.saved_shares(), saved);
  stage.save("width-narrower");
  // Under each other, each as wide as the page.
  stage.resize(600.0, 1600.0);
  assert_eq!(stage.widths(["CPU", "Network"]), [552.0, 552.0]);
  assert!(!stage.shows("width-0-0"));
  stage.resize(1360.0, 1600.0);
  assert_eq!(stage.widths(["CPU", "Network"]), wide);
  assert_eq!(stage.saved_shares(), saved);
}

#[test]
fn it_moves_a_width_with_the_keyboard() {
  let mut stage = super::graph_sizes::page(1360.0, 1600.0, &format!("vim_keys = true\n{THREE}"));
  let all = ["CPU", "Memory", "Network"];
  let even = stage.widths(all);
  // From the height of the row to the first width and back, then to the last one.
  stage.focus_edge(0);
  stage.press(&["left"]);
  assert!(stage.has_width_focus(0, 0));
  stage.press(&["j", "l"]);
  assert!(stage.has_width_focus(0, 1));
  stage.press(&["right", "shift-l", "h"]);
  let moved = stage.widths(all);
  assert!(are_near(moved, [even[0], even[1] + 50.0, even[2] - 50.0]), "{moved:?}");
  let edge = stage.find("width-0-1".into()).unwrap();
  assert_eq!(edge.label(), Some("Width of Memory and Network"));
  assert_eq!(edge.value(), Some("Memory 37 percent, Network 29 percent"));
  stage.save("width-keys");
  assert_eq!(stage.saved_shares(), None);
  stage.cx.advance_clock(Duration::from_millis(500));
  stage.draw();
  assert!(stage.saved_shares().is_some());
  stage.press(&["home"]);
  let [_, memory, _] = stage.widths(all);
  assert!((memory - 280.0).abs() < 1.0, "{memory}");
  stage.press(&["escape"]);
  assert_eq!((stage.widths(all), stage.saved_shares()), (even, None));
  stage.press(&["right", "enter"]);
  assert_eq!((stage.widths(all), stage.saved_shares()), (even, None));
}

#[test]
fn it_moves_room_between_two_graphs() {
  for mode in [Mode::Dark, Mode::Light] {
    let mut stage = super::graph_sizes::page(1360.0, 1600.0, THREE);
    stage.turn_theme(mode);
    let all = ["CPU", "Memory", "Network", "Latency"];
    let [cpu, memory, network, other] = stage.widths(all);
    let over = stage.center("width-0-0".into());
    stage.pointer(over, false, false);
    stage.save(&format!("width-over-{mode:?}"));
    let end = stage.hold_side("width-0-0", 90.0);
    let held = stage.widths(all);
    assert!(are_near(held, [cpu + 90.0, memory - 90.0, network, other]), "{held:?}");
    // One height for the row, and the chart already has its new width.
    let heights = ["CPU", "Memory", "Network"].map(|graph| stage.area(&format!("graph-{graph}")).size.height);
    assert!(heights.iter().all(|height| *height == heights[0]), "{heights:?}");
    assert_eq!(stage.label("size-chip").as_deref(), Some("40% · 26%"));
    assert_eq!(stage.saved_shares(), None);
    stage.save(&format!("width-held-{mode:?}"));
    stage.release(end);
    assert_eq!(stage.widths(all), held);
    assert!(stage.saved_shares().is_some());
    // A double click shares what the two have, and leaves the third as it is.
    let end = stage.hold_side("width-0-1", 50.0);
    stage.release(end);
    let [_, memory, network, _] = stage.widths(all);
    stage.click_twice("width-0-0");
    let half = (cpu + 90.0 + memory) / 2.0;
    let now = stage.widths(all);
    assert!(are_near(now, [half, half, network, other]), "{now:?}");
  }
}

#[test]
fn it_puts_the_old_widths_back() {
  let mut stage = super::graph_sizes::page(1360.0, 1600.0, TWO);
  let even = stage.widths(["CPU", "Network"]);
  let end = stage.hold_side("width-0-0", 70.0);
  stage.press(&["escape"]);
  stage.release(end);
  assert_eq!((stage.widths(["CPU", "Network"]), stage.saved_shares()), (even, None));
  // A save that fails.
  let path = stage.folder.path().join("config.toml");
  std::fs::remove_file(&path).unwrap();
  std::fs::create_dir(&path).unwrap();
  let end = stage.hold_side("width-0-0", 70.0);
  stage.release(end);
  assert!(stage.shows("size-error"));
  assert_eq!(stage.widths(["CPU", "Network"]), even);
  std::fs::remove_dir(&path).unwrap();
  std::fs::write(&path, TWO).unwrap();
  // The reset in Options.
  let end = stage.hold_side("width-0-0", 70.0);
  stage.release(end);
  assert!(stage.saved_shares().is_some());
  stage.press(&["o"]);
  stage.turn_options(OptionsPage::Graphs);
  stage.click("reset-layout");
  assert_eq!(*stage.monitor.settings().overview(), mako_config::Layout::default());
}

#[test]
fn it_shares_the_row_evenly_again_after_a_move() {
  let mut stage = super::graph_sizes::page(1360.0, 1600.0, THREE);
  let end = stage.hold_side("width-0-0", 90.0);
  stage.release(end);
  stage.drag("Network", "Below: CPU", "");
  let [cpu, memory] = stage.widths(["CPU", "Memory"]);
  assert_eq!(cpu, memory);
  assert_eq!(stage.saved_shares(), None);
}
