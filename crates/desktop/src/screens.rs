pub mod agent_update;
pub mod alerts;
pub mod approval;
pub mod approval_notices;
pub mod docs;
pub mod docs_folder;
pub mod give_up;
pub mod help;
pub mod host;
pub mod key_notices;
pub mod lookup;
pub mod options;
pub mod overview;
pub mod petition;
pub mod servers;
pub mod sizing;
pub mod theme;
pub mod truenas_key;

use std::{cell::RefCell, collections::HashMap, time::Duration};

use gpui_kit::Div;
use mako_monitor::{HostState, Status};

use crate::{app::Mako, widget::badge};

impl Mako {
  /// How a host reports, and whether it does.
  fn source_badge(&self, host: &HostState) -> Div {
    let palette = &self.palette;
    let source = host.host().source();
    let muted = (palette.muted, palette.muted);
    match host.status() {
      Status::CertificateChanged {
        ..
      }
      | Status::Offline(_)
      | Status::Stopped {
        ..
      } => badge(palette, format!("{source} · offline"), muted),
      Status::Connected => badge(palette, source.to_string(), palette.source(source)),
      Status::Pending => badge(palette, format!("{source} · pending"), muted),
      Status::Restarting(_) => badge(
        palette,
        format!("{source} · restarting"),
        (palette.text, palette.strong),
      ),
    }
  }
}

/// Keep positions alone. Each redraw still takes the values from the newest reading.
struct Order<K> {
  at: i64,
  key: K,
  places: HashMap<String, usize>,
}

impl<K: PartialEq> Order<K> {
  fn sort<T>(
    saved: &RefCell<Option<Self>>,
    mako: &Mako,
    held: bool,
    key: K,
    rows: &mut Vec<T>,
    name: impl Fn(&T) -> &str,
    sort: impl FnOnce(&mut Vec<T>),
  ) {
    let mut order = saved.borrow_mut();
    if mako.redraw().interval() >= Duration::from_secs(1) {
      *order = None;
      sort(rows);
      return;
    }
    if let Some(last) = order.as_ref()
      && last.key == key
      && (held || mako.captured_at - last.at < 1000)
    {
      rows.retain(|row| last.places.contains_key(name(row)));
      rows.sort_by_key(|row| last.places[name(row)]);
      return;
    }
    sort(rows);
    *order = Some(Self {
      at: mako.captured_at,
      key,
      places: rows
        .iter()
        .enumerate()
        .map(|(index, row)| (name(row).to_owned(), index))
        .collect(),
    });
  }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Screen {
  Alerts,
  Changes,
  Help,
  Host(String),
  Lookup,
  Options,
  Overview,
  Servers,
  Theme,
}
