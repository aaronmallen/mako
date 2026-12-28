//! What a watcher says about itself to a Mako that may ask.

use serde::{Deserialize, Serialize};

use crate::{Bytes, ItemId, ServiceKind};

/// Why a call to a service did not work. It holds no part of the call and none of the answer but its number.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum CallFailure {
  /// The time ran out, or the connection broke off once it was there.
  #[error("no answer in time")]
  NoAnswer,
  #[error("no connection")]
  NoConnection,
  #[error("no such address")]
  NoSuchAddress,
  /// The channel is there, and the thread in the address is not.
  #[error("no such thread")]
  NoThread,
  #[error("certificate not trusted")]
  NotTrusted,
  /// The watcher follows no redirect, since a secret would then go to another place.
  #[error("points to another address")]
  Redirect,
  #[error("answered {0}")]
  Status(u16),
}

impl CallFailure {
  /// Whether the request can have reached the other side. A message may then be there, though nobody said so.
  pub const fn may_have_arrived(self) -> bool {
    match self {
      Self::NoAnswer | Self::NoThread | Self::Redirect | Self::Status(_) => true,
      Self::NoConnection | Self::NoSuchAddress | Self::NotTrusted => false,
    }
  }
}

/// How a destination does.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
  /// Messages do not arrive, and the watcher goes on trying.
  Fails,
  /// The service says that this address will never work again.
  Gone,
  NeverUsed,
  /// The key or the address is refused. The watcher tries once an hour.
  Refused,
  /// The service asked the watcher to leave it alone for a while.
  ToldToWait,
  Works,
}

/// How a destination is, as the watcher sees it. Each time is in milliseconds since 1970, by the clock of the watcher.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DestinationHealth {
  /// When a message last arrived.
  pub arrived: Option<i64>,
  pub delivery: Delivery,
  pub destination: ItemId,
  pub failing_since: Option<i64>,
  /// Why the last try failed.
  pub failure: Option<CallFailure>,
  pub lost: Option<Lost>,
  /// The end of a test did not arrive yet, so the test may still be open there.
  pub may_have_open_test: bool,
  pub next_try: Option<i64>,
  /// How many messages wait.
  pub waiting: usize,
  /// The time in the oldest one.
  pub waiting_since: Option<i64>,
}

/// The messages that never arrived at a destination, until the user dismisses them.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Lost {
  pub count: u64,
  /// When the last of them was given up.
  pub last: i64,
}

/// An address that the user took away from the setup, with a new address or with the whole destination.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OldPlace {
  pub id: PlaceId,
  /// How many alerts may be open there if nothing more arrives.
  pub may_be_open: usize,
  /// What the user called it.
  pub name: String,
  pub service: ServiceKind,
  /// How many ends still have to go there.
  pub to_end: usize,
  /// When the watcher gives up. It is nothing once that is over.
  pub until: Option<i64>,
}

/// One call to the outside address.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Ping {
  /// The number of an answer that counts, or why none came.
  pub answer: Result<u16, CallFailure>,
  /// When it went out, in milliseconds since 1970.
  pub at: i64,
}

/// How the calls to the outside address go. A new address starts from nothing.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Pings {
  /// When the first of the calls went out that have failed since the last good one.
  pub failing_since: Option<i64>,
  pub last: Option<Ping>,
}

impl Pings {
  pub fn add(&mut self, ping: Ping) {
    self.failing_since = ping.answer.is_err().then(|| self.failing_since.unwrap_or(ping.at));
    self.last = Some(ping);
  }
}

/// A destination with one address. With another address it is another place, though the user still calls it the same.
pub type PlaceId = Bytes<8>;

/// What came of a test.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestResult {
  /// The number of the answer.
  Arrived(u16),
  Failed(CallFailure),
  /// The address will never work again, so the destination needs another.
  Gone,
  /// The service asked to be left alone until this time, so nothing went out.
  ToldToWait(i64),
}

/// Why the watcher cannot use its file. It holds no word of the error, since that can quote the file.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Unusable {
  #[error("watcher.json is damaged. To start with an empty setup, move the file away and start the agent again")]
  Damaged,
  #[error("a newer version wrote watcher.json. Update this agent, or move the file away and start the agent again")]
  Newer,
  #[error("the agent may not read watcher.json")]
  Unreadable,
}

/// The ID of the file in which a watcher keeps its setup. It stays the same for as long as the file lives, so a Mako can
/// tell whether it still talks to the same setup.
pub type WatcherId = Bytes<16>;
