//! What the pointer and the keyboard are on. The graphs, the legend and the table of hosts all read it here.

use mako_model::Metric;

use crate::tip::Pointer;

/// A part of Overview that the pointer can be on.
#[derive(Debug, PartialEq)]
pub enum Place {
  /// The entry of a host in the legend.
  Entry(String),
  Graph(Pointer),
  /// The row of a host in the table.
  Row(String),
}

#[derive(Default)]
pub struct Pointing {
  /// The host whose entry or row has the keyboard.
  pub keyboard: Option<String>,
  /// What the graph that the pointer was last over shows.
  pub metric: Metric,
  pub pointer: Option<Place>,
}

impl Pointing {
  /// Where the pointer is on a graph.
  pub fn graph(&self) -> Option<Pointer> {
    match self.pointer {
      Some(Place::Graph(pointer)) => Some(pointer),
      _ => None,
    }
  }

  /// The host that the pointer is on, or else the keyboard.
  pub fn host(&self) -> Option<&str> {
    match &self.pointer {
      Some(Place::Entry(name) | Place::Row(name)) => Some(name),
      _ => self.keyboard.as_deref(),
    }
  }

  /// Takes in that the pointer came to a place or left it. It can be on the next one before it leaves the last.
  pub fn hover(&mut self, place: Place, is_over: bool) {
    if is_over {
      self.pointer = Some(place);
    } else {
      self.pointer.take_if(|last| *last == place);
    }
  }

  pub const fn is_on_row(&self) -> bool {
    matches!(self.pointer, Some(Place::Row(_)))
  }

  /// Takes in that the pointer left the graph of this metric.
  pub fn leave_graph(&mut self, metric: Metric) {
    if self.metric == metric {
      self.pointer.take_if(|last| matches!(last, Place::Graph(_)));
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod pointing {
    use super::*;

    mod host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_next_place_when_the_last_one_ends_late() {
        let mut pointing = Pointing::default();
        pointing.hover(Place::Row("pi".into()), true);
        pointing.hover(Place::Row("nas".into()), true);
        pointing.hover(Place::Row("pi".into()), false);
        assert_eq!(pointing.host(), Some("nas"));
        pointing.leave_graph(Metric::default());
        assert!(pointing.is_on_row());
        pointing.hover(Place::Row("nas".into()), false);
        assert_eq!(pointing.host(), None);
      }

      #[test]
      fn it_prefers_the_pointer_and_falls_back_to_the_keyboard() {
        let mut pointing = Pointing {
          keyboard: Some("pi".into()),
          ..Pointing::default()
        };
        pointing.hover(Place::Entry("nas".into()), true);
        assert_eq!(pointing.host(), Some("nas"));
        let on_graph = Pointer {
          x: 0.5,
          y: 0.5,
        };
        pointing.hover(Place::Graph(on_graph), true);
        assert_eq!((pointing.host(), pointing.graph()), (Some("pi"), Some(on_graph)));
      }
    }
  }
}
