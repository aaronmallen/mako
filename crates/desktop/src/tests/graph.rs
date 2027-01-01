//! The graph of the design system in a box with round corners, on a made-up page.

use gpui_kit::{Context, IntoElement, ParentElement, Render, Rgba, Styled, Window, div};
use mako_config::GraphSmoothing;
use pretty_assertions::assert_eq;

use super::*;
use crate::{
  chart::{Frame, Line},
  palette::{Palette, hex, mix},
  ui::{
    self,
    graph::{Look, graph},
    section::panel,
  },
};

/// The box on the page: its left and top edge, its width and its height.
const BOX: (f32, f32, f32, f32) = (20.0, 20.0, 400.0, 200.0);

/// What the box holds.
#[derive(Clone, Default)]
struct Drawn {
  lines: Vec<Line>,
  pointer: Option<f32>,
  slide: f32,
  times: Vec<String>,
  values: Vec<(f32, String)>,
}

struct Page(Drawn);

impl Render for Page {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let palette = &Palette::dark();
    let drawn = self.0.clone();
    let look = Look {
      corners: Some(palette.ground),
      frame: Frame {
        grid: palette.grid,
        height: BOX.3,
        rows: 2,
      },
      pointer: drawn.pointer,
      slide: drawn.slide,
      values: drawn.values,
    };
    let graph = graph("graph", drawn.lines, look, Default::default(), palette);
    div()
      .size_full()
      .bg(palette.ground)
      .font_family(TEXT_FONT)
      .pl(px(BOX.0))
      .pt(px(BOX.1))
      .child(panel(palette).w(px(BOX.2)).child(graph.h(px(BOX.3))))
      .child(
        div()
          .w(px(BOX.2))
          .pt(px(20.0))
          .child(ui::graph::times(drawn.times, palette)),
      )
  }
}

/// A picture of the page, by places in the box.
struct Picture {
  image: image::RgbaImage,
  scale: f32,
}

impl Picture {
  fn at(&self, x: f32, y: f32) -> u32 {
    let at = |place: f32| (place * self.scale) as u32;
    let [red, green, blue, _] = self.image.get_pixel(at(BOX.0 + x), at(BOX.1 + y)).0;
    u32::from_be_bytes([0, red, green, blue])
  }

  /// The pixels of a row that differ from this color.
  fn ink(&self, rows: std::ops::Range<u32>, behind: u32) -> Vec<f32> {
    let is_ink = |x: &u32| rows.clone().any(|y| self.at(*x as f32, y as f32) != behind);
    (0..BOX.2 as u32).filter(is_ink).map(|x| x as f32).collect()
  }
}

fn draw(name: &str, scale: f32, drawn: Drawn) -> Picture {
  let mut cx = HeadlessAppContext::with_platform(
    current_platform(true).text_system(),
    Arc::new(NoAssets),
    current_headless_renderer,
  );
  cx.update(crate::prepare);
  let window = cx
    .open_window(size(px(440.0), px(280.0)), |_, cx| cx.new(|_| Page(drawn)))
    .unwrap()
    .into();
  cx.simulate_window_scale_factor_change(window, scale);
  cx.run_until_parked();
  let image = cx.capture_screenshot(window).unwrap();
  if let Some(folder) = std::env::var_os("MAKO_SCREENSHOTS") {
    image
      .save(PathBuf::from(folder).join(format!("graph-{name}-{scale}.png")))
      .unwrap();
  }
  Picture {
    image,
    scale,
  }
}

/// A line that stays at this value of 100, from the left edge to the right one.
fn flat(value: f64, color: Rgba) -> Line {
  let values = (0..=10).map(|at| (at, Some(value)));
  Line::new(values, (0, 10), 100.0, 1, color, GraphSmoothing::Medium)
}

/// A color on another, as the screen shows it. A mix can be one step off.
#[track_caller]
fn assert_near(shown: u32, expected: Rgba, what: &str) {
  let pairs = shown.to_be_bytes().into_iter().zip(hex(expected).to_be_bytes());
  let is_near = pairs.into_iter().all(|(one, other)| one.abs_diff(other) <= 2);
  assert!(is_near, "{what}: {shown:06x} is not {:06x}", hex(expected));
}

#[test]
fn it_draws_a_dashed_line_with_gaps() {
  let palette = Palette::dark();
  let picture = draw(
    "dashed",
    1.0,
    Drawn {
      lines: vec![flat(75.0, palette.muted).dashed()],
      ..Drawn::default()
    },
  );
  let y = 2.0 + 196.0 * 0.25;
  let row = (0..200)
    .filter(|x| picture.at(*x as f32, y) == hex(palette.muted))
    .count();
  assert!((100..=140).contains(&row), "{row} of 200");
}

#[test]
fn it_draws_a_hundred_hosts_each_at_its_height() {
  let palette = Palette::dark();
  let lines = (0..100).map(|host| flat(f64::from(host) + 0.5, palette.gems[host as usize % 8]));
  let picture = draw(
    "hundred",
    2.0,
    Drawn {
      lines: lines.collect(),
      ..Drawn::default()
    },
  );
  for host in 0..100 {
    let y = 2.0 + 196.0 * (1.0 - (host as f32 + 0.5) / 100.0);
    // The line above, which comes later, lies over the upper half of this one.
    assert_eq!(picture.at(200.0, y + 0.5), hex(palette.gems[host % 8]), "host {host}");
  }
}

#[test]
fn it_draws_one_host_whole_at_both_ends_of_the_scale() {
  let (palette, color) = (Palette::dark(), Palette::dark().gems[0]);
  for (value, first) in [(100.0, 0.5), (0.0, 196.5)] {
    let picture = draw(
      &format!("end-{value}"),
      2.0,
      Drawn {
        lines: vec![flat(value, color).wide(3.0)],
        ..Drawn::default()
      },
    );
    let rows = (0..400).map(|row| row as f32 / 2.0);
    let shown: Vec<_> = rows.filter(|y| picture.at(200.0, *y) == hex(color)).collect();
    assert_eq!(shown, [0.0, 0.5, 1.0, 1.5, 2.0, 2.5].map(|down| first + down));
  }
  // A peak of one reading keeps its round end inside the graph.
  let peak = (0..=10).map(|at| (at, Some(if at == 5 { 100.0 } else { 0.0 })));
  let peak = Line::new(peak, (0, 10), 100.0, 1, color, GraphSmoothing::Off).wide(3.0);
  let picture = draw(
    "peak",
    2.0,
    Drawn {
      lines: vec![peak],
      ..Drawn::default()
    },
  );
  assert_eq!(picture.at(200.0, 1.0), hex(color));
  assert_eq!(picture.at(200.0, 0.0), hex(palette.grid));
}

#[test]
fn it_draws_the_grid_the_scale_and_the_times_without_data() {
  let palette = Palette::dark();
  let empty = Line::new(
    [].into_iter(),
    (0, 10),
    100.0,
    1,
    palette.accent,
    GraphSmoothing::Medium,
  );
  for lines in [Vec::new(), vec![empty.filled()]] {
    let picture = draw(
      "empty",
      1.0,
      Drawn {
        lines,
        times: ["-120s", "-60s", "now"].map(Into::into).into(),
        values: vec![(0.5, "50%".into())],
        ..Drawn::default()
      },
    );
    for x in 60..340 {
      for y in [0.0, 100.0, 199.0] {
        assert_eq!(picture.at(x as f32, y), hex(palette.grid), "{x}, {y}");
      }
      for y in [1.0, 99.0, 101.0, 150.0] {
        assert_eq!(picture.at(x as f32, y), hex(palette.panel), "{x}, {y}");
      }
    }
    let scale = picture.ink(102..119, hex(palette.panel));
    assert!(scale[0] >= 20.0 && scale[scale.len() - 1] < 60.0, "{scale:?}");
    let times = picture.ink(220..236, hex(palette.ground));
    let middle: Vec<_> = times.iter().filter(|x| (100.0..300.0).contains(*x)).collect();
    let center = (middle[0] + middle[middle.len() - 1]) / 2.0;
    assert!((20.0..23.0).contains(&times[0]), "{times:?}");
    assert!((376.0..381.0).contains(&times[times.len() - 1]), "{times:?}");
    assert!((center - 200.0).abs() < 2.0, "{center}");
  }
}

#[test]
fn it_draws_the_line_at_the_pointer_from_top_to_bottom() {
  let palette = Palette::dark();
  for (share, left) in [(0.0, 0.0), (0.5, 199.0), (1.0, 398.0)] {
    let picture = draw(
      &format!("pointer-{share}"),
      1.0,
      Drawn {
        pointer: Some(share),
        ..Drawn::default()
      },
    );
    // The corners cut the ends of the line at both edges of the box.
    for y in (40..160).filter(|y| *y != 100) {
      for x in [left, left + 1.0] {
        let expected = mix(palette.panel, palette.text, 0.7);
        assert_near(picture.at(x, y as f32), expected, &format!("{x}, {y}"));
      }
    }
    let beside = if share < 1.0 { left + 2.0 } else { left - 1.0 };
    assert_eq!(picture.at(beside, 60.0), hex(palette.panel));
  }
}

#[test]
fn it_fills_under_a_line_and_fades_both() {
  let (palette, color) = (Palette::dark(), Palette::dark().gems[1]);
  for strength in [1.0, 0.5, 0.14] {
    let picture = draw(
      &format!("fill-{strength}"),
      1.0,
      Drawn {
        lines: vec![flat(75.0, color).filled().faded(strength)],
        ..Drawn::default()
      },
    );
    assert_eq!(picture.at(200.0, 30.0), hex(palette.panel));
    for y in [60.0, 150.0, 197.0] {
      let expected = mix(palette.panel, color, 0.18 * strength);
      assert_near(picture.at(200.0, y), expected, &format!("{strength} at {y}"));
    }
    let under = mix(palette.panel, color, 0.18 * strength);
    let line = picture.at(200.0, 51.0);
    assert_near(line, mix(under, color, strength), &format!("the line at {strength}"));
  }
}

#[test]
fn it_keeps_the_letters_of_the_scale_clear_of_a_line() {
  let color = Palette::dark().gems[2];
  // The line goes through the middle of the letters.
  let value = 100.0 - (112.0 - 2.0) / 1.96;
  let picture = draw(
    "scale",
    2.0,
    Drawn {
      lines: vec![flat(value, color).wide(3.0)],
      values: vec![(0.5, "HHHH".into())],
      ..Drawn::default()
    },
  );
  let crossed: Vec<_> = (0..200)
    .map(|x| x as f32 / 2.0)
    .filter(|x| picture.at(*x, 112.0) == hex(color))
    .collect();
  let inside = crossed.iter().filter(|x| (19.5..50.0).contains(*x)).count();
  assert_eq!(inside, 0, "{crossed:?}");
  assert!(crossed.contains(&17.0) && crossed.contains(&70.0), "{crossed:?}");
}

#[test]
fn it_keeps_to_the_round_corners_at_the_foot() {
  let (palette, color) = (Palette::dark(), Palette::dark().gems[3]);
  let radius = f32::from(ui::corner::SECTION);
  for scale in [1.0, 1.25, 2.0] {
    let picture = draw(
      "corners",
      scale,
      Drawn {
        lines: vec![flat(0.0, color).wide(3.0), flat(90.0, color).filled()],
        pointer: Some(0.0),
        ..Drawn::default()
      },
    );
    for right in [false, true] {
      for (x, down) in (0..28).flat_map(|x| (0..28).map(move |down| (x as f32, down as f32))) {
        // How far the near and the far corner of this pixel are from the middle of the round corner.
        let [near, far] = [1.0, 0.0].map(|by| (radius - x - by).hypot(radius - down - by));
        let shown = picture.at(if right { BOX.2 - x - 1.0 } else { x }, BOX.3 - down - 1.0);
        if near > radius + 1.0 {
          assert_eq!(shown, hex(palette.ground), "{x}, {down} on {scale}x");
        } else if far < radius - 1.0 {
          assert_ne!(shown, hex(palette.ground), "{x}, {down} on {scale}x");
        }
      }
    }
  }
}

#[test]
fn it_slides_the_lines_and_leaves_the_rest() {
  let (palette, color) = (Palette::dark(), Palette::dark().gems[0]);
  // One line that ends at the middle, and one that lives on past the right edge.
  let values = |from, to| (from..=to).map(|at| (at, Some(75.0)));
  let line = |from, to| Line::new(values(from, to), (0, 120), 100.0, 1, color, GraphSmoothing::Off);
  for (slide, end) in [(0.0, 200.0), (0.02, 192.0)] {
    let picture = draw(
      &format!("slide-{slide}"),
      1.0,
      Drawn {
        lines: vec![line(0, 60), line(90, 119).live()],
        slide,
        values: vec![(0.5, "50%".into())],
        ..Drawn::default()
      },
    );
    let y = 2.0 + 196.0 * 0.25;
    assert_eq!(picture.at(end - 2.0, y), hex(color));
    assert_eq!(picture.at(end + 2.0, y), hex(palette.panel));
    assert_eq!(picture.at(398.0, y), hex(color));
    assert_eq!(picture.at(300.0, 100.0), hex(palette.grid));
  }
}
