use mako_model::{Cause, Entry, Look, Offer, Reading, Snapshot, Update, UpdateOrders};
use tokio::sync::mpsc::UnboundedSender;

use crate::{Approval, ProtectedRequests};

#[derive(Clone, Debug)]
pub enum Event {
  /// Comes before `Connected` when an agent greets Mako.
  Agent {
    /// Asks for the entries of the change log after the one with this name, or for all of them. The answers come as
    /// `Changes`.
    changes: UnboundedSender<Option<String>>,
    /// Whether it keeps all but the basics from a Mako that it has not approved. An older agent does not.
    guards: bool,
    /// Whether it looks at what its host is. An agent at 26.12.2 or before says nothing, since it cannot. It is always
    /// true when another agent answers than the one that approved this Mako, since its word counts for nothing.
    looks: Option<bool>,
    /// Whether the agent offers approval, or nothing from one that is too old for it.
    offer: Option<Offer>,
    /// Sends the order to update over this connection. It sends nothing once the connection has ended.
    order: UnboundedSender<()>,
    /// What the agent does with that order, or nothing from one at 26.12.1, which takes none.
    orders: Option<UpdateOrders>,
    /// Sends what only an approved Mako may ask for over this connection.
    protected: ProtectedRequests,
    version: String,
  },
  /// Where the approval of an agent stands. It comes only for a host that a `KnownAgent` is saved with, except for
  /// `OldTls`, which also keeps a host from its first approval. One about the certificate comes before `Agent`, and the
  /// others once Mako knows them.
  Approval(Approval),
  /// Mako is about to send a key the old way to learn who owns it. The source waits until the listener has saved that
  /// and says so here, and sends nothing if the listener drops this instead.
  AskingKeyOwner(UnboundedSender<()>),
  /// The source is about to connect again. Whoever keeps the history says so here when all that came since the last of
  /// these is saved, with the time of the newest reading that is not from the future. They drop this when something is
  /// not saved, and then the source asks the host for that time again.
  AskingSaved(UnboundedSender<Option<i64>>),
  /// The host shows another certificate than the one Mako knows, so nothing was sent to it.
  CertificateChanged {
    known: String,
    presented: String,
  },
  /// Entries of the change log of an agent, the oldest first, and whether they are the last that come.
  Changes {
    entries: Vec<Entry>,
    /// Why the agent could not read on, when its log goes on after these.
    failure: Option<String>,
    is_last: bool,
  },
  Connected(String),
  Disconnected {
    cause: Cause,
    reason: String,
    /// Why Mako does not try again, or nothing when it does.
    stop: Option<Stop>,
  },
  History(Vec<Reading>),
  /// The user that the key of a TrueNAS host belongs to, when it is not the one Mako knew.
  KeyOwner(String),
  /// What the host is and what runs on it, or why Mako could not look.
  Look(Result<Box<Look>, String>),
  /// Another look of an agent found the same host at this time.
  Looked(i64),
  /// The name of the newest entry in the change log of an agent, or nothing for an empty log. It follows each look.
  Newest(Option<String>),
  /// The order to update did not go out, since the approval ended on its way or another agent answers.
  OrderDropped,
  /// An agent answers pings and has sent nothing else for a while, since its host is slow to read. It comes again and
  /// again until the next message of the agent.
  Slow,
  Snapshot(Box<Snapshot>),
  Trusted(String),
  /// What the agent says about its newest try to update. It repeats the last of these to each new connection.
  Update(Update),
}

impl Event {
  /// Why the host is lost, for the events that say that it is.
  pub const fn cause(&self) -> Option<Cause> {
    match self {
      Self::CertificateChanged {
        ..
      } => Some(Cause::CertificateChanged),
      Self::Disconnected {
        cause, ..
      } => Some(*cause),
      _ => None,
    }
  }
}

/// Why Mako stops talking to a host until the user changes something.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
  /// TrueNAS 27 wants the name of the account that owns the key.
  KeyOwner,
  Other,
  /// The address starts with `http://`, where Mako sends no key.
  PlainHttp,
}
