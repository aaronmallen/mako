use std::sync::LazyLock;

use gpui_kit::{Bounds, IntoElement, Rgba, Styled, canvas, fill, point, px, size, white};
use mako_model::Metric;

use crate::widget::scaled;

pub const ACTION: Icon = [
  ".....#.....",
  "....###....",
  "...##.##...",
  "...#.#.#...",
  "..##.#.##..",
  "..#..#..#..",
  ".##..#..##.",
  ".#.......#.",
  "##...#...##",
  "###########",
  "...........",
];

/// An approval that holds. The signs of approvals are round, so none reads as the mark of an update.
pub const APPROVED: Icon = [
  "....###....",
  ".##.....##.",
  ".#.......#.",
  ".......#...",
  "#.....#...#",
  "#..#.#....#",
  "#...#.....#",
  "...........",
  ".#.......#.",
  ".##.....##.",
  "....###....",
];
const ARROW_DOWN: Arrow = ["...#...", "...#...", "...#...", ".#####.", "..###..", "...#..."];
const ARROW_LEFT: Arrow = [".......", "..#....", ".##....", "#######", ".##....", "..#...."];
const ARROW_OUT: Arrow = [".######", ".....##", "....#.#", "...#..#", "..#...#", ".#....."];
const ARROW_RIGHT: Arrow = [".......", "....#..", "....##.", "#######", "....##.", "....#.."];
const ARROW_UP: Arrow = ["...#...", "..###..", ".#####.", "...#...", "...#...", "...#..."];

pub const CLOSE: Icon = [
  "...........",
  "...........",
  "..#.....#..",
  "...#...#...",
  "....#.#....",
  ".....#.....",
  "....#.#....",
  "...#...#...",
  "..#.....#..",
  "...........",
  "...........",
];

const CPU: Icon = [
  "..#.#.#.#..",
  ".#########.",
  "##.......##",
  ".#.#####.#.",
  "##.#####.##",
  ".#.#####.#.",
  "##.#####.##",
  ".#.#####.#.",
  "##.......##",
  ".#########.",
  "..#.#.#.#..",
];

const DISK: Icon = [
  "...........",
  ".#########.",
  ".#.......#.",
  ".#.......#.",
  ".#.......#.",
  ".#########.",
  ".#.......#.",
  ".#.#...#.#.",
  ".#.......#.",
  ".#########.",
  "...........",
];

pub const DOT: [&str; 7] = [
  "..###..", ".#####.", "#######", "#######", "#######", ".#####.", "..###..",
];

const GEM: [&str; 7] = [
  "...a...", "..aca..", ".abaaa.", "aaaaaaa", ".aaada.", "..ada..", "...a...",
];

const GPU: Icon = [
  "...........",
  "###########",
  "#.........#",
  "#..###....#",
  "#.#.#.#..##",
  "#.##.##...#",
  "#.#.#.#..##",
  "#..###....#",
  "#.........#",
  "###########",
  ".#.#.......",
];
const HEAD_DOWN: Arrow = [".......", "#######", ".#####.", "..###..", "...#...", "......."];
const HEAD_LEFT: Arrow = ["....#..", "...##..", "..###..", "...##..", "....#..", "......."];
const HEAD_RIGHT: Arrow = ["..#....", "..##...", "..###..", "..##...", "..#....", "......."];
const HEAD_UP: Arrow = [".......", "...#...", "..###..", ".#####.", "#######", "......."];

const LATENCY: Icon = [
  "....###....",
  ".....#.....",
  "...#####...",
  "..#.....#..",
  ".#...#...#.",
  ".#...#...#.",
  ".#...##..#.",
  ".#.......#.",
  "..#.....#..",
  "...#####...",
  "...........",
];
pub const LIST: Icon = [
  "...........",
  "##.########",
  "##.########",
  "...........",
  "##.########",
  "##.########",
  "...........",
  "##.########",
  "##.########",
  "...........",
  "...........",
];
const LOAD: Icon = [
  "...........",
  "...#####...",
  "..#.....#..",
  ".#......##.",
  "#......#..#",
  "#.....#...#",
  "#....#....#",
  "#....#....#",
  "###########",
  "...........",
  "...........",
];

/// An approval that Mako has and cannot use.
pub const LOST: Icon = [
  "...#####...",
  "..#.....#..",
  ".#...#...#.",
  "#....#....#",
  "#....#....#",
  "#....#....#",
  "#.........#",
  "#....#....#",
  ".#.......#.",
  "..#.....#..",
  "...#####...",
];

pub const MAXIMIZE: Icon = [
  "...........",
  "...........",
  "..#######..",
  "..#.....#..",
  "..#.....#..",
  "..#.....#..",
  "..#.....#..",
  "..#.....#..",
  "..#######..",
  "...........",
  "...........",
];

const MEMORY: Icon = [
  "...........",
  "...........",
  "###########",
  "#.........#",
  "#.##.##.#.#",
  "#.##.##.#.#",
  "#.........#",
  "####.######",
  ".#.#.#.#.#.",
  "...........",
  "...........",
];

pub const MINIMIZE: Icon = [
  "...........",
  "...........",
  "...........",
  "...........",
  "...........",
  "...........",
  "...........",
  "...........",
  "..#######..",
  "...........",
  "...........",
];

const NETWORK: Icon = [
  "...........",
  "..#.....#..",
  ".###....#..",
  "#####...#..",
  "..#.....#..",
  "..#.....#..",
  "..#.....#..",
  "..#...#####",
  "..#....###.",
  "..#.....#..",
  "...........",
];

pub const NOT_APPROVED: Icon = [
  "....###....",
  ".##.....##.",
  ".#.......#.",
  "...........",
  "#.........#",
  "#....#....#",
  "#.........#",
  "...........",
  ".#.......#.",
  ".##.....##.",
  "....###....",
];

/// The app icon as single pixels, each with its place and color.
static ORB: LazyLock<Vec<(f32, f32, Rgba)>> = LazyLock::new(|| {
  image::load_from_memory(include_bytes!("../assets/icons/32x32.png"))
    .map(|icon| {
      let pixels = icon.into_rgba8();
      let drawn = pixels.enumerate_pixels().filter(|(_, _, color)| color.0[3] > 0);
      drawn
        .map(|(x, y, color)| (x as f32, y as f32, gpui_kit::rgba(u32::from_be_bytes(color.0))))
        .collect()
    })
    .unwrap_or_default()
});

const PEN: Icon = [
  "........##.",
  ".......####",
  "......#.###",
  ".....#...#.",
  "....#...#..",
  "...#...#...",
  "..#...#....",
  ".#...#.....",
  ".##.#......",
  ".###.......",
  "...........",
];

pub const UPDATE: Icon = [
  "###########",
  "#.........#",
  "#....#....#",
  "#...###...#",
  "#..#####..#",
  "#....#....#",
  "#....#....#",
  "#....#....#",
  "#.........#",
  "#.........#",
  "###########",
];

/// Mako waits to hear about an approval.
pub const WAITING: Icon = [
  "....###....",
  ".##.....##.",
  ".#.......#.",
  "...........",
  "#.........#",
  "#..#.#.#..#",
  "#.........#",
  "...........",
  ".#.......#.",
  ".##.....##.",
  "....###....",
];

type Arrow = [&'static str; 6];

pub type Icon = [&'static str; 11];

/// Draws the arrows the text font lacks, or nothing for any other character.
pub fn arrow(character: char, color: Rgba) -> Option<impl IntoElement> {
  let rows = match character {
    '←' => &ARROW_LEFT,
    '↑' => &ARROW_UP,
    '→' => &ARROW_RIGHT,
    '↗' => &ARROW_OUT,
    '↓' => &ARROW_DOWN,
    '▲' => &HEAD_UP,
    '▶' => &HEAD_RIGHT,
    '▼' => &HEAD_DOWN,
    '◀' => &HEAD_LEFT,
    _ => return None,
  };
  Some(pixels(rows, scaled(14.0), move |_, _| [Some(color.into()), None]))
}

pub fn gem(edge: f32, color: Rgba) -> impl IntoElement {
  let shade = gpui_kit::black().opacity(0.3);
  pixels(&GEM, scaled(edge), move |pixel, _| {
    let overlay = match pixel {
      b'b' => Some(white().opacity(0.75)),
      b'c' => Some(white().opacity(0.45)),
      b'd' => Some(shade),
      _ => None,
    };
    [Some(color.into()), overlay]
  })
}

pub fn icon(rows: &'static Icon, color: Rgba) -> impl IntoElement {
  pixels(rows, scaled(22.0), move |_, _| [Some(color.into()), None])
}

pub const fn metric(metric: Metric) -> &'static Icon {
  match metric {
    Metric::Cpu => &CPU,
    Metric::Disk => &DISK,
    Metric::Gpu => &GPU,
    Metric::Latency => &LATENCY,
    Metric::Load => &LOAD,
    Metric::Memory => &MEMORY,
    Metric::Network => &NETWORK,
  }
}

/// Draws the app icon at 32 pixels.
pub fn orb() -> impl IntoElement {
  canvas(
    |_, _, _| (),
    |bounds, (), window, _| {
      for (x, y, color) in ORB.iter() {
        let origin = bounds.origin + point(px(*x), px(*y));
        window.paint_quad(fill(Bounds::new(origin, size(px(1.0), px(1.0))), *color));
      }
    },
  )
  .flex_none()
  .size(px(32.0))
}

/// The mark of what the user wrote.
pub fn pen(edge: f32, color: Rgba) -> impl IntoElement {
  pixels(&PEN, scaled(edge), move |_, _| [Some(color.into()), None])
}

pub fn pixels(
  rows: &'static [&'static str],
  edge: impl Into<gpui_kit::Length>,
  layers: impl Fn(u8, gpui_kit::Hsla) -> [Option<gpui_kit::Hsla>; 2] + 'static,
) -> impl IntoElement {
  canvas(
    |_, _, _| (),
    move |bounds, (), window, _| {
      let ink = window.text_style().color;
      let step = bounds.size.width / rows[0].len() as f32;
      for (y, row) in rows.iter().enumerate() {
        for (x, pixel) in row.bytes().enumerate().filter(|(_, pixel)| *pixel != b'.') {
          let origin = bounds.origin + point(step * x as f32, step * y as f32);
          for color in layers(pixel, ink).into_iter().flatten() {
            window.paint_quad(fill(Bounds::new(origin, size(step, step)), color));
          }
        }
      }
    },
  )
  .flex_none()
  .size(edge.into())
}
