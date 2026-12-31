use gpui_kit::{
  Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, Styled, Window, div,
};
use pretty_assertions::assert_eq;

use super::*;
use crate::{
  palette::Palette,
  tabs::{Tab, Tabs},
  widget::button,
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
      .font_family(crate::widget::TEXT_FONT)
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
      .child(self.tabs.row("Alerts", tabs, |page| &mut page.tabs, palette, cx))
      .child(button("after", "After", palette))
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
        assert_eq!(list.size.height, px(48.0));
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
