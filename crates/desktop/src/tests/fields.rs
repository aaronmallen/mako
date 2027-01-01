//! The fields of the design system and the button that opens a list, in each of their states.

use gpui_kit::{
  Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Role, Styled, TestSupportExt, Window,
  base::input::TextareaState, component::input::InputState, div,
};
use pretty_assertions::assert_eq;

use super::*;
use crate::{
  palette::Palette,
  secret_field::{SecretField, secret_input},
  ui::{
    self,
    field::{field, picker, text_area, text_input},
  },
};

/// What has the frame, in the order of Tab. A field of many lines keeps that key, so it comes last.
const FRAMED: [&str; 5] = ["line", "wrong", "secret", "picker", "area"];

/// A made-up form with one of each.
struct Form {
  area: Entity<TextareaState>,
  line: Entity<InputState>,
  palette: Palette,
  scale: f32,
  secret: Entity<SecretField>,
  wrong: Entity<InputState>,
}

impl Render for Form {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    window.set_rem_size(px(16.0 * self.scale));
    let palette = &self.palette;
    let secret = secret_input(&self.secret, "Key".into(), "Paste the key".into(), palette, window, cx);
    let wrong = text_input(&self.wrong, "Limit", false, palette).wrong(true);
    let picked = |id, name: &'static str| picker(id, format!("Host: {name}"), name, id == "open", palette);
    div()
      .bg(palette.panel)
      .flex()
      .flex_col()
      .font_family(TEXT_FONT)
      .gap(ui::gap::ROW)
      .p(px(20.0))
      .size_full()
      .text_color(palette.text)
      .child(
        div()
          .id("line")
          .child(text_input(&self.line, "Name", false, palette))
          .test_support(),
      )
      .child(field(
        "limit",
        "Limit",
        div().id("wrong").child(wrong).test_support(),
        Some("Type a limit.".into()),
        Some("In percent.".into()),
        palette,
      ))
      .child(div().id("secret").child(secret).test_support())
      .child(div().flex().child(picked("picker", "All hosts").test_support()))
      .child(
        div()
          .id("area")
          .child(text_area(&self.area, "Notes", 100.0, palette))
          .test_support(),
      )
      .child(
        div()
          .flex()
          .gap(ui::gap::ROW)
          .items_start()
          .child(picked("open", "nas").test_support())
          .child(ui::off(picked("off", "nas"), palette).test_support()),
      )
      .child(
        div()
          .flex()
          .w(px(160.0))
          .child(picked("long", "a-host-with-a-name-that-is-longer-than-this").test_support()),
      )
  }
}

struct Shown {
  cx: HeadlessAppContext,
  window: AnyWindowHandle,
}

impl Shown {
  fn new(palette: Palette, scale: f32) -> Self {
    let mut cx = HeadlessAppContext::with_platform(
      current_platform(cfg!(not(windows))).text_system(),
      Arc::new(NoAssets),
      current_headless_renderer,
    );
    cx.update(|cx| {
      crate::prepare(cx);
      gpui_kit::component::Theme::update(cx, |theme| palette.apply(theme));
    });
    let options = WindowOptions {
      focus: false,
      show: false,
      window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds {
        origin: gpui_kit::Point::default(),
        size: size(px(600.0), px(820.0)),
      })),
      ..WindowOptions::default()
    };
    let opening = cx.update(|cx| {
      gpui_kit::open_window(options, cx, move |window, cx| {
        let line = cx.new(|cx| InputState::new(window, cx).default_value("backup-box"));
        let wrong = cx.new(|cx| InputState::new(window, cx).default_value("abc"));
        let area = cx.new(|cx| TextareaState::new(window, cx).default_value("What changed"));
        let secret = cx.new(|cx| SecretField::new(false, cx));
        cx.new(|_| Form {
          area,
          line,
          palette,
          scale,
          secret,
          wrong,
        })
      })
    });
    cx.run_until_parked();
    let (window, _) = cx.foreground_executor().block_on(opening).unwrap();
    let mut shown = Self {
      cx,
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
}

#[cfg(not(windows))] // Windows cannot draw an image in a test.
impl Shown {
  /// The colors of the edge and of the ring inside it, in the middle of the top of a part.
  fn edges(&mut self, id: &'static str) -> [[u8; 3]; 2] {
    let bounds = self.bounds(id);
    [0.5, 1.5].map(|inside| self.pixel(bounds.center().x, bounds.top() + px(inside)))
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
}

#[cfg(not(windows))]
fn bytes(color: gpui_kit::Rgba) -> [u8; 3] {
  [color.r, color.g, color.b].map(|part| (part * 255.0).round() as u8)
}

#[test]
fn it_grows_with_the_text_and_never_gets_lower_than_44_pixels() {
  for (scale, height) in [(0.85, 44.0), (1.0, 44.0), (1.5, 66.0)] {
    let mut shown = Shown::new(Palette::dark(), scale);
    for id in ["line", "wrong", "secret", "picker", "off"] {
      assert_eq!(shown.bounds(id).size.height, px(height), "{id} at {scale}");
    }
  }
}

#[test]
fn it_says_what_is_wrong_and_gives_the_hint() {
  let mut shown = Shown::new(Palette::dark(), 1.0);
  let mut line = |id| {
    let line = shown.find(id);
    (line.role(), line.label().map(str::to_owned))
  };
  assert_eq!(line("limit-error"), (Some(Role::Alert), Some("Type a limit.".into())));
  assert_eq!(line("limit-hint"), (Some(Role::Label), Some("In percent.".into())));
  assert!(shown.bounds("wrong").bottom() < shown.bounds("limit-error").top());
  assert!(shown.bounds("limit-error").bottom() < shown.bounds("limit-hint").top());
}

#[test]
#[cfg(not(windows))]
fn it_shows_an_error_and_the_keyboard_on_the_edge() {
  for (name, palette) in [("dark", Palette::dark()), ("light", Palette::light())] {
    let mut shown = Shown::new(palette, 1.0);
    shown.save(&format!("fields-{name}"));
    let [ground, line, strong, warn] = [palette.ground, palette.line, palette.strong, palette.warn].map(bytes);
    for id in FRAMED {
      let edge = if id == "wrong" { warn } else { line };
      assert_eq!(shown.edges(id), [edge, ground], "{name}, {id}");
    }
    for id in FRAMED {
      let before = shown.bounds(id);
      shown.press("tab");
      let edge = if id == "wrong" { warn } else { strong };
      assert_eq!(shown.edges(id), [edge, strong], "{name}, {id} with the keyboard");
      assert_eq!(shown.bounds(id), before, "{name}, {id}");
      shown.save(&format!("fields-{name}-{id}"));
    }
  }
}

#[test]
fn it_wraps_a_long_name_in_the_button_of_a_list() {
  let mut shown = Shown::new(Palette::dark(), 1.0);
  let (long, short) = (shown.bounds("long"), shown.bounds("picker"));
  assert!(long.size.width <= px(160.0), "{long:?}");
  assert!(long.size.height > short.size.height, "{long:?}");
}
