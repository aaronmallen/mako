use gpui_kit::{
  Bounds, ContentMask, Context, IntoElement, ParentElement, Path, PathBuilder, Render, Styled, Window, black, canvas,
  div, point, white,
};
use pretty_assertions::assert_eq;

use super::*;

struct Drawing(Path);

impl Render for Drawing {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let path = self.0.clone();
    div().size_full().bg(white()).child(
      canvas(
        |_, _, _| (),
        move |_, _, window, _| {
          let bounds = Bounds::new(point(px(16.), px(0.)), size(px(96.), px(80.)));
          window.with_content_mask(
            Some(ContentMask {
              bounds,
            }),
            |window| {
              for (x, y, scale) in [(8., 8., 1.), (80., 40., 0.5), (124., 8., 1.)] {
                window.paint_path(path.placed_at(point(px(x), px(y)), scale), black());
              }
            },
          );
        },
      )
      .size_full(),
    )
  }
}

#[test]
fn it_places_one_finished_path_at_two_sizes_and_clips_in_window_coordinates() {
  let mut cx = HeadlessAppContext::with_platform(
    current_platform(true).text_system(),
    Arc::new(NoAssets),
    current_headless_renderer,
  );
  let mut builder = PathBuilder::fill();
  let corners = [(0., 0.), (48., 0.), (48., 48.), (0., 48.)].map(|(x, y)| point(px(x), px(y)));
  builder.add_polygon(&corners, true);
  let path = builder.build().unwrap();
  let window = cx
    .open_window(size(px(160.), px(96.)), |_, cx| cx.new(|_| Drawing(path)))
    .unwrap()
    .into();
  for scale in [1.25, 1.5] {
    cx.simulate_window_scale_factor_change(window, scale);
    cx.run_until_parked();
    let image = cx.capture_screenshot(window).unwrap();
    assert_eq!(image.width(), (160. * scale) as u32);
    let red = |x: f32, y: f32| image.get_pixel((x * scale) as u32, (y * scale) as u32)[0];
    for (x, y) in [(20., 12.), (52., 52.), (84., 44.), (100., 60.)] {
      assert_eq!(red(x, y), 0, "expected ink at {x},{y} on {scale}x");
    }
    for (x, y) in [(12., 24.), (60., 24.), (84., 36.), (108., 56.), (96., 68.), (132., 16.)] {
      assert_eq!(red(x, y), 255, "expected paper at {x},{y} on {scale}x");
    }
  }
}
