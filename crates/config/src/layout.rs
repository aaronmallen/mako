use mako_model::Metric;
use serde::{Deserialize, Deserializer, Serialize};

use crate::Panel;

/// How many boxes fit side by side.
const ROW: usize = 3;

/// Rows of up to three boxes, each with its own tabs.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Layout<T = Metric>(Vec<Vec<Vec<T>>>);

impl<T: Copy + Eq> Layout<T> {
  /// Moves a tab to a place on a box, or returns nothing when it cannot go there.
  pub fn moved(&self, tab: T, onto: T, place: Place<T>) -> Option<Self> {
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
    let spot = |graph: &[T], anchor| graph.iter().position(|other| *other == anchor).unwrap_or(graph.len());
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

  pub fn rows(&self) -> &[Vec<Vec<T>>] {
    &self.0
  }

  fn find(&self, tab: T) -> Option<(usize, usize)> {
    self.0.iter().enumerate().find_map(|(row, graphs)| {
      let graph = graphs.iter().position(|graph| graph.contains(&tab))?;
      Some((row, graph))
    })
  }
}

impl Layout<Panel> {
  /// Pair the shown panels as on a wide page. Hidden panels keep a row without taking a place in a pair.
  pub fn first(order: &[Panel], shown: &[Panel]) -> Self {
    let mut rows: Vec<Vec<Vec<Panel>>> = Vec::new();
    let mut open: Option<usize> = None;
    for &panel in order {
      if shown.contains(&panel) {
        if panel == Panel::Tasks {
          open = None;
        } else if let Some(index) = open.take() {
          rows[index].push(vec![panel]);
          continue;
        } else {
          open = Some(rows.len());
        }
      }
      rows.push(vec![vec![panel]]);
    }
    Self(rows)
  }

  /// Ignore names from newer versions and give each missing panel its own row.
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
    rows.extend(missing.into_iter().map(|panel| vec![vec![panel]]));
    Some(Self(rows))
  }
}

impl Default for Layout {
  fn default() -> Self {
    Self(vec![vec![Metric::ALL.to_vec()]])
  }
}

impl<'de> Deserialize<'de> for Layout {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    Vec::<Vec<Vec<Metric>>>::deserialize(deserializer).map(Self::from)
  }
}

impl From<Layout> for Vec<Vec<Vec<Metric>>> {
  fn from(layout: Layout) -> Self {
    layout.0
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
    Self(rows)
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

#[cfg(test)]
mod tests {
  use super::*;

  mod layout {
    use Metric::{Cpu, Disk, Gpu, Latency, Load, Memory, Network};

    use super::*;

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
      fn it_falls_back_to_one_graph_when_the_rows_make_no_sense() {
        let kept = vec![
          vec![vec![Cpu, Gpu, Memory]],
          vec![vec![Disk], vec![Network, Latency, Load]],
        ];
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
          [vec![vec![Cpu, Memory, Disk, Network, Latency, Load]], vec![vec![Gpu]]]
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
          [vec![vec![Memory], vec![Cpu, Disk, Network, Latency, Load], vec![Gpu]]]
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
        assert_eq!(moved.rows()[0][0], [Gpu, Memory, Disk, Network, Latency, Load, Cpu]);
        assert_eq!(moved.moved(Cpu, Gpu, Place::Before(Gpu)), Some(layout.clone()));
        assert_eq!(layout.moved(Cpu, Cpu, Place::Before(Cpu)), None);
      }
    }
  }

  mod panel_layout {
    use Panel::{Cpu, Gpu, Memory, Network, Storage, Tasks};

    use super::*;

    mod first {
      use pretty_assertions::assert_eq;

      use super::*;

      fn rows(hidden: &[Panel]) -> Vec<Vec<Vec<Panel>>> {
        let shown: Vec<_> = Panel::ALL.into_iter().filter(|panel| !hidden.contains(panel)).collect();
        Layout::first(&Panel::ALL, &shown).0
      }

      #[test]
      fn it_keeps_hidden_panels_in_order_without_counting_them_in_pairs() {
        assert_eq!(
          rows(&[Cpu]),
          [
            vec![vec![Cpu]],
            vec![vec![Gpu], vec![Memory]],
            vec![vec![Storage], vec![Network]],
            vec![vec![Tasks]]
          ]
        );
        assert_eq!(
          rows(&[Gpu]),
          [
            vec![vec![Cpu], vec![Memory]],
            vec![vec![Gpu]],
            vec![vec![Storage], vec![Network]],
            vec![vec![Tasks]]
          ]
        );
        assert_eq!(
          rows(&[Tasks]),
          [
            vec![vec![Cpu], vec![Gpu]],
            vec![vec![Memory], vec![Storage]],
            vec![vec![Network]],
            vec![vec![Tasks]]
          ]
        );
        assert_eq!(
          rows(&Panel::ALL),
          [
            vec![vec![Cpu]],
            vec![vec![Gpu]],
            vec![vec![Memory]],
            vec![vec![Storage]],
            vec![vec![Network]],
            vec![vec![Tasks]]
          ]
        );
      }

      #[test]
      fn it_starts_a_new_row_on_each_side_of_tasks() {
        assert_eq!(
          rows(&[]),
          [
            vec![vec![Cpu], vec![Gpu]],
            vec![vec![Memory], vec![Storage]],
            vec![vec![Network]],
            vec![vec![Tasks]]
          ]
        );
        let order = [Gpu, Tasks, Network, Memory, Storage, Cpu];
        assert_eq!(
          Layout::first(&order, &Panel::ALL).rows(),
          [
            vec![vec![Gpu]],
            vec![vec![Tasks]],
            vec![vec![Network], vec![Memory]],
            vec![vec![Storage], vec![Cpu]]
          ]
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
            vec![vec![Network]]
          ]
        );
        assert_eq!(
          layout.moved(Cpu, Gpu, Place::Left).unwrap().rows()[0],
          [vec![Tasks], vec![Cpu], vec![Gpu]]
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
        Layout(vec![
          vec![vec![Cpu, Gpu], vec![Memory], vec![Storage]],
          vec![vec![Network]],
          vec![vec![Tasks]],
        ])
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
              if let Some(result) = layout().moved(tab, onto, place) {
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
        let moved = |place| layout().moved(Tasks, Network, place).unwrap().0;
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
        let moved = |place| layout().moved(Tasks, Cpu, place).unwrap().0;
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
  }
}
