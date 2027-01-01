use gpui_kit::{
  Context, InteractiveElement, IntoElement, ParentElement, Render, Rgba, Styled, TestSupportExt, Window, black, div,
  white,
};
use pretty_assertions::assert_eq;

use super::*;
use crate::ui::{
  icon::{self, Icon, LARGE, MEDIUM, SMALL, dot, icon},
  signs,
};

const ICONS: [&Icon; 28] = [
  &icon::CPU,
  &icon::GPU,
  &icon::MEMORY,
  &icon::DISK,
  &icon::NETWORK,
  &icon::LATENCY,
  &icon::LOAD,
  &icon::LIST,
  &icon::UPDATE,
  &icon::ACTION,
  &icon::FULL,
  &icon::MINIMIZE,
  &icon::MAXIMIZE,
  &icon::CLOSE,
  &icon::APPROVED,
  &icon::NOT_APPROVED,
  &icon::WAITING,
  &icon::LOST,
  &icon::PEN,
  &icon::ARROW_UP,
  &icon::ARROW_DOWN,
  &icon::ARROW_LEFT,
  &icon::ARROW_RIGHT,
  &icon::ARROW_OUT,
  &icon::HEAD_UP,
  &icon::HEAD_DOWN,
  &icon::HEAD_LEFT,
  &icon::HEAD_RIGHT,
];
/// The height of a line in `Lines`.
const LINE: f32 = 30.0;

/// Signs in lines of text that is 20 pixels tall.
struct Lines;

#[expect(
  clippy::disallowed_methods,
  reason = "the test measures signs beside text of a known size"
)]
impl Render for Lines {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let line = |id: &'static str, text: &'static str| div().id(id).child(signs(text));
    div()
      .bg(white())
      .flex()
      .flex_col()
      .font_family(TEXT_FONT)
      .items_start()
      .line_height(px(LINE))
      .size_full()
      .text_color(black())
      .text_size(px(20.0))
      .child(
        div()
          .flex()
          .child(line("capital", "H").test_support())
          .child(line("head", "▶").test_support())
          .child(line("arrow", "↑").test_support()),
      )
      .child(line("wrapped", "MMMM → M").w(px(80.0)).test_support())
      .child(line("cut", "MMMM → M").truncate().w(px(80.0)).test_support())
      .child(
        div()
          .id("cut-plain")
          .truncate()
          .w(px(80.0))
          .child("MMMM \u{2014} M")
          .test_support(),
      )
  }
}

/// A row for each size, with a dot and every icon.
struct Sheet;

impl Render for Sheet {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let ink = Rgba::from(black());
    let rows = [("small", SMALL), ("medium", MEDIUM), ("large", LARGE)].map(|(name, edge)| {
      div()
        .flex()
        .h(px(40.0))
        .child(div().id(name).child(dot(edge, ink)).test_support())
        .children(ICONS.map(|drawing| div().w(px(40.0)).pl(px(8.0)).child(icon(drawing, edge, ink))))
    });
    div().size_full().bg(white()).children(rows).child(
      div().flex().text_color(black()).child(
        div()
          .id("window")
          .child(icon(&icon::MINIMIZE, px(22.0), None))
          .test_support(),
      ),
    )
  }
}

fn sheet() -> (HeadlessAppContext, AnyWindowHandle) {
  let mut cx = HeadlessAppContext::with_platform(
    current_platform(true).text_system(),
    Arc::new(NoAssets),
    current_headless_renderer,
  );
  let window = cx
    .open_window(size(px(1200.0), px(160.0)), |_, cx| cx.new(|_| Sheet))
    .unwrap()
    .into();
  (cx, window)
}

#[test]
fn it_draws_round_dots_and_round_ends_at_every_scale() {
  let (mut cx, window) = sheet();
  for scale in [1.0, 2.0, 4.0] {
    cx.simulate_window_scale_factor_change(window, scale);
    cx.run_until_parked();
    let image = cx.capture_screenshot(window).unwrap();
    if let Some(folder) = std::env::var_os("MAKO_SCREENSHOTS") {
      image
        .save(PathBuf::from(folder).join(format!("icons-{scale}.png")))
        .unwrap();
    }
    let red = |x: f32, y: f32| image.get_pixel((x * scale) as u32, (y * scale) as u32)[0];
    for (top, edge) in [(0.0, 14.0), (40.0, 18.0), (80.0, 22.0)] {
      for (x, y) in [(0.5, 0.5), (0.5, 0.15), (0.15, 0.5)] {
        assert_eq!(red(edge * x, top + edge * y), 0, "{edge} at {x}, {y} on {scale}x");
      }
      for (x, y) in [(0.1, 0.1), (0.9, 0.1), (0.1, 0.9)] {
        assert_eq!(red(edge * x, top + edge * y), 255, "{edge} at {x}, {y} on {scale}x");
      }
    }
    // The line of this icon goes from 5 to 17, and is 2.2 wide. Its ends reach half of that further.
    assert_eq!(red(11.0, 120.0 + 15.99), 0, "{scale}x");
    assert!(red(4.3, 120.0 + 16.0) < 160, "{scale}x");
    if scale == 4.0 {
      assert_eq!(red(4.1, 120.0 + 15.0), 255);
    }
  }
}

#[test]
fn it_grows_with_the_text_unless_its_size_is_in_pixels() {
  let (mut cx, window) = sheet();
  let mut widths = |text: f32| {
    cx.update_window(window, |_, window, cx| {
      window.set_rem_size(px(text));
      window.render_frame(cx);
      ["small", "medium", "large", "window"].map(|id| f32::from(window.find(id).bounds().size.width))
    })
    .unwrap()
  };
  assert_eq!(widths(16.0), [14.0, 18.0, 22.0, 22.0]);
  assert_eq!(widths(24.0), [21.0, 27.0, 33.0, 22.0]);
}

#[test]
fn it_puts_a_sign_at_the_middle_of_the_capitals() {
  const SCALE: f32 = 4.0;
  let mut cx = HeadlessAppContext::with_platform(
    current_platform(true).text_system(),
    Arc::new(NoAssets),
    current_headless_renderer,
  );
  cx.update(crate::prepare);
  let window: AnyWindowHandle = cx
    .open_window(size(px(300.0), px(200.0)), |_, cx| cx.new(|_| Lines))
    .unwrap()
    .into();
  cx.simulate_window_scale_factor_change(window, SCALE);
  cx.run_until_parked();
  let image = cx.capture_screenshot(window).unwrap();
  if let Some(folder) = std::env::var_os("MAKO_SCREENSHOTS") {
    image.save(PathBuf::from(folder).join("signs.png")).unwrap();
  }
  let mut bounds = |id: &'static str| {
    cx.update_window(window, |_, window, _| window.find(id).bounds())
      .unwrap()
  };
  // The left, the top, the right and the bottom of what shows in a part, from its corner.
  let ink = |bounds: gpui_kit::Bounds<gpui_kit::Pixels>| {
    let [left, top, width, height] =
      [bounds.left(), bounds.top(), bounds.size.width, bounds.size.height].map(|side| (f32::from(side) * SCALE) as u32);
    let spots = (0..width).flat_map(|x| (0..height).map(move |y| (x, y)));
    let dark = spots.filter(|(x, y)| image.get_pixel(left + x, top + y)[0] < 128);
    let [left, top, right, bottom] = dark.fold([u32::MAX, u32::MAX, 0, 0], |[left, top, right, bottom], (x, y)| {
      [left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)]
    });
    [left, top, right, bottom].map(|side| side as f32 / SCALE)
  };

  let middle = |[_, top, _, bottom]: [f32; 4]| f32::midpoint(top, bottom);
  let (capital, head, arrow) = (ink(bounds("capital")), ink(bounds("head")), ink(bounds("arrow")));
  for (name, sign) in [("head", head), ("arrow", arrow)] {
    let apart = (middle(sign) - middle(capital)).abs();
    assert!(apart <= 0.5, "{name} {sign:?} beside {capital:?}");
  }
  // This head is 7.1 tall on the grid of 11, and that is 1.15 times as large as the text.
  let tall = 7.1 / 11.0 * 1.15 * 20.0;
  assert!((head[3] - head[1] - tall).abs() <= 0.5, "{head:?}");

  // An arrow that does not fit goes to the next line with the words after it.
  let wrapped = bounds("wrapped");
  assert_eq!(f32::from(wrapped.size.height), LINE * 2.0);
  let line = |at: f32, width: f32| gpui_kit::Bounds {
    origin: wrapped.origin + gpui_kit::point(px(0.0), px(LINE * at)),
    size: size(px(width), px(LINE)),
  };
  assert!(ink(line(0.0, 80.0))[2] < 70.0);
  let arrow = ink(line(1.0, 22.0));
  assert!(arrow[0] < 5.0 && arrow[2] > 17.0, "{arrow:?}");

  // Nothing stands where the text was cut short.
  let (cut, plain) = (ink(bounds("cut")), ink(bounds("cut-plain")));
  assert_eq!(cut, plain);
}
