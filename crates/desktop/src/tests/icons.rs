use gpui_kit::{
  Context, InteractiveElement, IntoElement, ParentElement, Render, Rgba, Styled, TestSupportExt, Window, black, div,
  white,
};
use pretty_assertions::assert_eq;

use super::*;
use crate::ui::icon::{self, Icon, LARGE, MEDIUM, SMALL, dot, icon};

const ICONS: [&Icon; 14] = [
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
];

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
    .open_window(size(px(640.0), px(160.0)), |_, cx| cx.new(|_| Sheet))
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
