use mako_model::Metric;
use serde::{Deserialize, Serialize};

/// How many graphs fit side by side.
const ROW: usize = 3;

/// The graphs of the overview: rows of up to three, each with its own metric tabs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(from = "Vec<Vec<Vec<Metric>>>", into = "Vec<Vec<Vec<Metric>>>")]
pub struct Layout(Vec<Vec<Vec<Metric>>>);

impl Layout {
  /// Moves a tab to a place on the graph that holds another tab, or returns nothing when it cannot go there.
  pub fn moved(&self, tab: Metric, onto: Metric, place: Place) -> Option<Self> {
    let (from, to) = (self.find(tab)?, self.find(onto)?);
    let mut rows = self.0.clone();
    let is_alone = rows[from.0][from.1].len() == 1;
    let is_side = matches!(place, Place::Left | Place::Right);
    let is_full = rows[to.0].len() >= ROW && !(is_alone && from.0 == to.0);
    if (from == to && is_alone) || (is_side && is_full) {
      return None;
    }
    if matches!(place, Place::After(anchor) | Place::Before(anchor) if anchor == tab) {
      return None;
    }
    rows[from.0][from.1].retain(|other| *other != tab);
    let graph = &mut rows[to.0][to.1];
    let spot = |graph: &[Metric], anchor| graph.iter().position(|other| *other == anchor).unwrap_or(graph.len());
    match place {
      Place::Above => rows.insert(to.0, vec![vec![tab]]),
      Place::After(anchor) => graph.insert((spot(graph, anchor) + 1).min(graph.len()), tab),
      Place::Before(anchor) => graph.insert(spot(graph, anchor), tab),
      Place::Below => rows.insert(to.0 + 1, vec![vec![tab]]),
      Place::Left => rows[to.0].insert(to.1, vec![tab]),
      Place::Right => rows[to.0].insert(to.1 + 1, vec![tab]),
      Place::Tabs => graph.push(tab),
    }
    for row in &mut rows {
      row.retain(|graph| !graph.is_empty());
    }
    rows.retain(|row| !row.is_empty());
    Some(Self(rows))
  }

  pub fn rows(&self) -> &[Vec<Vec<Metric>>] {
    &self.0
  }

  fn find(&self, tab: Metric) -> Option<(usize, usize)> {
    self.0.iter().enumerate().find_map(|(row, graphs)| {
      let graph = graphs.iter().position(|graph| graph.contains(&tab))?;
      Some((row, graph))
    })
  }
}

impl Default for Layout {
  fn default() -> Self {
    Self(vec![vec![Metric::ALL.to_vec()]])
  }
}

impl From<Layout> for Vec<Vec<Vec<Metric>>> {
  fn from(layout: Layout) -> Self {
    layout.0
  }
}

impl From<Vec<Vec<Vec<Metric>>>> for Layout {
  /// Falls back to one graph when a metric is missing or there twice, or when a row does not fit.
  fn from(rows: Vec<Vec<Vec<Metric>>>) -> Self {
    let tabs: Vec<Metric> = rows.iter().flatten().flatten().copied().collect();
    let has_each = tabs.len() == Metric::ALL.len() && Metric::ALL.iter().all(|metric| tabs.contains(metric));
    let fits = rows
      .iter()
      .all(|row| (1..=ROW).contains(&row.len()) && row.iter().all(|graph| !graph.is_empty()));
    if has_each && fits { Self(rows) } else { Self::default() }
  }
}

/// Where a tab lands on a graph.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Place {
  Above,
  After(Metric),
  Before(Metric),
  Below,
  Left,
  Right,
  /// At the end of its tabs.
  Tabs,
}

#[cfg(test)]
mod tests {
  use super::*;

  mod layout {
    use Metric::{Cpu, Disk, Gpu, Load, Memory, Network};

    use super::*;

    mod from {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_falls_back_to_one_graph_when_the_rows_make_no_sense() {
        let kept = vec![vec![vec![Cpu, Gpu, Memory]], vec![vec![Disk], vec![Network, Load]]];
        assert_eq!(Layout::from(kept.clone()).rows(), kept);
        let four = vec![vec![vec![Cpu, Gpu, Memory], vec![Disk], vec![Network], vec![Load]]];
        for wrong in [Vec::new(), vec![vec![vec![Cpu]]], vec![vec![vec![Cpu; 6]]], four] {
          assert_eq!(Layout::from(wrong), Layout::default());
        }
      }
    }

    mod moved {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_closes_a_graph_that_loses_its_last_tab() {
        let split = Layout::default().moved(Gpu, Cpu, Place::Below).unwrap();
        assert_eq!(
          split.rows(),
          [vec![vec![Cpu, Memory, Disk, Network, Load]], vec![vec![Gpu]]]
        );
        let merged = split.moved(Gpu, Load, Place::After(Cpu)).unwrap();
        assert_eq!(merged, Layout::default());
      }

      #[test]
      fn it_fits_three_graphs_in_a_row() {
        let full = Layout::default()
          .moved(Gpu, Cpu, Place::Right)
          .and_then(|layout| layout.moved(Memory, Cpu, Place::Left))
          .unwrap();
        assert_eq!(
          full.rows(),
          [vec![vec![Memory], vec![Cpu, Disk, Network, Load], vec![Gpu]]]
        );
        assert_eq!(full.moved(Disk, Gpu, Place::Right), None);
        let swapped = full.moved(Gpu, Memory, Place::Left).unwrap();
        assert_eq!(swapped.rows()[0][0], [Gpu]);
        assert_eq!(swapped.rows()[0].len(), 3);
      }

      #[test]
      fn it_reorders_tabs_in_one_graph() {
        let layout = Layout::default();
        let moved = layout.moved(Cpu, Cpu, Place::After(Load)).unwrap();
        assert_eq!(moved.rows()[0][0], [Gpu, Memory, Disk, Network, Load, Cpu]);
        assert_eq!(moved.moved(Cpu, Gpu, Place::Before(Gpu)), Some(layout.clone()));
        assert_eq!(layout.moved(Cpu, Cpu, Place::Before(Cpu)), None);
      }
    }
  }
}
