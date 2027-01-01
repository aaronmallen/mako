pub mod orb;

use gpui_kit::{Bounds, IntoElement, Rgba, Styled, canvas, fill, point, size};
use mako_model::Metric;

use crate::{
  ui::{self, icon::Icon},
  widget::scaled,
};

/// An approval that holds. The signs of approvals are round, so none reads as the mark of an update.
pub const APPROVED: Sign = [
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

const HEAD_DOWN: Arrow = [".......", "#######", ".#####.", "..###..", "...#...", "......."];
const HEAD_LEFT: Arrow = ["....#..", "...##..", "..###..", "...##..", "....#..", "......."];
const HEAD_RIGHT: Arrow = ["..#....", "..##...", "..###..", "..##...", "..#....", "......."];
const HEAD_UP: Arrow = [".......", "...#...", "..###..", ".#####.", "#######", "......."];

/// An approval that Mako has and cannot use.
pub const LOST: Sign = [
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

pub const NOT_APPROVED: Sign = [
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

const PEN: Sign = [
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

/// Mako waits to hear about an approval.
pub const WAITING: Sign = [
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

/// A sign that has no drawing in strokes yet.
pub type Sign = [&'static str; 11];

/// Draws an arrow, or nothing for any other character.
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
  Some(pixels(rows, 14.0, color))
}

pub const fn metric(metric: Metric) -> &'static Icon {
  match metric {
    Metric::Cpu => &ui::icon::CPU,
    Metric::Disk => &ui::icon::DISK,
    Metric::Gpu => &ui::icon::GPU,
    Metric::Latency => &ui::icon::LATENCY,
    Metric::Load => &ui::icon::LOAD,
    Metric::Memory => &ui::icon::MEMORY,
    Metric::Network => &ui::icon::NETWORK,
  }
}

/// The mark of what the user wrote.
pub fn pen(edge: f32, color: Rgba) -> impl IntoElement {
  pixels(&PEN, edge, color)
}

pub fn sign(rows: &'static Sign, color: Rgba) -> impl IntoElement {
  pixels(rows, 22.0, color)
}

fn pixels(rows: &'static [&'static str], edge: f32, color: Rgba) -> impl IntoElement {
  canvas(
    |_, _, _| (),
    move |bounds, (), window, _| {
      let step = bounds.size.width / rows[0].len() as f32;
      for (y, row) in rows.iter().enumerate() {
        for (x, _) in row.bytes().enumerate().filter(|(_, pixel)| *pixel != b'.') {
          let origin = bounds.origin + point(step * x as f32, step * y as f32);
          window.paint_quad(fill(Bounds::new(origin, size(step, step)), color));
        }
      }
    },
  )
  .flex_none()
  .size(scaled(edge))
}
