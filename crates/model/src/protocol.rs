use serde::{Deserialize, Serialize};

use crate::{Reading, Snapshot};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Request {
  Hello { secret: String },
  Stream { since: Option<i64> },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Response {
  History {
    readings: Vec<Reading>,
  },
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
