//! What a watcher says about itself to a Mako that may ask.

use serde::{Deserialize, Serialize};

use crate::{Alert, Bytes, Edit, EditRefusal, HostHealth, ItemId, ServiceKind, ShownSetup};

/// The number of the part of the protocol about the watcher. It goes up with each change that the other side has to know
/// about, such as a new condition of a rule.
pub const WATCHER_PROTOCOL: u32 = 1;
/// How many characters one `Response::Watcher` holds at most.
const PIECE: usize = 48 * 1024;
/// How long a report can be. The longest one of a real watcher is far below that.
const LONGEST: usize = 16 * 1024 * 1024;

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

/// The ID that a Mako gives a change, so that both sides can speak of it later.
pub type ChangeId = Bytes<16>;

/// What came of a change to what the watcher keeps. It never holds a secret.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeResult {
  /// The job is off, or the watcher does not run, so nothing changed.
  NotRunning,
  Refused(EditRefusal),
  /// It is on the disk and in force.
  Saved(Saved),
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

/// What the watcher knows of a change that a Mako asked for earlier.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fate {
  /// It was never saved here, or so long ago that the watcher forgot. If `Watching::changes` went up by less than
  /// `Watching::REMEMBERED` since the Mako sent the change, it was never saved.
  NotKnown {
    /// The same number as `Watching::changes`, as it is now.
    changes: u64,
  },
  NotRunning,
  Saved {
    /// Whether somebody changed or removed the item since.
    has_moved_on: bool,
    saved: Saved,
  },
}

/// One change to what the watcher keeps, as a Mako asks for it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Instruction {
  /// Forgets how many messages never arrived at a destination.
  DismissLost(ItemId),
  /// Forgets that alerts may be open at an address that the user took away.
  DismissOldPlace(PlaceId),
  Edit(Edit),
}

/// Puts a report together from the pieces in which it comes. It never gives a part for the whole.
#[derive(Clone, Debug, Default)]
pub struct Joiner {
  number: u64,
  text: String,
}

impl Joiner {
  /// Takes the next piece, and gives the report once it is whole. A piece of another report starts from nothing.
  pub fn add(&mut self, piece: Piece) -> Option<Result<WatcherReport, serde_json::Error>> {
    if piece.number != self.number || piece.start == 0 {
      self.text.clear();
      self.number = piece.number;
    }
    if piece.start != self.text.len() || piece.start + piece.text.len() > LONGEST {
      // A piece is missing, or this is no report, so it never gets whole.
      self.text = String::new();
      self.number = 0;
      return None;
    }
    self.text.push_str(&piece.text);
    let is_whole = piece.is_last;
    is_whole.then(|| serde_json::from_str(&std::mem::take(&mut self.text)))
  }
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

/// A piece of a report, which can be too long for one message.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Piece {
  pub is_last: bool,
  /// It is the same for each piece of one report, never zero, and higher for each later report on a connection.
  pub number: u64,
  /// How many bytes came before it.
  pub start: usize,
  pub text: String,
}

impl Piece {
  /// Cuts a report into pieces. `number` must not be zero.
  pub fn cut(number: u64, report: &WatcherReport) -> impl Iterator<Item = Self> + use<> {
    let text = serde_json::to_string(report).expect("a report can be JSON");
    let mut start = 0;
    std::iter::from_fn(move || {
      let rest = text.get(start..).filter(|rest| !rest.is_empty())?;
      let end = start + rest.floor_char_boundary(PIECE);
      let piece = Self {
        is_last: end == text.len(),
        number,
        start,
        text: text[start..end].to_owned(),
      };
      start = end;
      Some(piece)
    })
  }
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

/// A change that the watcher saved.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Saved {
  /// The item that was added, changed or removed.
  pub item: ItemId,
  /// Its version after the change. It is nothing for an item that is gone, and for a notice.
  pub version: Option<u64>,
}

/// The answer to a Mako that asks for a test.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TestAnswer {
  /// The setup has no such destination.
  NoDestination,
  NotRunning,
  Tested {
    /// It arrived at a service that keeps it open, and the watcher cannot write its file. If it stops now, nobody closes
    /// the test.
    may_stay_open: bool,
    result: TestResult,
  },
}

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

/// What the running watcher shows. Each time in it is by the clock of the watcher.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Watching {
  /// The newest of the open alerts, the newest first.
  pub alerts: Vec<Alert>,
  /// How many alerts are open, which can be more than `alerts` holds.
  pub all_alerts: usize,
  /// Whether the last save worked. If not, the watcher goes on from memory and takes no change.
  pub can_write: bool,
  /// How many changes the watcher has saved in this file. It only goes up.
  pub changes: u64,
  pub destinations: Vec<DestinationHealth>,
  pub hosts: Vec<WatchedHealth>,
  pub id: WatcherId,
  /// The time at the watcher when it said this, in milliseconds since 1970.
  pub now: i64,
  pub old_places: Vec<OldPlace>,
  pub pings: Pings,
  pub setup: ShownSetup,
}

impl Watching {
  /// How many open alerts a report holds at most.
  pub const ALERTS: usize = 1000;
  /// How many changes the watcher remembers, the last ones.
  pub const REMEMBERED: usize = 200;
}

/// How one host of the setup is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WatchedHealth {
  pub health: HostHealth,
  pub host: ItemId,
}

/// How the job of watcher does at an agent.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WatcherReport {
  /// The job is on, and the watcher cannot use its file.
  CannotRead(Unusable),
  /// The job is on, and another agent holds the state folder.
  NoFolder,
  Off {
    /// Whether a file with a setup is there from before.
    has_setup: bool,
  },
  /// The job is on, and its code failed.
  Stopped,
  Watching(Box<Watching>),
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

#[cfg(test)]
mod tests {
  use super::*;

  /// A report with so many alerts, each with a name of more than one byte for each letter.
  fn report(alerts: usize) -> WatcherReport {
    let id = |number: usize| format!("{number:032x}").try_into().unwrap();
    let item: ItemId = "0000000000000001".to_owned().try_into().unwrap();
    let alert = |number| Alert {
      host: item,
      host_name: "häuschen".into(),
      id: id(number),
      rule: item,
      rule_name: "Überall".into(),
      started: 1,
      trouble: crate::Trouble::AppCrashed {
        app: "größe".into(),
      },
    };
    WatcherReport::Watching(Box::new(Watching {
      alerts: (0..alerts).map(alert).collect(),
      all_alerts: alerts,
      can_write: true,
      changes: 0,
      destinations: Vec::new(),
      hosts: Vec::new(),
      id: id(1),
      now: 5,
      old_places: Vec::new(),
      pings: Pings::default(),
      setup: ShownSetup::default(),
    }))
  }

  mod joiner {
    use super::*;

    mod add {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_a_report_only_when_it_is_whole() {
        let (long, short) = (report(1000), report(1));
        let pieces: Vec<_> = Piece::cut(1, &long).collect();
        assert!(pieces.len() > 3 && pieces.iter().all(|piece| piece.text.len() <= PIECE));
        let mut joiner = Joiner::default();
        let (last, first) = pieces.split_last().unwrap();
        for piece in first {
          assert!(joiner.add(piece.clone()).is_none());
        }
        assert_eq!(joiner.add(last.clone()).unwrap().unwrap(), long);
        // The next report starts before this one is whole.
        assert!(joiner.add(first[0].clone()).is_none());
        let mut next = Piece::cut(2, &short);
        assert_eq!(joiner.add(next.next().unwrap()).unwrap().unwrap(), short);
        assert!(next.next().is_none());
      }

      #[test]
      fn it_gives_nothing_when_a_piece_is_missing() {
        let mut joiner = Joiner::default();
        let pieces = Piece::cut(1, &report(1000)).enumerate();
        for (_, piece) in pieces.filter(|(at, _)| *at != 1) {
          assert!(joiner.add(piece).is_none());
        }
      }
    }
  }

  mod pings {
    use super::*;

    mod add {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_when_the_calls_began_to_fail() {
        let mut pings = Pings::default();
        let ping = |at, answer| Ping {
          answer,
          at,
        };
        let failure = Err(CallFailure::NoAnswer);
        for (at, answer, since) in [
          (1, Ok(200), None),
          (2, failure, Some(2)),
          (3, failure, Some(2)),
          (4, Ok(200), None),
        ] {
          pings.add(ping(at, answer));
          assert_eq!((pings.failing_since, pings.last), (since, Some(ping(at, answer))));
        }
      }
    }
  }
}
