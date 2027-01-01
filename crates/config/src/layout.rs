use mako_model::Metric;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};

use crate::{Panel, left_approval::Lenient};

/// How many boxes fit side by side.
const ROW: usize = 3;
/// The greatest height of a row that a file can hold, in pixels. The window has a lower limit of its own.
const TALLEST: f64 = 10_000.0;
/// What all of the width counts as. Whole numbers keep a share the same through a file.
const WHOLE: f64 = 10_000.0;

/// Rows of up to three boxes, each with its own tabs, and the sizes of those rows. Only the rows go into a file with
/// it, in the form that older versions read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Layout<T = Metric> {
  rows: Vec<Vec<Vec<T>>>,
  /// One for each row.
  sizes: Vec<Size>,
}

impl<T> Layout<T> {
  /// Rows of the normal size.
  fn plain(rows: Vec<Vec<Vec<T>>>) -> Self {
    Self {
      sizes: vec![Size::default(); rows.len()],
      rows,
    }
  }
}

impl<T: Copy + Eq> Layout<T> {
  /// Whether each of these sizes belongs to a row here, with nothing left out or changed.
  pub(crate) fn fits(&self, sizes: &[SavedSize<T>]) -> bool {
    self.clone().with_sizes(sizes).sizes() == sizes
  }

  /// Moves a tab to a place on a box, or returns nothing when it cannot go there.
  pub fn moved(&self, tab: T, onto: T, place: Place<T>) -> Option<Self> {
    let (from, to) = (self.find(tab)?, self.find(onto)?);
    let is_alone = self.rows[from.0][from.1].len() == 1;
    let is_side = matches!(place, Place::Left | Place::Right);
    let is_full = self.rows[to.0].len() >= ROW && !(is_alone && from.0 == to.0);
    if (from == to && is_alone) || (is_side && is_full) {
      return None;
    }
    if matches!(place, Place::After(anchor) | Place::Before(anchor) if anchor == tab) {
      return None;
    }
    let mut rows: Vec<_> = self.rows.iter().zip(&self.sizes).map(Row::new).collect();
    // A box that only changes its place in the row takes its width along.
    let share = rows[from.0].boxes[from.1].1.filter(|_| is_alone && from.0 == to.0);
    rows[from.0].boxes[from.1].0.retain(|other| *other != tab);
    let graph = &mut rows[to.0].boxes[to.1].0;
    let spot = |graph: &[T], anchor| graph.iter().position(|other| *other == anchor).unwrap_or(graph.len());
    match place {
      Place::Above => rows.insert(to.0, Row::with(tab)),
      Place::After(anchor) => graph.insert((spot(graph, anchor) + 1).min(graph.len()), tab),
      Place::Before(anchor) => graph.insert(spot(graph, anchor), tab),
      Place::Below => rows.insert(to.0 + 1, Row::with(tab)),
      Place::Left => rows[to.0].boxes.insert(to.1, (vec![tab], share)),
      Place::Right => rows[to.0].boxes.insert(to.1 + 1, (vec![tab], share)),
      Place::Tabs => graph.push(tab),
    }
    let (rows, sizes) = rows.into_iter().filter_map(Row::close).unzip();
    Some(Self {
      rows,
      sizes,
    })
  }

  /// The height of a row in pixels, if it is not the normal one.
  pub fn height(&self, row: usize) -> Option<u32> {
    self.sizes.get(row)?.height
  }

  pub fn rows(&self) -> &[Vec<Vec<T>>] {
    &self.rows
  }

  /// How much of the width each box of a row has, or nothing when they share it evenly. They need not add up to one. A
  /// box alone in its row has one when it takes only half of the width.
  pub fn shares(&self, row: usize) -> Option<Vec<f32>> {
    let shares = &self.sizes.get(row)?.shares;
    (!shares.is_empty()).then(|| shares.iter().map(|share| of_one(*share) as f32).collect())
  }

  /// The sizes as a file keeps them. Every row is there when one has a size, so that a reader can tell a tab that moved
  /// from one that is new.
  pub(crate) fn sizes(&self) -> Vec<SavedSize<T>> {
    if self.sizes.iter().all(|size| *size == Size::default()) {
      return Vec::new();
    }
    let rows = self.rows.iter().zip(&self.sizes);
    let saved = rows.map(|(row, size)| SavedSize {
      height: size.height,
      row: row.clone(),
      shares: size.shares.clone(),
    });
    saved.collect()
  }

  /// Gives a row this height in pixels, or the normal one.
  pub fn with_height(mut self, row: usize, height: Option<f32>) -> Self {
    if let Some(size) = self.sizes.get_mut(row) {
      size.height = height.and_then(|height| to_height(f64::from(height)));
    }
    self
  }

  /// Shares the width of a row out among its boxes. Shares that do not fit the row make the widths even.
  pub fn with_shares(mut self, row: usize, shares: &[f32]) -> Self {
    if let Some(size) = self.sizes.get_mut(row) {
      let shares: Option<Vec<_>> = shares.iter().map(|share| to_share(f64::from(*share))).collect();
      size.shares = shares
        .filter(|shares| shares.len() == self.rows[row].len())
        .unwrap_or_default();
    }
    self
  }

  /// Takes each size whose row still holds the same boxes.
  pub(crate) fn with_sizes(mut self, saved: &[SavedSize<T>]) -> Self {
    let is_new = |tab: &T| {
      !saved
        .iter()
        .flat_map(|size| size.row.iter().flatten())
        .any(|other| other == tab)
    };
    let fits = |row: &[Vec<T>], size: &SavedSize<T>| {
      row.len() == size.row.len()
        && row.iter().zip(&size.row).all(|(tabs, saved)| {
          saved.iter().all(|tab| tabs.contains(tab)) && tabs.iter().all(|tab| saved.contains(tab) || is_new(tab))
        })
    };
    for (row, size) in self.rows.iter().zip(&mut self.sizes) {
      *size = saved
        .iter()
        .find(|saved| fits(row, saved))
        .map_or_else(Size::default, |saved| Size {
          height: saved.height,
          shares: saved.shares.clone(),
        });
    }
    self
  }

  fn find(&self, tab: T) -> Option<(usize, usize)> {
    self.rows.iter().enumerate().find_map(|(row, graphs)| {
      let graph = graphs.iter().position(|graph| graph.contains(&tab))?;
      Some((row, graph))
    })
  }
}

impl Layout {
  /// All graphs in one box of the normal size. Mako started with it up to 26.12.4.
  pub(crate) fn in_one_box() -> Self {
    Self::plain(vec![vec![Metric::ALL.to_vec()]])
  }
}

impl Layout<Panel> {
  /// Pair the shown panels as on a wide page. One that is left over joins the pair before it, on the same side of the
  /// list. Hidden panels keep a row without taking a place in a pair.
  pub fn first(order: &[Panel], shown: &[Panel]) -> Self {
    let mut rows: Vec<Vec<Vec<Panel>>> = Vec::new();
    let (mut open, mut pair) = (None, None);
    let close = |rows: &mut Vec<Vec<Vec<Panel>>>, open: Option<usize>, pair: Option<usize>| {
      if let Some((open, pair)) = open.zip(pair) {
        let left = rows.remove(open);
        rows[pair].extend(left);
      }
    };
    for &panel in order {
      if shown.contains(&panel) {
        if panel == Panel::Tasks {
          close(&mut rows, open.take(), pair.take());
        } else if let Some(index) = open.take() {
          rows[index].push(vec![panel]);
          pair = Some(index);
          continue;
        } else {
          open = Some(rows.len());
        }
      }
      rows.push(vec![vec![panel]]);
    }
    close(&mut rows, open, pair);
    Self::plain(rows)
  }

  /// Keeps each shown panel that is alone in its row at half of the width, as the page shows it at first. A list takes
  /// all of it.
  pub fn with_halves(mut self, shown: &[Panel]) -> Self {
    for (row, size) in self.rows.iter().zip(&mut self.sizes) {
      if let [tabs] = row.as_slice()
        && tabs.iter().any(|tab| shown.contains(tab) && *tab != Panel::Tasks)
      {
        size.shares = to_share(0.5).into_iter().collect();
      }
    }
    self
  }

  /// The rows without the panels of `Panel::LATER`, as an older Mako has them.
  pub(crate) fn without_later(&self) -> Self {
    let mut rows = self.rows.clone();
    for row in &mut rows {
      row
        .iter_mut()
        .for_each(|tabs| tabs.retain(|tab| !Panel::LATER.contains(tab)));
      row.retain(|tabs| !tabs.is_empty());
    }
    rows.retain(|row| !row.is_empty());
    Self::plain(rows)
  }

  /// Ignore names from newer versions and give each missing panel its own row. Those of `Panel::LATER` share one under
  /// Network.
  pub fn from_names(names: Vec<Vec<Vec<String>>>) -> Option<Self> {
    let mut rows = Vec::new();
    let mut missing = Panel::ALL.to_vec();
    for row in names {
      if !(1..=ROW).contains(&row.len()) {
        return None;
      }
      let mut boxes = Vec::new();
      for names in row {
        if names.is_empty() {
          return None;
        }
        let mut tabs = Vec::new();
        for name in names {
          let value = serde::de::value::StringDeserializer::<serde::de::value::Error>::new(name);
          if let Ok(panel) = Panel::deserialize(value) {
            let index = missing.iter().position(|other| *other == panel)?;
            tabs.push(missing.remove(index));
          }
        }
        if !tabs.is_empty() {
          boxes.push(tabs);
        }
      }
      if !boxes.is_empty() {
        rows.push(boxes);
      }
    }
    if rows.is_empty() {
      return None;
    }
    let (later, missing): (Vec<_>, Vec<_>) = missing.into_iter().partition(|panel| Panel::LATER.contains(panel));
    rows.extend(missing.into_iter().map(|panel| vec![vec![panel]]));
    if !later.is_empty() {
      let network = rows
        .iter()
        .position(|row| row.iter().flatten().any(|tab| *tab == Panel::Network));
      let under = network.map_or(rows.len(), |row| row + 1);
      rows.insert(under, later.into_iter().map(|panel| vec![panel]).collect());
    }
    Some(Self::plain(rows))
  }
}

impl Default for Layout {
  /// Each graph in a box of its own.
  fn default() -> Self {
    let rows: [&[Metric]; 3] = [
      &[Metric::Cpu, Metric::Memory],
      &[Metric::Gpu, Metric::Disk, Metric::Network],
      &[Metric::Latency, Metric::Load],
    ];
    let rows = rows.map(|row| row.iter().map(|metric| vec![*metric]).collect());
    Self::plain(rows.into())
      .with_height(0, Some(360.0))
      .with_shares(0, &[0.64, 0.36])
      .with_height(1, Some(210.0))
      .with_height(2, Some(210.0))
  }
}

impl<'de> Deserialize<'de> for Layout {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    Vec::<Vec<Vec<Metric>>>::deserialize(deserializer).map(Self::from)
  }
}

impl From<Layout> for Vec<Vec<Vec<Metric>>> {
  fn from(layout: Layout) -> Self {
    layout.rows
  }
}

impl From<Vec<Vec<Vec<Metric>>>> for Layout {
  /// Keep the user's rows and put each new tab beside its predecessor.
  fn from(mut rows: Vec<Vec<Vec<Metric>>>) -> Self {
    let mut missing = Metric::ALL.to_vec();
    if rows.is_empty()
      || rows
        .iter()
        .any(|row| !(1..=ROW).contains(&row.len()) || row.iter().any(Vec::is_empty))
    {
      return Self::default();
    }
    for tab in rows.iter().flatten().flatten() {
      let Some(index) = missing.iter().position(|other| other == tab) else {
        return Self::default();
      };
      missing.remove(index);
    }
    for (index, tab) in Metric::ALL.into_iter().enumerate() {
      if !missing.contains(&tab) {
        continue;
      }
      if index == 0 {
        rows[0][0].insert(0, tab);
      } else {
        let previous = Metric::ALL[index - 1];
        for graph in rows.iter_mut().flatten() {
          if let Some(index) = graph.iter().position(|other| *other == previous) {
            graph.insert(index + 1, tab);
            break;
          }
        }
      }
    }
    Self::plain(rows)
  }
}

impl<T: Serialize> Serialize for Layout<T> {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    self.rows.serialize(serializer)
  }
}

/// Where a tab lands on a box.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Place<T = Metric> {
  Above,
  After(T),
  Before(T),
  Below,
  Left,
  Right,
  /// At the end of its tabs.
  Tabs,
}

/// A size in a file, beside the row it was made for. Older versions and people change the rows and leave this alone.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SavedSize<T> {
  #[serde(skip_serializing_if = "Option::is_none")]
  height: Option<u32>,
  row: Vec<Vec<T>>,
  #[serde(serialize_with = "write_shares", skip_serializing_if = "Vec::is_empty")]
  shares: Vec<u16>,
}

impl<T: DeserializeOwned> SavedSize<T> {
  /// Leaves out names that this version does not know, and each size that makes no sense.
  fn new(raw: RawSize) -> Self {
    let boxes = raw.row.len();
    let row = raw.row.into_iter().map(|names| {
      let tabs = names.into_iter().filter_map(|name| {
        let name = serde::de::value::StringDeserializer::<serde::de::value::Error>::new(name);
        T::deserialize(name).ok()
      });
      tabs.collect::<Vec<_>>()
    });
    let row: Vec<_> = row.filter(|tabs| !tabs.is_empty()).collect();
    let height = raw.height.and_then(|height| match height {
      Lenient::Known(height) => to_height(height),
      Lenient::Other(_) => {
        log::warn!("A height of a row of graphs is no number. Mako uses the normal one.");
        None
      }
    });
    let shares: Option<Vec<_>> = raw.shares.and_then(|shares| match shares {
      Lenient::Known(shares) if shares.len() == boxes => shares.into_iter().map(to_share).collect(),
      _ => {
        log::warn!("The shares of a row of graphs do not fit its boxes. Mako shares the width out evenly.");
        None
      }
    });
    Self {
      height,
      // The widths that are left count for nothing without the box that is gone.
      shares: shares.filter(|_| row.len() == boxes).unwrap_or_default(),
      row,
    }
  }
}

#[derive(Deserialize)]
struct RawSize {
  height: Option<Lenient<f64>>,
  row: Vec<Vec<String>>,
  shares: Option<Lenient<Vec<f64>>>,
}

/// A row while a tab moves.
struct Row<T> {
  /// Each box with its share of the width.
  boxes: Vec<(Vec<T>, Option<u16>)>,
  /// How many boxes it had before.
  count: usize,
  height: Option<u32>,
}

impl<T: Clone> Row<T> {
  fn new((boxes, size): (&Vec<Vec<T>>, &Size)) -> Self {
    let shares = size.shares.iter().copied().map(Some).chain(std::iter::repeat(None));
    Self {
      boxes: boxes.iter().cloned().zip(shares).collect(),
      count: boxes.len(),
      height: size.height,
    }
  }

  fn with(tab: T) -> Self {
    Self {
      boxes: vec![(vec![tab], None)],
      count: 1,
      height: None,
    }
  }

  /// Drops the empty boxes, or the row when it has no other. Widths go back to even when a box came or went.
  fn close(self) -> Option<(Vec<Vec<T>>, Size)> {
    let left = self.boxes.into_iter().filter(|(tabs, _)| !tabs.is_empty());
    let (boxes, shares): (Vec<_>, Vec<_>) = left.unzip();
    let shares = shares.into_iter().collect::<Option<Vec<_>>>();
    let size = Size {
      height: self.height,
      shares: shares.filter(|_| boxes.len() == self.count).unwrap_or_default(),
    };
    (!boxes.is_empty()).then_some((boxes, size))
  }
}

/// How large a row is. The normal size has neither.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Size {
  height: Option<u32>,
  /// The share of the width of each box, out of [`WHOLE`].
  shares: Vec<u16>,
}

/// Reads the sizes of a layout, and leaves out what somebody damaged.
pub fn read_sizes<'de, D: Deserializer<'de>, T: DeserializeOwned>(
  deserializer: D,
) -> Result<Vec<SavedSize<T>>, D::Error> {
  let Lenient::Known(list) = Lenient::<Vec<Lenient<RawSize>>>::deserialize(deserializer)? else {
    log::warn!("The sizes of graphs in the settings are damaged. Mako uses the normal ones.");
    return Ok(Vec::new());
  };
  let sizes = list.into_iter().filter_map(|size| match size {
    Lenient::Known(raw) => Some(SavedSize::new(raw)),
    Lenient::Other(_) => {
      log::warn!("A size of graphs in the settings is damaged. Mako uses the normal one.");
      None
    }
  });
  Ok(sizes.collect())
}

fn of_one(share: u16) -> f64 {
  f64::from(share) / WHOLE
}

fn to_height(height: f64) -> Option<u32> {
  let height = height.round();
  if (1.0..=TALLEST).contains(&height) {
    return Some(height as u32);
  }
  log::warn!("{height} is no height of a row of graphs. Mako uses the normal one.");
  None
}

fn to_share(share: f64) -> Option<u16> {
  let whole = (share * WHOLE).round();
  if (1.0..=WHOLE).contains(&whole) {
    return Some(whole as u16);
  }
  log::warn!("{share} is no share of the width of a row of graphs. Mako shares it out evenly.");
  None
}

fn write_shares<S: Serializer>(shares: &[u16], serializer: S) -> Result<S::Ok, S::Error> {
  serializer.collect_seq(shares.iter().map(|share| of_one(*share)))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod layout {
    use Metric::{Cpu, Disk, Gpu, Latency, Load, Memory, Network};

    use super::*;

    mod default {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_every_graph_its_own_box_in_three_rows() {
        let layout = Layout::default();
        assert_eq!(
          layout.rows(),
          [
            vec![vec![Cpu], vec![Memory]],
            vec![vec![Gpu], vec![Disk], vec![Network]],
            vec![vec![Latency], vec![Load]]
          ]
        );
        assert_eq!(
          [0, 1, 2].map(|row| (layout.height(row), layout.shares(row))),
          [
            (Some(360), Some(vec![0.64, 0.36])),
            (Some(210), None),
            (Some(210), None)
          ]
        );
      }
    }

    mod from {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_missing_metrics_without_moving_other_tabs() {
        assert_eq!(
          Layout::from(vec![vec![vec![Gpu, Cpu, Disk, Network, Latency, Load]]]).rows(),
          [vec![vec![Gpu, Memory, Cpu, Disk, Network, Latency, Load]]]
        );
        assert_eq!(
          Layout::from(vec![vec![vec![Cpu, Gpu]], vec![vec![Memory, Disk]], vec![vec![Load]]]).rows(),
          [
            vec![vec![Cpu, Gpu]],
            vec![vec![Memory, Disk, Network, Latency]],
            vec![vec![Load]]
          ]
        );
        assert_eq!(
          Layout::from(vec![vec![vec![Disk], vec![Gpu]]]).rows(),
          [vec![vec![Cpu, Disk, Network, Latency, Load], vec![Gpu, Memory]]]
        );
      }

      #[test]
      fn it_falls_back_to_the_first_layout_when_the_rows_make_no_sense() {
        let kept = vec![
          vec![vec![Cpu, Gpu, Memory]],
          vec![vec![Disk], vec![Network, Latency, Load]],
        ];
        assert_eq!(Layout::from(kept.clone()).rows(), kept);
        let four = vec![vec![vec![Cpu, Gpu, Memory], vec![Disk], vec![Network], vec![Load]]];
        for wrong in [Vec::new(), vec![vec![vec![Cpu; 6]]], four] {
          assert_eq!(Layout::from(wrong), Layout::default());
        }
      }
    }

    mod moved {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_closes_a_graph_that_loses_its_last_tab() {
        let split = Layout::in_one_box().moved(Gpu, Cpu, Place::Below).unwrap();
        assert_eq!(
          split.rows(),
          [vec![vec![Cpu, Memory, Disk, Network, Latency, Load]], vec![vec![Gpu]]]
        );
        let merged = split.moved(Gpu, Load, Place::After(Cpu)).unwrap();
        assert_eq!(merged, Layout::in_one_box());
      }

      #[test]
      fn it_fits_three_graphs_in_a_row() {
        let full = Layout::in_one_box()
          .moved(Gpu, Cpu, Place::Right)
          .and_then(|layout| layout.moved(Memory, Cpu, Place::Left))
          .unwrap();
        assert_eq!(
          full.rows(),
          [vec![vec![Memory], vec![Cpu, Disk, Network, Latency, Load], vec![Gpu]]]
        );
        assert_eq!(full.moved(Disk, Gpu, Place::Right), None);
        let swapped = full.moved(Gpu, Memory, Place::Left).unwrap();
        assert_eq!(swapped.rows()[0][0], [Gpu]);
        assert_eq!(swapped.rows()[0].len(), 3);
      }

      #[test]
      fn it_keeps_the_sizes_of_rows_that_keep_their_boxes() {
        let layout = Layout::from(vec![
          vec![vec![Cpu, Gpu], vec![Memory], vec![Disk]],
          vec![vec![Network], vec![Latency]],
          vec![vec![Load]],
        ]);
        let layout = layout
          .with_height(0, Some(300.0))
          .with_shares(0, &[0.5, 0.3, 0.2])
          .with_height(1, Some(90.4))
          .with_shares(1, &[0.6, 0.4])
          .with_height(2, Some(700.0));
        let sizes = |tab, onto, place| {
          let moved = layout.moved(tab, onto, place).unwrap();
          let rows = 0..moved.rows().len();
          rows
            .map(|row| (moved.height(row), moved.shares(row)))
            .collect::<Vec<_>>()
        };
        let (first, second, third) = (
          (Some(300), Some(vec![0.5, 0.3, 0.2])),
          (Some(90), Some(vec![0.6, 0.4])),
          (Some(700), None),
        );
        let all = [first.clone(), second.clone(), third.clone()];
        // Inside a box, and between two boxes that both stay.
        assert_eq!(sizes(Cpu, Gpu, Place::After(Gpu)), all);
        assert_eq!(sizes(Gpu, Network, Place::Tabs), all);
        // A box that changes its place in the row takes its width along.
        let turned = (Some(300), Some(vec![0.2, 0.5, 0.3]));
        assert_eq!(sizes(Disk, Cpu, Place::Left), [turned, second.clone(), third.clone()]);
        // One that joins or leaves.
        assert_eq!(
          sizes(Cpu, Network, Place::Left),
          [first.clone(), (Some(90), None), third.clone()]
        );
        assert_eq!(
          sizes(Memory, Load, Place::Right),
          [(Some(300), None), second.clone(), third.clone()]
        );
        // A row that goes, and a new one.
        assert_eq!(sizes(Load, Network, Place::Tabs), [first.clone(), second.clone()]);
        assert_eq!(
          sizes(Load, Cpu, Place::Below),
          [first.clone(), (None, None), second.clone()]
        );
        assert_eq!(sizes(Cpu, Network, Place::Above), [first, (None, None), second, third]);
      }

      #[test]
      fn it_reorders_tabs_in_one_graph() {
        let layout = Layout::in_one_box();
        let moved = layout.moved(Cpu, Cpu, Place::After(Load)).unwrap();
        assert_eq!(moved.rows()[0][0], [Gpu, Memory, Disk, Network, Latency, Load, Cpu]);
        assert_eq!(moved.moved(Cpu, Gpu, Place::Before(Gpu)), Some(layout.clone()));
        assert_eq!(layout.moved(Cpu, Cpu, Place::Before(Cpu)), None);
      }
    }

    mod with_sizes {
      use pretty_assertions::assert_eq;

      use super::*;

      fn rows() -> Vec<Vec<Vec<Metric>>> {
        vec![
          vec![vec![Cpu, Gpu], vec![Memory]],
          vec![vec![Disk, Network, Latency], vec![Load]],
        ]
      }

      fn saved() -> Vec<SavedSize<Metric>> {
        let layout = Layout::from(rows())
          .with_height(0, Some(300.0))
          .with_height(1, Some(400.0));
        layout.with_shares(1, &[0.6, 0.4]).sizes()
      }

      fn heights(rows: Vec<Vec<Vec<Metric>>>, saved: &[SavedSize<Metric>]) -> Vec<Option<u32>> {
        let layout = Layout::from(rows).with_sizes(saved);
        (0..layout.rows().len()).map(|row| layout.height(row)).collect()
      }

      #[test]
      fn it_finds_a_row_at_another_place_and_leaves_out_one_that_changed() {
        let saved = saved();
        assert_eq!(heights(rows(), &saved), [Some(300), Some(400)]);
        let mut turned = rows();
        turned.reverse();
        turned[0][0].reverse();
        assert_eq!(heights(turned, &saved), [Some(400), Some(300)]);
        let mut moved = rows();
        let network = moved[1][0].remove(1);
        moved[0][1].push(network);
        assert_eq!(heights(moved, &saved), [None, None]);
        let mut split = rows();
        let gpu = split[0][0].remove(1);
        split.push(vec![vec![gpu]]);
        assert_eq!(heights(split, &saved), [None, Some(400), None]);
        assert_eq!(heights(vec![vec![Metric::ALL.to_vec()]], &saved), [None]);
      }

      #[test]
      fn it_takes_a_row_that_got_a_metric_of_a_later_version() {
        let mut saved = saved();
        for tabs in saved.iter_mut().flat_map(|size| &mut size.row) {
          tabs.retain(|tab| *tab != Latency);
        }
        assert_eq!(heights(rows(), &saved), [Some(300), Some(400)]);
      }
    }
  }

  mod saved_size {
    use super::*;

    mod new {
      use pretty_assertions::assert_eq;

      use super::*;

      fn read(source: &str) -> Vec<SavedSize<Panel>> {
        read_sizes(source.parse::<toml_edit::de::ValueDeserializer>().unwrap()).unwrap()
      }

      #[test]
      fn it_leaves_out_only_the_size_that_makes_no_sense() {
        let good = "{ row = [['cpu'], ['gpu']], height = 300, shares = [0.75, 0.25] }";
        let expected = &read(&format!("[{good}]"))[0];
        assert_eq!((expected.height, &expected.shares[..]), (Some(300), &[7500, 2500][..]));
        for bad in ["'tall'", "nan", "inf", "-inf", "0", "-5", "1e9", "[300]", "true"] {
          let sizes = read(&format!("[{}, {good}]", good.replace("300", bad)));
          assert_eq!((sizes[0].height, &sizes[0].shares), (None, &expected.shares), "{bad}");
          assert_eq!(&sizes[1], expected, "{bad}");
        }
        for bad in [
          "0.75",
          "['wide', 0.25]",
          "[nan, 0.25]",
          "[0, 1]",
          "[-0.5, 0.5]",
          "[40, 0.5]",
          "[1]",
          "[0.5, 0.3, 0.2]",
          "[]",
        ] {
          let sizes = read(&format!("[{}, {good}]", good.replace("[0.75, 0.25]", bad)));
          assert_eq!((sizes[0].height, sizes[0].shares.len()), (Some(300), 0), "{bad}");
          assert_eq!(&sizes[1], expected, "{bad}");
        }
        assert_eq!(
          &read(&format!("[7, {{ height = 4 }}, {good}]"))[..],
          std::slice::from_ref(expected)
        );
        for bad in ["4", "'none'", "{ a = 1 }", "[]"] {
          assert!(read(bad).is_empty(), "{bad}");
        }
      }
    }
  }

  mod panel_layout {
    use Panel::{Cpu, Gpu, Latency, Load, Memory, Network, Storage, Tasks};

    use super::*;

    mod first {
      use pretty_assertions::assert_eq;

      use super::*;

      fn alone(rows: &[&[Panel]]) -> Vec<Vec<Vec<Panel>>> {
        let boxes = rows.iter().map(|row| row.iter().map(|panel| vec![*panel]).collect());
        boxes.collect()
      }

      /// The rows of the first order with some panels hidden.
      fn rows(hidden: &[Panel]) -> Vec<Vec<Vec<Panel>>> {
        let shown: Vec<_> = Panel::ALL.into_iter().filter(|panel| !hidden.contains(panel)).collect();
        Layout::first(&Panel::FIRST, &shown).rows
      }

      #[test]
      fn it_joins_what_is_left_over_to_the_pair_before_it() {
        assert_eq!(
          rows(&[Gpu, Latency]),
          alone(&[&[Cpu, Memory], &[Gpu], &[Storage, Network, Load], &[Latency], &[Tasks]])
        );
        assert_eq!(
          rows(&[Memory, Storage, Network, Latency]),
          alone(&[
            &[Cpu, Gpu, Load],
            &[Memory],
            &[Storage],
            &[Network],
            &[Latency],
            &[Tasks]
          ])
        );
        // With no pair before it, it stays alone.
        let hidden = [Cpu, Gpu, Memory, Storage, Latency, Load, Tasks];
        assert!(rows(&hidden).iter().all(|row| row.len() == 1));
      }

      #[test]
      fn it_keeps_each_hidden_panel_in_its_place_without_counting_it() {
        for (hidden, expected) in [
          (
            Cpu,
            [
              &[Cpu][..],
              &[Gpu, Memory],
              &[Storage, Network],
              &[Latency, Load],
              &[Tasks],
            ],
          ),
          (
            Gpu,
            [&[Cpu, Memory], &[Gpu], &[Storage, Network], &[Latency, Load], &[Tasks]],
          ),
          (
            Memory,
            [&[Cpu, Gpu], &[Memory], &[Storage, Network], &[Latency, Load], &[Tasks]],
          ),
          (
            Storage,
            [&[Cpu, Gpu], &[Memory, Network], &[Storage], &[Latency, Load], &[Tasks]],
          ),
          (
            Network,
            [&[Cpu, Gpu], &[Memory, Storage], &[Network], &[Latency, Load], &[Tasks]],
          ),
          (
            Latency,
            [&[Cpu, Gpu], &[Memory, Storage], &[Network, Load], &[Latency], &[Tasks]],
          ),
          (
            Load,
            [&[Cpu, Gpu], &[Memory, Storage], &[Network, Latency], &[Load], &[Tasks]],
          ),
        ] {
          assert_eq!(rows(&[hidden]), alone(&expected), "{hidden:?}");
        }
        assert_eq!(rows(&[Tasks]), rows(&[]));
        assert_eq!(rows(&Panel::ALL), Panel::FIRST.map(|panel| vec![vec![panel]]));
      }

      #[test]
      fn it_starts_a_new_row_on_each_side_of_tasks() {
        assert_eq!(
          rows(&[]),
          alone(&[&[Cpu, Gpu], &[Memory, Storage], &[Network, Latency, Load], &[Tasks]])
        );
        let order = [Gpu, Tasks, Network, Latency, Load, Memory, Storage, Cpu];
        assert_eq!(
          Layout::first(&order, &Panel::ALL).rows(),
          alone(&[&[Gpu], &[Tasks], &[Network, Latency], &[Load, Memory], &[Storage, Cpu]])
        );
        // What is left over joins no row on the other side of the list.
        let order = [Cpu, Gpu, Tasks, Memory];
        assert_eq!(
          Layout::first(&order, &Panel::ALL).rows(),
          alone(&[&[Cpu, Gpu], &[Tasks], &[Memory]])
        );
      }
    }

    mod from_names {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_drops_unknown_names_and_adds_missing_panels_in_order() {
        let layout = Layout::from_names(vec![
          vec![vec!["new".into()]],
          vec![
            vec!["tasks".into(), "new".into()],
            vec!["new".into()],
            vec!["gpu".into()],
          ],
        ])
        .unwrap();
        assert_eq!(
          layout.rows(),
          [
            vec![vec![Tasks], vec![Gpu]],
            vec![vec![Cpu]],
            vec![vec![Memory]],
            vec![vec![Storage]],
            vec![vec![Network]],
            vec![vec![Latency], vec![Load]]
          ]
        );
        assert_eq!(
          layout.moved(Cpu, Gpu, Place::Left).unwrap().rows()[0],
          [vec![Tasks], vec![Cpu], vec![Gpu]]
        );
      }

      #[test]
      fn it_puts_latency_and_load_under_the_row_with_network() {
        let read = |rows: &[&[&[&str]]]| {
          let names = rows.iter().map(|row| {
            let boxes = row.iter().map(|tabs| tabs.iter().map(|&tab| tab.to_owned()).collect());
            boxes.collect()
          });
          Layout::from_names(names.collect()).unwrap().rows
        };
        assert_eq!(
          read(&[
            &[&["cpu"], &["gpu", "network"]],
            &[&["tasks"]],
            &[&["memory"], &["storage"]]
          ]),
          [
            vec![vec![Cpu], vec![Gpu, Network]],
            vec![vec![Latency], vec![Load]],
            vec![vec![Tasks]],
            vec![vec![Memory], vec![Storage]]
          ]
        );
        // One that the file has stays where it is.
        assert_eq!(
          read(&[
            &[&["load", "cpu"], &["gpu"]],
            &[&["network"]],
            &[&["memory"], &["storage"], &["tasks"]]
          ]),
          [
            vec![vec![Load, Cpu], vec![Gpu]],
            vec![vec![Network]],
            vec![vec![Latency]],
            vec![vec![Memory], vec![Storage], vec![Tasks]]
          ]
        );
      }

      #[test]
      fn it_rejects_empty_duplicate_and_oversize_rows() {
        let cpu = vec!["cpu".to_owned()];
        for rows in [
          vec![],
          vec![vec![vec!["new".into()]]],
          vec![vec![], vec![cpu.clone()]],
          vec![vec![cpu.clone(), vec![]]],
          vec![vec![cpu.clone()], vec![cpu.clone()]],
          vec![vec![cpu, vec!["new".into()], vec!["gpu".into()], vec!["tasks".into()]]],
        ] {
          assert_eq!(Layout::from_names(rows), None);
        }
      }
    }

    mod moved {
      use pretty_assertions::assert_eq;

      use super::*;

      fn layout() -> Layout<Panel> {
        Layout::plain(vec![
          vec![vec![Cpu, Gpu], vec![Memory], vec![Storage]],
          vec![vec![Network]],
          vec![vec![Tasks]],
        ])
      }

      fn full() -> Layout<Panel> {
        let mut layout = layout();
        layout.rows.push(vec![vec![Latency], vec![Load]]);
        Layout::plain(layout.rows)
      }

      #[test]
      fn it_keeps_each_panel_once_and_fits_every_row() {
        for tab in Panel::ALL {
          for onto in Panel::ALL {
            for place in [
              Place::Above,
              Place::After(onto),
              Place::Before(onto),
              Place::Below,
              Place::Left,
              Place::Right,
              Place::Tabs,
            ] {
              if let Some(result) = full().moved(tab, onto, place) {
                let panels: Vec<_> = result.rows().iter().flatten().flatten().copied().collect();
                assert_eq!(panels.len(), Panel::ALL.len());
                assert!(Panel::ALL.iter().all(|panel| panels.contains(panel)));
                assert!(
                  result
                    .rows()
                    .iter()
                    .all(|row| (1..=3).contains(&row.len()) && row.iter().all(|tabs| !tabs.is_empty()))
                );
              }
            }
          }
        }
      }

      #[test]
      fn it_moves_between_rows_and_boxes() {
        let first = vec![vec![Cpu, Gpu], vec![Memory], vec![Storage]];
        let tasks = vec![vec![Tasks]];
        let net = vec![vec![Network]];
        let moved = |place| layout().moved(Tasks, Network, place).unwrap().rows;
        assert_eq!(moved(Place::Above), [first.clone(), tasks.clone(), net.clone()]);
        assert_eq!(moved(Place::Below), [first.clone(), net.clone(), tasks.clone()]);
        assert_eq!(moved(Place::Left), [first.clone(), vec![vec![Tasks], vec![Network]]]);
        assert_eq!(moved(Place::Right), [first, vec![vec![Network], vec![Tasks]]]);
        assert_eq!(
          layout().moved(Storage, Cpu, Place::Left).unwrap().rows(),
          [vec![vec![Storage], vec![Cpu, Gpu], vec![Memory]], net, tasks]
        );
      }

      #[test]
      fn it_moves_between_tabs_and_along_a_bar() {
        let moved = |place| layout().moved(Tasks, Cpu, place).unwrap().rows;
        let expected = |tabs| vec![vec![tabs, vec![Memory], vec![Storage]], vec![vec![Network]]];
        assert_eq!(moved(Place::Before(Cpu)), expected(vec![Tasks, Cpu, Gpu]));
        assert_eq!(moved(Place::After(Cpu)), expected(vec![Cpu, Tasks, Gpu]));
        assert_eq!(moved(Place::Tabs), expected(vec![Cpu, Gpu, Tasks]));
        assert_eq!(
          layout().moved(Cpu, Gpu, Place::After(Gpu)).unwrap().rows(),
          [
            vec![vec![Gpu, Cpu], vec![Memory], vec![Storage]],
            vec![vec![Network]],
            vec![vec![Tasks]]
          ]
        );
      }

      #[test]
      fn it_refuses_self_drops_and_a_fourth_box() {
        assert_eq!(layout().moved(Tasks, Tasks, Place::Tabs), None);
        for place in [Place::Before(Cpu), Place::After(Cpu)] {
          assert_eq!(layout().moved(Cpu, Gpu, place), None);
        }
        for place in [Place::Left, Place::Right] {
          assert_eq!(layout().moved(Tasks, Memory, place), None);
          assert_eq!(layout().moved(Gpu, Memory, place), None);
        }
      }
    }

    mod with_halves {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_halves_only_a_shown_panel_that_is_alone() {
        let shown = [Cpu, Tasks];
        let layout = Layout::first(&Panel::FIRST, &shown).with_halves(&shown);
        let shares: Vec<_> = layout
          .rows()
          .iter()
          .zip(0..)
          .map(|(row, at)| (row.len(), layout.shares(at)))
          .collect();
        assert_eq!(
          shares,
          [
            (1, Some(vec![0.5])),
            (1, None),
            (1, None),
            (1, None),
            (1, None),
            (1, None),
            (1, None),
            (1, None)
          ]
        );
        // A panel that comes beside it takes half of the row, as anywhere.
        let moved = layout.moved(Network, Cpu, Place::Left).unwrap();
        assert_eq!((moved.rows()[0].len(), moved.shares(0)), (2, None));
      }
    }
  }
}
