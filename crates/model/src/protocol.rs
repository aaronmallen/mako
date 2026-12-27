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
    since: Option<i64>,
  },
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
  Welcome {
    interval_ms: u64,
    now: i64,
    version: String,
  },
}
