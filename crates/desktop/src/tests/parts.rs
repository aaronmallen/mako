//! The parts of the design system in each of their states, in dark, in light and with a theme from a file.

use gpui_kit::{
  ClickEvent, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Rgba, Role, Stateful,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, div, prelude::FluentBuilder,
};
use mako_config::Theme;
use pretty_assertions::assert_eq;

use super::*;
use crate::{
  palette::Palette,
  ui::{self, Kind},
  widget::scaled,
};

/// What can be pressed, apart from the two groups of choices.
const PRESSED: [&str; 8] = ["plain", "main", "sure", "marked", "gem", "round", "link", "box-ticked"];

/// A made-up page with one of each part.
struct Page {
  clicked: Vec<&'static str>,
  focus: FocusHandle,
  /// The keyboard on each part, which a test can ask for only where it is given.
  held: HashMap<&'static str, FocusHandle>,
  palette: Palette,
  scale: f32,
}

impl Render for Page {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    window.set_rem_size(px(16.0 * self.scale));
    let palette = &self.palette;
    let pressed = |id: &'static str, part: Stateful<gpui_kit::Div>| {
      part
        .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
          page.clicked.push(id);
          cx.notify();
        }))
        .test_support()
        .when_some(self.held.get(id), |part, focus| part.track_focus(focus))
    };
    let group = |id: &'static str, names: [&'static str; 3], is_off: bool| {
      let choices = names.map(|name| pressed(name, ui::choice(name, name, name == names[0], palette)));
      ui::choices(choices, is_off, palette).id(id).test_support()
    };
    let row = || div().flex().gap(ui::gap::ROW).items_center();
    div()
      .bg(palette.panel)
      .flex()
      .flex_col()
      .font_family(TEXT_FONT)
      .gap(ui::gap::ROW)
      .items_start()
      .p(px(20.0))
      .size_full()
      .text_color(palette.text)
      .track_focus(&self.focus)
      .child(
        row()
          .child(pressed("plain", ui::button("plain", "Plain", palette).child("Plain")))
          .child(pressed("main", ui::main_button("main", "Main", palette).child("Main")))
          .child(pressed(
            "sure",
            ui::button_of(Kind::Sure, "sure", "Sure", palette).child("Sure"),
          ))
          .child(pressed(
            "marked",
            ui::marked(ui::button("marked", "Marked", palette), palette).child("Marked"),
          ))
          .child(pressed(
            "gem",
            ui::gem_button("gem", "Gem", palette.accent, true, palette),
          ))
          .child(pressed("round", ui::round_button("round", "Round", palette).child("+"))),
      )
      .child(
        row()
          .child(pressed(
            "off",
            ui::off(ui::button("off", "Off", palette).child("Off"), palette),
          ))
          .child(pressed(
            "off-main",
            ui::off(ui::main_button("off-main", "Off", palette).child("Off"), palette),
          ))
          .child(pressed("link", ui::link("link", "A link", palette)))
          .child(pressed("words", ui::text_link("words", "Words that lead", palette)))
          .child(
            ui::badge("SSH", (palette.warn, palette.warn))
              .id("badge")
              .test_support(),
          )
          .child(ui::count("12", palette).id("count").test_support()),
      )
      .child(
        row()
          .child(pressed("box", ui::check_box("box", "Box", false, palette).child("Box")))
          .child(pressed(
            "box-ticked",
            ui::check_box("box-ticked", "Ticked", true, palette).child("Ticked"),
          ))
          .child(pressed(
            "box-off",
            ui::off(ui::check_box("box-off", "Off", true, palette).child("Off"), palette),
          )),
      )
      .child(pressed(
        "opens",
        ui::row::opens("opens", "A row that opens something", palette).child("A row that opens something"),
      ))
      .child(group("group", ["One", "Two", "Three"], false))
      .child(group("group-off", ["Uno", "Dos", "Tres"], true))
      .child(
        div()
          .w(scaled(150.0))
          .child(group("group-narrow", ["First", "Second", "Third"], false)),
      )
      .when(self.scale > 1.0, |page| page.gap(px(8.0)))
  }
}

struct Shown {
  cx: HeadlessAppContext,
  page: Entity<Page>,
  window: AnyWindowHandle,
}

impl Shown {
  fn new(palette: Palette, scale: f32) -> Self {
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
        size: size(px(1100.0), px(720.0)),
      })),
      ..WindowOptions::default()
    };
    let opening = cx.update(|cx| {
      gpui_kit::open_window(options, cx, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.new(|cx| Page {
          clicked: Vec::new(),
          focus,
          held: PRESSED
            .into_iter()
            .chain(["words", "opens", "One", "Two"])
            .map(|id| (id, cx.focus_handle().tab_index(0).tab_stop(true)))
            .collect(),
          palette,
          scale,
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
    // The first frame sets the size of text for the next one.
    shown.draw();
    shown.draw();
    shown
  }

  fn bounds(&mut self, id: &'static str) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    self.find(id).bounds()
  }

  fn click(&mut self, id: &'static str) -> Vec<&'static str> {
    let click = |_, window: &mut Window, cx: &mut gpui_kit::App| window.click(id, cx);
    self.cx.update_window(self.window, click).unwrap();
    self.draw();
    let page = self.page.clone();
    self
      .cx
      .update(|cx| page.update(cx, |page, _| std::mem::take(&mut page.clicked)))
  }

  fn draw(&mut self) {
    self.cx.run_until_parked();
    let draw = |_, window: &mut Window, cx: &mut gpui_kit::App| window.render_frame(cx);
    self.cx.update_window(self.window, draw).unwrap();
  }

  fn find(&mut self, id: &'static str) -> ElementSnapshot {
    self
      .cx
      .update_window(self.window, |_, window, _| window.find(id))
      .unwrap()
  }

  /// Puts the keyboard on a part.
  fn hold(&mut self, id: &'static str) {
    for _ in 0..40 {
      let press = |_, window: &mut Window, cx: &mut gpui_kit::App| window.press("tab", cx);
      self.cx.update_window(self.window, press).unwrap();
      self.draw();
      if self.find(id).focused() == Some(true) {
        return;
      }
    }
    panic!("the keyboard never came to {id}");
  }

  fn point_at(&mut self, position: gpui_kit::Point<gpui_kit::Pixels>) {
    let event = gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
      position,
      ..Default::default()
    });
    let send = |_, window: &mut Window, cx: &mut gpui_kit::App| {
      window.dispatch_event(event, cx);
    };
    self.cx.update_window(self.window, send).unwrap();
    self.draw();
  }

  fn save(&mut self, name: &str) {
    if let Some(folder) = std::env::var_os("MAKO_SCREENSHOTS") {
      let image = self.cx.capture_screenshot(self.window).unwrap();
      image.save(PathBuf::from(folder).join(format!("{name}.png"))).unwrap();
    }
  }
}

#[cfg(not(windows))] // Windows cannot draw an image in a test.
impl Shown {
  /// The color on the edge of a part, in the middle of its top.
  fn edge(&mut self, id: &'static str) -> [u8; 3] {
    let bounds = self.bounds(id);
    self.pixel(bounds.center().x, bounds.top() + px(1.0))
  }

  /// The color inside a part, left of its words.
  fn fill(&mut self, id: &'static str) -> [u8; 3] {
    let bounds = self.bounds(id);
    self.pixel(bounds.left() + px(8.0), bounds.center().y)
  }

  fn pixel(&mut self, x: gpui_kit::Pixels, y: gpui_kit::Pixels) -> [u8; 3] {
    let scale = self
      .cx
      .update_window(self.window, |_, window, _| window.scale_factor())
      .unwrap();
    let image = self.cx.capture_screenshot(self.window).unwrap();
    let [red, green, blue, _] = image
      .get_pixel((f32::from(x) * scale) as u32, (f32::from(y) * scale) as u32)
      .0;
    [red, green, blue]
  }
}

/// Whether these are the same but for the rounding of a mix.
#[cfg(not(windows))]
#[track_caller]
fn assert_near(shown: [u8; 3], expected: Rgba, what: &str) {
  let expected = bytes(expected);
  let is_near = shown.iter().zip(expected).all(|(one, other)| one.abs_diff(other) <= 3);
  assert!(is_near, "{what}: {shown:?} is not {expected:?}");
}

fn bytes(color: Rgba) -> [u8; 3] {
  [color.r, color.g, color.b].map(|part| (part * 255.0).round() as u8)
}

fn from_file() -> Palette {
  let theme = b"theme[main_bg]=\"#2e3440\"\ntheme[main_fg]=\"#eceff4\"\ntheme[hi_fg]=\"#88c0d0\"\n";
  Palette::from_theme(&Theme::parse(theme).unwrap(), true)
}

fn palettes() -> [(&'static str, Palette); 3] {
  [
    ("dark", Palette::dark()),
    ("light", Palette::light()),
    ("file", from_file()),
  ]
}

/// The color of `soft` on another.
fn soft_on(palette: &Palette, behind: Rgba) -> Rgba {
  crate::palette::mix(behind, palette.text, 0.1)
}

#[test]
#[cfg(not(windows))]
fn it_fills_each_part_by_its_state() {
  for (name, palette) in palettes() {
    let mut shown = Shown::new(palette, 1.0);
    shown.save(&format!("parts-{name}"));
    let soft = soft_on(&palette, palette.panel);
    for (id, fill, edge) in [
      ("plain", soft, soft),
      ("main", palette.accent, palette.accent),
      ("sure", palette.warn, palette.warn),
      ("marked", palette.wash, palette.accent),
      ("gem", palette.wash, palette.accent),
      ("round", soft, soft),
      ("link", palette.panel, palette.panel),
      ("One", palette.accent, palette.accent),
      ("Two", soft, soft),
      ("count", palette.wash, palette.wash),
    ] {
      if !matches!(id, "link" | "count") {
        assert_near(shown.fill(id), fill, &format!("{name}, the fill of {id}"));
      }
      assert_near(shown.edge(id), edge, &format!("{name}, the edge of {id}"));
    }
  }
}

#[test]
fn it_grows_with_the_text_and_never_gets_lower_than_44_pixels() {
  for (scale, height) in [(0.85, 44.0), (1.0, 44.0), (1.5, 66.0)] {
    let mut shown = Shown::new(Palette::dark(), scale);
    for id in ["plain", "main", "round", "link", "off", "One", "Uno"] {
      assert_eq!(shown.bounds(id).size.height, px(height), "{id} at {scale}");
    }
    assert_eq!(shown.bounds("round").size.width, px(height));
    assert_eq!(shown.bounds("group").size.height, px(height + 8.0));
  }
}

#[test]
#[cfg(not(windows))]
fn it_has_round_corners() {
  for (name, palette) in palettes() {
    let mut shown = Shown::new(palette, 1.0);
    for id in ["plain", "main", "marked", "round", "group", "opens"] {
      let bounds = shown.bounds(id);
      shown.point_at(bounds.center());
      let corner = shown.pixel(bounds.left() + px(2.0), bounds.top() + px(2.0));
      assert_near(corner, palette.panel, &format!("{name}, the corner of {id}"));
    }
  }
}

#[test]
fn it_leaves_the_keyboard_where_it_was_after_a_click() {
  let mut shown = Shown::new(Palette::dark(), 1.0);
  for id in PRESSED.into_iter().chain(["Two"]) {
    assert_eq!(shown.click(id), [id]);
    assert_eq!(shown.find(id).focused(), Some(false), "{id}");
  }
}

#[test]
#[cfg(not(windows))]
fn it_looks_off_and_takes_no_pointer() {
  for (name, palette) in palettes() {
    let mut shown = Shown::new(palette, 1.0);
    for (on, off) in [("plain", "off"), ("main", "off-main"), ("One", "Uno")] {
      assert_ne!(shown.fill(on), shown.fill(off), "{name}, {off}");
    }
    for id in ["off", "off-main", "box-off", "Uno", "Dos"] {
      let bounds = shown.bounds(id);
      let before = shown.fill(id);
      for spot in [bounds.center(), bounds.origin + gpui_kit::point(px(20.0), px(1.0))] {
        shown.point_at(spot);
        assert_eq!(shown.fill(id), before, "{name}, {id}");
      }
      assert_eq!(shown.click(id), [""; 0], "{name}, {id}");
    }
  }
}

#[test]
fn it_says_what_each_part_is() {
  let mut shown = Shown::new(Palette::dark(), 1.0);
  for (id, role, label, is_on) in [
    ("plain", Role::Button, "Plain", None),
    ("One", Role::Button, "One", Some(true)),
    ("Two", Role::Button, "Two", Some(false)),
    ("link", Role::Button, "A link", None),
    ("words", Role::Link, "Words that lead", None),
    ("opens", Role::Button, "A row that opens something", None),
    ("box", Role::CheckBox, "Box", Some(false)),
    ("box-ticked", Role::CheckBox, "Ticked", Some(true)),
  ] {
    let part = shown.find(id);
    assert_eq!(
      (part.role(), part.label(), part.checked()),
      (Some(role), Some(label), is_on)
    );
  }
}

#[test]
#[cfg(not(windows))]
fn it_shows_the_keyboard_with_a_ring_that_moves_nothing() {
  for (name, palette) in palettes() {
    let mut shown = Shown::new(palette, 1.0);
    for id in PRESSED.into_iter().chain(["words", "opens", "One", "Two"]) {
      let before = shown.bounds(id);
      assert_ne!(shown.edge(id), bytes(palette.strong), "{name}, {id}");
      shown.hold(id);
      assert_eq!(shown.bounds(id), before, "{name}, {id}");
      assert_near(shown.edge(id), palette.strong, &format!("{name}, the ring of {id}"));
      // The ring follows the corner, so it leaves the corner itself empty.
      let corner = shown.pixel(before.left(), before.top());
      assert_ne!(corner, bytes(palette.strong), "{name}, {id}");
      if id == "opens" {
        assert_near(shown.fill(id), palette.wash, &format!("{name}, the fill of {id}"));
      }
      if id == "main" {
        shown.save(&format!("parts-{name}-ring"));
        let between = shown.pixel(before.center().x, before.top() + px(3.0));
        assert_near(between, palette.on_accent, &format!("{name}, the line in the ring"));
      }
    }
  }
}

#[test]
#[cfg(not(windows))]
fn it_washes_what_is_under_the_pointer() {
  for (name, palette) in palettes() {
    let mut shown = Shown::new(palette, 1.0);
    for (id, fill) in [
      ("plain", palette.wash),
      ("round", palette.wash),
      ("opens", palette.wash),
      ("main", palette.accent),
      ("sure", palette.warn),
      ("One", palette.accent),
      ("Two", palette.wash),
    ] {
      let center = shown.bounds(id).center();
      shown.point_at(center);
      assert_near(shown.fill(id), fill, &format!("{name}, {id}"));
    }
  }
}

#[test]
fn it_wraps_a_group_of_choices_that_has_no_room() {
  let mut shown = Shown::new(Palette::dark(), 1.0);
  let frame = shown.bounds("group-narrow");
  let [first, third] = ["First", "Third"].map(|id| shown.bounds(id));
  assert!(third.top() > first.bottom());
  assert!(frame.contains(&first.origin) && third.bottom() < frame.bottom());
  assert!(frame.size.width <= px(150.0));
  assert!(shown.bounds("group").size.height < frame.size.height);
}
