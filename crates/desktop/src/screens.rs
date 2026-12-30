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
pub mod theme;
pub mod truenas_key;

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
