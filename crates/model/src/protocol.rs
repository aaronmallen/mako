use serde::{Deserialize, Serialize};

use crate::{Reading, Snapshot};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Request {
  Hello {
    /// The secret that an agent at 26.12.1 asks for. Later ones let anyone in who can reach them.
    #[serde(default)]
    secret: String,
  },
  Stream {
    /// How long the client wants the agent to wait between two snapshots: one to ten seconds. Without it, one comes each
    /// second. An agent at 26.12.2 does not know this field and always sends one each second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interval_ms: Option<u64>,
    since: Option<i64>,
    /// Whether this Mako knows `Response::Update`, which one at 26.12.1 would end the connection over.
    #[serde(default)]
    updates: bool,
  },
  /// Asks the agent to install the newest release now. It names no version and no address, so a stranger can only
  /// install a signed release early.
  Update,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Response {
  History {
    readings: Vec<Reading>,
  },
  /// What an agent at 26.12.1 answers to a wrong secret. Later ones never send it.
  Refused,
  Snapshot {
    snapshot: Box<Snapshot>,
  },
  Update(Update),
  Welcome {
    interval_ms: u64,
    now: i64,
    /// Absent from an agent at 26.12.1, which takes no orders.
    #[serde(default)]
    orders: Option<UpdateOrders>,
    version: String,
  },
}

/// Where an agent is with its newest try to update.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Update {
  /// Goes up by one with each try, so that a Mako can tell the answer to its order from an older result.
  pub attempt: u64,
  pub state: UpdateState,
}

/// What an agent does with the order to update.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateOrders {
  /// It installs the newest release.
  Accepted,
  /// It has no way to install a release, such as a build with no key.
  Impossible,
  /// Whoever runs it turned updates off.
  Off,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
  /// The reason, for Mako to show.
  Failed(String),
  /// It has not tried since it started.
  #[default]
  Idle,
  Installing,
  /// It found nothing newer.
  Newest,
}
