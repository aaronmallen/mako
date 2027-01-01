use gpui_kit::{
  Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, Styled, Window, div,
};
use mako_config::Panel;
use mako_model::Metric;
use pretty_assertions::assert_eq;

use super::{drawn_names::was_drawn, *};
use crate::{
  palette::Palette,
  ui::{
    button,
    tabs::{Tab, Tabs},
  },
};

const ALL: [u8; 5] = [0, 1, 2, 3, 4];
const NAMES: [&str; 5] = ["Open now", "Rules", "Destinations", "Hosts", "Watcher"];

/// A made-up page with a button on each side of its tabs.
struct Page {
  focus: FocusHandle,
  palette: Palette,
  tabs: Tabs<u8>,
}

impl Render for Page {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let palette = &self.palette;
    let mut tabs: Vec<_> = ALL.map(|id| Tab::new(id, NAMES[usize::from(id)])).into();
    tabs[0].count = Some(0);
    tabs[1].count = Some(12);
    tabs[1].is_unsaved = true;
    tabs[2].count = Some(5);
    tabs[2].look = Some("needs a look");
    tabs[3].is_unsaved = true;
    tabs[3].look = Some("needs a look");
    div()
      .bg(palette.ground)
      .flex()
      .flex_col()
      .font_family(TEXT_FONT)
      .gap(px(12.0))
      .on_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
        if page.tabs.press(&event.keystroke.key, &ALL, window) {
          cx.notify();
        }
      }))
      .p(px(20.0))
      .size_full()
      .track_focus(&self.focus)
      .child(button("before", "Before", palette))
      .child(self.tabs.row(
        "Alerts",
        tabs,
        |page, tab, window, cx| page.tabs.show(tab, window, cx),
        palette,
        cx,
      ))
      .child(button("after", "After", palette))
  }
}

/// A page with a box of three tabs: what it shows when each of them is open, and the tabs by their ID.
struct Boxes {
  focus: [FocusHandle; 3],
  /// A tab of another box.
  other: &'static str,
  parts: [&'static str; 3],
  stage: Stage,
  tabs: [&'static str; 3],
}

impl Boxes {
  /// The page of a host and Overview, each with names on its tabs and with icons alone.
  fn all() -> impl Iterator<Item = Self> {
    [true, false].into_iter().flat_map(|has_titles| {
      let mut both = Self::both();
      for boxes in &mut both {
        boxes.stage.turn_graph_titles(has_titles);
      }
      both
    })
  }

  /// The page of a host, and Overview.
  fn both() -> [Self; 2] {
    let config = "overview = [[['cpu', 'gpu', 'memory']], [['disk', 'network', 'latency', 'load']]]\n\
      [[hosts]]\nname = 'nas-01'\nsource = 'ssh'\naddress = '127.0.0.1:1'\n\
      layout = [[['cpu', 'gpu', 'memory'], ['storage', 'network', 'tasks']]]\n";
    let mut host = Stage::with_themes(config, &[], hosts());
    host.open(Screen::Host("nas-01".into()));
    let mut overview = Stage::with_themes(config, &[], hosts());
    [
      Self {
        focus: host
          .read(|mako| [Panel::Cpu, Panel::Gpu, Panel::Memory].map(|panel| mako.host_screen.panel_focus(panel))),
        other: "tab-Network",
        parts: ["panel-Cpu", "panel-Gpu", "panel-Memory"],
        stage: host,
        tabs: ["tab-Cpu", "tab-Gpu", "tab-Memory"],
      },
      Self {
        focus: overview
          .read(|mako| [Metric::Cpu, Metric::Gpu, Metric::Memory].map(|metric| mako.overview.metric_focus(metric))),
        other: "Network",
        parts: ["chart-CPU", "chart-GPU", "chart-Memory"],
        stage: overview,
        tabs: ["CPU", "GPU", "Memory"],
      },
    ]
  }

  /// Which of the tabs has the keyboard.
  fn held(&mut self) -> Option<usize> {
    let focus = &self.focus;
    let held = |_, window: &mut Window, _: &mut gpui_kit::App| focus.iter().position(|tab| tab.is_focused(window));
    self.stage.cx.update_window(self.stage.window, held).unwrap()
  }

  /// Which of the tabs is open, when the others are not, and whether it has the keyboard.
  fn open(&mut self) -> (usize, bool) {
    let shown = self.parts.map(|part| self.stage.shows(part));
    let at = shown.iter().position(|is_shown| *is_shown).unwrap();
    assert_eq!(shown, std::array::from_fn(|other| other == at));
    let tabs = self.tabs.map(|tab| self.stage.find(tab.into()).unwrap());
    for (other, tab) in tabs.iter().enumerate() {
      assert_eq!((tab.role(), tab.selected()), (Some(Role::Tab), Some(other == at)));
    }
    (at, self.held() == Some(at))
  }
}

struct Shown {
  cx: HeadlessAppContext,
  page: Entity<Page>,
  window: AnyWindowHandle,
}

impl Shown {
  fn new(width: f32, palette: Palette) -> Self {
    let mut cx = HeadlessAppContext::with_platform(
      current_platform(cfg!(not(windows))).text_system(),
      Arc::new(NoAssets),
      current_headless_renderer,
    );
    cx.update(crate::prepare);
    let options = WindowOptions {
      focus: false,
      show: false,
      window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds {
        origin: gpui_kit::Point::default(),
        size: size(px(width), px(260.0)),
      })),
      ..WindowOptions::default()
    };
    let opening = cx.update(|cx| {
      gpui_kit::open_window(options, cx, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.new(|cx| Page {
          focus,
          palette,
          tabs: Tabs::new(0, cx),
        })
      })
    });
    cx.run_until_parked();
    let (window, page) = cx.foreground_executor().block_on(opening).unwrap();
    let mut shown = Self {
      cx,
      page,
      window,
    };
    shown.draw();
    shown
  }

  fn chosen(&mut self) -> u8 {
    let page = self.page.clone();
    self.cx.update(|cx| page.read(cx).tabs.chosen())
  }

  fn draw(&mut self) {
    self.cx.run_until_parked();
    let draw = |_, window: &mut Window, cx: &mut gpui_kit::App| window.render_frame(cx);
    self.cx.update_window(self.window, draw).unwrap();
  }

  fn find(&mut self, id: &str) -> ElementSnapshot {
    let id = SharedString::from(id.to_owned());
    self
      .cx
      .update_window(self.window, |_, window, _| window.find(id))
      .unwrap()
  }

  /// The chosen tab, when it has the keyboard.
  fn held(&mut self) -> Option<u8> {
    let chosen = self.chosen();
    (self.tab(chosen).focused() == Some(true)).then_some(chosen)
  }

  fn press(&mut self, key: &str) {
    let press = |_, window: &mut Window, cx: &mut gpui_kit::App| window.press(key, cx);
    self.cx.update_window(self.window, press).unwrap();
    self.draw();
  }

  fn save(&mut self, name: &str) {
    if let Some(folder) = std::env::var_os("MAKO_SCREENSHOTS") {
      let image = self.cx.capture_screenshot(self.window).unwrap();
      image.save(PathBuf::from(folder).join(format!("{name}.png"))).unwrap();
    }
  }

  fn tab(&mut self, id: u8) -> ElementSnapshot {
    self.find(&format!("Alerts-tab-{}", NAMES[usize::from(id)]))
  }
}

impl Stage {
  /// Checks that these tabs take more than one line, and that none is cut.
  fn assert_wraps(&mut self, list: &str, tabs: &[String]) {
    let list = self.area(list);
    let tabs: Vec<_> = tabs.iter().map(|tab| self.area(tab)).collect();
    assert!(tabs[0].top() < tabs[tabs.len() - 1].top(), "{tabs:?}");
    for tab in tabs {
      assert!(
        tab.left() >= list.left() && tab.right() <= list.right() && tab.bottom() <= list.bottom(),
        "{tab:?} is cut by {list:?}"
      );
    }
  }
}

#[test]
fn it_gives_the_keyboard_one_stop_in_each_box() {
  for mut boxes in Boxes::all() {
    boxes.stage.click(boxes.tabs[1]);
    assert_eq!(boxes.open(), (1, true));
    boxes.stage.press(&["tab"]);
    assert_eq!(boxes.held(), None);
    boxes.stage.press(&["shift-tab"]);
    assert_eq!(boxes.open(), (1, true));
  }
}

#[test]
#[cfg(not(windows))] // Windows cannot draw an image in a test.
fn it_marks_where_a_dragged_tab_lands() {
  for mut boxes in Boxes::all() {
    let accent = boxes.stage.read(|mako| {
      let accent = mako.palette.accent;
      [accent.r, accent.g, accent.b].map(|part| (part * 255.0).round() as u8)
    });
    let start = boxes.stage.center(boxes.tabs[0].into());
    // The box that a panel comes from is faint, so the tab goes to another.
    let onto = boxes.stage.area(boxes.other);
    boxes.stage.pointer(start, false, true);
    boxes
      .stage
      .pointer(start + gpui_kit::point(px(12.0), px(6.0)), true, false);
    for is_after in [false, true] {
      // The pointer is low in the tab, so that what it carries does not cover the top of the edge.
      let side = if is_after { 0.75 } else { 0.25 };
      let at = gpui_kit::point(onto.left() + onto.size.width * side, onto.bottom() - px(6.0));
      for _ in 0..2 {
        boxes.stage.pointer(at, true, false);
      }
      let scale = boxes
        .stage
        .cx
        .update_window(boxes.stage.window, |_, window, _| window.scale_factor())
        .unwrap();
      boxes.stage.save(&format!("tabs-landing-{}-{is_after}", boxes.tabs[0]));
      let image = boxes.stage.cx.capture_screenshot(boxes.stage.window).unwrap();
      let is_marked = |x: gpui_kit::Pixels| {
        // The edge of the tab is 2 pixels wide, and the mark stands inside it.
        let (x, y) = (f32::from(x) * scale, f32::from(onto.top() + px(10.0)) * scale);
        image.get_pixel(x as u32, y as u32).0[..3] == accent
      };
      assert_eq!(
        [is_marked(onto.left() + px(4.0)), is_marked(onto.right() - px(4.0))],
        [!is_after, is_after],
        "{}",
        boxes.tabs[0]
      );
    }
    boxes.stage.release(gpui_kit::point(px(2.0), px(2.0)));
  }
}

#[test]
fn it_makes_a_tab_an_icon_without_its_name() {
  for (at, mut boxes) in Boxes::both().into_iter().enumerate() {
    let list = if at == 0 { "panel-Cpu" } else { "tabs-CPU" };
    let areas = |boxes: &mut Boxes| boxes.tabs.map(|tab| boxes.stage.area(tab));
    let before = areas(&mut boxes);
    boxes.stage.turn_graph_titles(false);
    for scale in [1.0, 1.5, 0.85] {
      boxes.stage.scale_text(scale);
      let (list, tabs) = (boxes.stage.area(list), areas(&mut boxes));
      let grown = scale.max(1.0);
      for (index, tab) in tabs.iter().enumerate() {
        assert_eq!(tab.size, size(px(56.0 * grown), px(50.0 * grown)), "{scale}");
        let left = list.left() + px(8.0) + px(56.0 * grown + 4.0) * index as f32;
        assert!((tab.left() - left).abs() < px(1.0), "{tab:?} {left:?}");
        assert_eq!(tab.top(), tabs[0].top());
      }
    }
    boxes.stage.scale_text(1.0);
    assert_eq!(areas(&mut boxes)[0].size.height, before[0].size.height);
    // The tip and a screen reader have the name.
    assert_eq!(boxes.stage.label(boxes.tabs[2]).as_deref(), Some("Memory"));
    let tip = "Memory. Drag to move it";
    was_drawn(tip);
    boxes.stage.draw();
    assert!(!was_drawn(tip));
    let over = boxes.stage.center(boxes.tabs[2].into());
    boxes.stage.pointer(over, false, false);
    boxes.stage.cx.advance_clock(Duration::from_secs(1));
    boxes.stage.draw();
    boxes.stage.save(&format!("tabs-icons-tip-{}", boxes.tabs[0]));
    assert!(was_drawn(tip));
    boxes.stage.pointer(gpui_kit::point(px(2.0), px(2.0)), false, false);
    boxes.stage.turn_graph_titles(true);
    assert_eq!(areas(&mut boxes), before);
  }
}

#[test]
fn it_opens_a_tab_with_a_click() {
  let mut shown = Shown::new(900.0, Palette::dark());
  let window = shown.window;
  let click = |_, window: &mut Window, cx: &mut gpui_kit::App| window.click("Alerts-tab-Hosts", cx);
  shown.cx.update_window(window, click).unwrap();
  shown.draw();
  assert_eq!((shown.chosen(), shown.held()), (3, Some(3)));
}

#[test]
fn it_says_each_tab_with_its_count_and_mark() {
  let mut shown = Shown::new(900.0, Palette::dark());
  let list = shown.find("Alerts-tabs");
  assert_eq!((list.role(), list.label()), (Some(Role::TabList), Some("Alerts")));
  let said = ALL.map(|id| {
    let tab = shown.tab(id);
    assert_eq!((tab.role(), tab.selected()), (Some(Role::Tab), Some(id == 0)));
    tab.label().unwrap().to_owned()
  });
  assert_eq!(
    said,
    [
      "Open now, 0",
      "Rules, 12, not saved yet",
      "Destinations, 5, needs a look",
      "Hosts, not saved yet",
      "Watcher",
    ]
  );
}

#[test]
fn it_turns_through_the_tabs_of_a_box_with_the_keyboard() {
  for mut boxes in Boxes::all() {
    assert_eq!(boxes.open(), (0, false));
    boxes.stage.click(boxes.tabs[0]);
    for (key, to) in [
      ("left", 2),
      ("right", 0),
      ("right", 1),
      ("end", 2),
      ("home", 0),
      ("enter", 0),
    ] {
      boxes.stage.press(&[key]);
      assert_eq!(boxes.open(), (to, true), "{key}");
    }
  }
}

#[test]
fn it_turns_through_the_tabs_with_the_keyboard() {
  let mut shown = Shown::new(900.0, Palette::light());
  // The keys do nothing until the row has the keyboard.
  shown.press("right");
  assert_eq!((shown.chosen(), shown.held()), (0, None));
  shown.press("tab");
  assert_eq!(shown.held(), None);
  shown.press("tab");
  assert_eq!(shown.held(), Some(0));
  for (key, to) in [
    ("left", 4),
    ("right", 0),
    ("right", 1),
    ("end", 4),
    ("left", 3),
    ("home", 0),
    ("up", 0),
  ] {
    shown.press(key);
    assert_eq!((shown.chosen(), shown.held()), (to, Some(to)), "{key}");
  }
  shown.press("right");
  shown.press("tab");
  assert_eq!(shown.held(), None);
  shown.press("shift-tab");
  assert_eq!(shown.held(), Some(1));
  for key in ["enter", "space"] {
    shown.press(key);
    assert_eq!((shown.chosen(), shown.held()), (1, Some(1)), "{key}");
  }
}

#[test]
fn it_wraps_graphs_and_docs_in_a_narrow_window() {
  let mut stage = Stage::with_one_box(400.0, 1400.0, hosts());
  stage.scale_text(1.5);
  let graphs = ["CPU", "GPU", "Memory", "Disk", "Network", "Latency", "Load"].map(str::to_owned);
  let docs = ["Notes and facts", "Software", "Change log"].map(|name| format!("Docs of this host-tab-{name}"));
  for mode in [Mode::Dark, Mode::Light] {
    stage.turn_theme(mode);
    stage.open(Screen::Overview);
    stage.assert_wraps("tabs-CPU", &graphs);
    stage.save(&format!("tabs-graphs-{mode:?}"));
    stage.open(Screen::Host("nas-01".into()));
    if !stage.read(|mako| mako.docs.is_open()) {
      stage.press(&["d"]);
    }
    stage.assert_wraps("Docs of this host-tabs", &docs);
    stage.save(&format!("tabs-docs-{mode:?}"));
  }
}

#[test]
fn it_wraps_icons_in_a_narrow_window() {
  let all = Panel::ALL.map(|panel| format!("{panel:?}").to_lowercase());
  let layout = format!("layout = [[{all:?}]]");
  let panels = Panel::ALL.map(|panel| format!("tab-{panel:?}"));
  let graphs = ["CPU", "GPU", "Memory", "Disk", "Network", "Latency", "Load"].map(str::to_owned);
  let mut overview = Stage::with_one_box(400.0, 1400.0, hosts());
  let mut host = super::panel_sizes::page(400.0, &layout, hosts());
  for mode in [Mode::Dark, Mode::Light] {
    for (stage, list, tabs, name) in [
      (&mut overview, "tabs-CPU", &graphs[..], "overview"),
      (&mut host, "panel-Cpu", &panels[..], "host"),
    ] {
      stage.turn_theme(mode);
      stage.turn_graph_titles(false);
      stage.scale_text(1.5);
      stage.assert_wraps(list, tabs);
      stage.save(&format!("tabs-icons-narrow-{name}-{mode:?}"));
    }
  }
}

#[test]
fn it_wraps_onto_a_second_row() {
  for (name, palette) in [("dark", Palette::dark()), ("light", Palette::light())] {
    for (width, rows) in [(900.0, 1), (560.0, 2)] {
      let mut shown = Shown::new(width, palette);
      let list = shown.find("Alerts-tabs").bounds();
      let tabs = ALL.map(|id| shown.tab(id).bounds());
      let mut tops: Vec<_> = tabs.iter().map(|tab| tab.top()).collect();
      tops.dedup();
      assert_eq!(tops.len(), rows, "{name} {width}: {tabs:?}");
      for tab in tabs {
        assert!(
          tab.left() >= list.left() && tab.right() <= list.right() && tab.bottom() <= list.bottom(),
          "{tab:?} is cut by {list:?}"
        );
      }
      if rows == 1 {
        assert_eq!(list.size.height, px(52.0));
      }
      shown.save(&format!("tabs-{name}-{width}"));
      for _ in 0..2 {
        shown.press("tab");
      }
      shown.press("right");
      shown.press("right");
      shown.save(&format!("tabs-{name}-{width}-keyboard"));
    }
  }
}
