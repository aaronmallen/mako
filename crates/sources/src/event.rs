use mako_model::{Reading, Snapshot};

#[derive(Clone, Debug)]
pub enum Event {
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
