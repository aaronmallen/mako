use mako_model::{Reading, Snapshot};
use tokio::sync::mpsc::UnboundedSender;

/// Why Mako stops talking to a host until the user changes something.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
  /// TrueNAS 27 wants the name of the account that owns the key.
  KeyOwner,
  Other,
  /// The address starts with `http://`, where Mako sends no key.
  PlainHttp,
}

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
    /// Why Mako does not try again, or nothing when it does.
    stop: Option<Stop>,
  },
  History(Vec<Reading>),
  /// The user that the key of a TrueNAS host belongs to, when it is not the one Mako knew.
  KeyOwner(String),
  Snapshot(Box<Snapshot>),
  Trusted(String),
}
