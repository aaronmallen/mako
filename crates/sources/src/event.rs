use mako_model::{Reading, Snapshot};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Clone, Debug)]
pub enum Event {
  /// Mako is about to send a key the old way to learn who owns it. The source waits until the listener has saved that
  /// and says so here, and sends nothing if the listener drops this instead.
  AskingKeyOwner(UnboundedSender<()>),
  /// The host shows another certificate than the one Mako knows, so nothing was sent to it.
  CertificateChanged {
    known: String,
    presented: String,
  },
  Connected(String),
  Disconnected {
    reason: String,
    retrying: bool,
  },
  History(Vec<Reading>),
  /// The user that the key of a TrueNAS host belongs to, when it is not the one Mako knew.
  KeyOwner(String),
  Snapshot(Box<Snapshot>),
  Trusted(String),
}
