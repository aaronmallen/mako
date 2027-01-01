use serde::{Deserialize, Serialize};

use crate::{ApprovalId, Bytes, Entry, Introduction, Look, PublicKey, Reading, Secret, Snapshot};

/// What Mako and an agent export from TLS 1.3 for a proof, as RFC 9266 names it. No other connection has the same bytes.
pub const CONNECTION_LABEL: &[u8] = b"EXPORTER-Channel-Binding";

/// What an agent says to a Mako that asks for approval.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "step")]
pub enum Asking {
  /// The answer to the hash. Only now may the Mako say what the hash fixed.
  Answered {
    /// The ID that the approval will have.
    id: ApprovalId,
    random: Bytes<32>,
  },
  Ended(Ending),
  /// Both sides can work out the code now, and the request waits for a person at the host.
  Waits {
    seconds: u64,
  },
}

impl Asking {
  /// What a Mako that is not approved hears of this, which is all of it, since no other Mako has to ask.
  fn basics(self) -> Self {
    match self {
      Self::Answered {
        id,
        random,
      } => Self::Answered {
        id,
        random,
      },
      Self::Ended(ending) => Self::Ended(ending.basics()),
      Self::Waits {
        seconds,
      } => Self::Waits {
        seconds,
      },
    }
  }
}

/// How a request for approval ended.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "ending")]
pub enum Ending {
  /// Somebody at the host confirmed the code, and the approval is saved.
  Confirmed,
  /// The Mako left out a step, or sent something that does not fit what it sent before.
  Malformed,
  /// Somebody confirmed the code, but the agent could not save that, so nobody is approved.
  NotSaved { reason: String },
  /// Nobody answered in time.
  RanOut,
  /// Somebody at the host said no.
  Refused,
  /// The agent is about to restart for an update.
  Restarting,
  /// This agent offers no approval now.
  Unavailable,
}

impl Ending {
  /// Does for this what `Asking::basics` does.
  fn basics(self) -> Self {
    match self {
      Self::Confirmed => Self::Confirmed,
      Self::Malformed => Self::Malformed,
      // It says what kind of error it was, and names no path.
      Self::NotSaved {
        reason,
      } => Self::NotSaved {
        reason,
      },
      Self::RanOut => Self::RanOut,
      Self::Refused => Self::Refused,
      Self::Restarting => Self::Restarting,
      Self::Unavailable => Self::Unavailable,
    }
  }
}

/// How giving up an approval went.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "result")]
pub enum GaveUp {
  /// This request took it off the list.
  Gone {
    /// Why the agent could not save that, if it could not. The approval then comes back when the agent starts again.
    not_saved: Option<String>,
  },
  /// No approval of this Mako with that ID counted any more.
  NotListed {
    /// Whether the saved list has none either.
    is_saved: bool,
  },
}

/// Whether an agent offers approval now. An older one says nothing about it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Offer {
  Offered,
  /// It knows approval and cannot offer it. Its log has the reason.
  Unavailable,
}

/// The answer to a protected request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Outcome {
  /// The agent did it, and there is nothing more to say.
  Done,
  GaveUp(GaveUp),
  Refused(Refused),
}

/// What an agent does only for a Mako that it approved.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Protected {
  /// Takes the approval with this ID off the list, if it belongs to the sender. An old request with an old ID so leaves
  /// a newer approval alone.
  GiveUp { id: ApprovalId },
  /// A kind that only a later version knows. The agent refuses it. It has to be the last one.
  #[serde(other)]
  Unknown,
}

/// Why an agent did not do what a protected request asks.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "why")]
pub enum Refused {
  /// This connection has proven no key.
  NoProof,
  /// The key of this connection is not approved now.
  NotApproved,
  /// This agent is too old for the request.
  UnknownRequest,
  /// A reason that this version does not know. It has to be the last one.
  #[serde(other)]
  Other,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Request {
  /// Begins to ask for approval, with the hash that `Introduction::commitment` gives.
  Ask { commitment: Bytes<32> },
  /// Asks for the entries of the change log after the one with this name, or for all of them. It counts once the agent
  /// approves this Mako on the same connection.
  Changes { after: Option<String> },
  Hello {
    /// The secret that an agent at 26.12.1 asks for. Later ones let anyone in who can reach them.
    #[serde(default)]
    secret: Secret,
  },
  /// Says what the hash in `Ask` fixed, with a proof that `Purpose::Ask` made for this connection. A Mako sends it only
  /// after it got the number of the agent.
  Introduce {
    introduction: Introduction,
    proof: Bytes<64>,
  },
  /// Changes how often the snapshots of a running stream come, with the same range as in `Stream`. Only an agent that
  /// says its `shortest_ms` knows it. One that `guards` gives less than a second only to a Mako that it approved.
  Pace { interval_ms: u64 },
  /// Asks for something that only an approved Mako may have. The answer has the same ticket.
  Protected { request: Protected, ticket: u64 },
  /// Proves which Mako this is, with a proof that `Purpose::Connect` made for this connection.
  Prove { key: PublicKey, proof: Bytes<64> },
  Stream {
    /// Whether this Mako knows the messages about looks and the change log, which one at 26.12.2 would end the
    /// connection over. An agent that `guards` sends them only to a Mako that it approved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    docs: bool,
    /// How long the client wants the agent to wait between two snapshots, from 100 ms to ten seconds. Under a second it
    /// goes in steps of 100 ms, and each snapshot has the quick numbers of that time with the newest of the others. From
    /// a second up it goes in whole seconds. Without it, one comes each second. An agent at 26.12.2 does not know this
    /// field and always sends one each second. One that does not say its `shortest_ms` takes less than a second as one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interval_ms: Option<u64>,
    since: Option<i64>,
    /// Whether this Mako knows `Response::Update`, which one at 26.12.1 would end the connection over.
    #[serde(default)]
    updates: bool,
  },
  /// Asks the agent to install the newest release now. An agent that `guards` does that only for a Mako that it
  /// approved. The request names no version and no address, so it can only install a signed release early.
  Update,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Response {
  /// Whether this Mako is approved. It answers a proof, and comes again with each change after that.
  Approval(Standing),
  /// How a request for approval goes on. Only a Mako that asks gets it.
  Asking(Asking),
  /// Some entries of the change log, the oldest first. A long log takes many of these.
  Changes {
    entries: Vec<Entry>,
    /// Why the agent could not read on, when the log goes on after these. An older agent never says so, and an older
    /// Mako passes over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure: Option<String>,
    /// Whether these are the last that come.
    is_last: bool,
  },
  History {
    readings: Vec<Reading>,
  },
  /// What the host is and what runs on it.
  Look {
    look: Box<Look>,
    /// The name of the newest entry in the change log.
    newest: Option<String>,
  },
  /// Why the newest look failed.
  LookFailed {
    reason: String,
  },
  /// Another look found the same host.
  Looked {
    at: i64,
    newest: Option<String>,
  },
  Outcome {
    outcome: Outcome,
    ticket: u64,
  },
  /// What an agent at 26.12.1 answers to a wrong secret. Later ones never send it.
  Refused,
  Snapshot {
    snapshot: Box<Snapshot>,
  },
  Update(Update),
  Welcome {
    /// Absent from an agent at 26.12.2 or older, which knows no approval.
    #[serde(default)]
    approval: Option<Offer>,
    /// Whether it keeps all but the basics from a Mako that it has not approved. An older agent does not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    guards: bool,
    interval_ms: u64,
    /// Whether it looks at what its host is, or whoever runs it turned that off. An agent at 26.12.2 says nothing here,
    /// since it cannot.
    #[serde(default)]
    looks: Option<bool>,
    now: i64,
    /// Absent from an agent at 26.12.1, which takes no orders.
    #[serde(default)]
    orders: Option<UpdateOrders>,
    /// The shortest `interval_ms` that this agent takes. An older one says nothing here, and offers a second.
    #[serde(default)]
    shortest_ms: Option<u64>,
    version: String,
  },
}

impl Response {
  /// What of this an agent sends to a Mako that it has not approved, or nothing. It names every kind and its fields, so
  /// that a new one does not build before somebody has sorted it here. `Standing` and `Outcome` go out whole.
  pub fn basics(self) -> Option<Self> {
    Some(match self {
      Self::Changes {
        entries: _,
        failure: _,
        is_last: _,
      }
      | Self::Look {
        look: _,
        newest: _,
      }
      | Self::LookFailed {
        reason: _,
      }
      | Self::Looked {
        at: _,
        newest: _,
      } => return None,
      Self::Approval(standing) => Self::Approval(standing),
      Self::Asking(asking) => Self::Asking(asking.basics()),
      Self::History {
        readings,
      } => Self::History {
        readings: readings.into_iter().map(Reading::basics).collect(),
      },
      // A Mako that lost its approval still hears how its last request went.
      Self::Outcome {
        outcome,
        ticket,
      } => Self::Outcome {
        outcome,
        ticket,
      },
      Self::Refused => Self::Refused,
      Self::Snapshot {
        snapshot,
      } => Self::Snapshot {
        snapshot: Box::new(snapshot.basics()),
      },
      Self::Update(update) => Self::Update(update.basics()),
      Self::Welcome {
        approval,
        guards,
        interval_ms,
        looks,
        now,
        orders,
        shortest_ms,
        version,
      } => Self::Welcome {
        approval,
        guards,
        interval_ms,
        looks,
        now,
        orders,
        shortest_ms,
        version,
      },
    })
  }
}

/// What an agent says to the proof of a Mako.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum Standing {
  Approved {
    id: ApprovalId,
  },
  NotApproved,
  /// The connection has an older TLS than 1.3, so nothing ties a proof to it.
  OldTls,
  /// A connection takes one proof. The first one still counts.
  SecondProof,
  /// The proof belongs to another key, connection or purpose, and changed nothing.
  WrongProof,
}

/// Where an agent is with its newest try to update.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Update {
  /// Goes up by one with each try, so that a Mako can tell the answer to its order from an older result.
  pub attempt: u64,
  pub state: UpdateState,
}

impl Update {
  /// What a Mako that is not approved hears in place of the reason.
  pub const KEPT_BACK: &str = "The agent tells the reason only to an approved Mako.";

  /// The same without the reason of a failure. A Mako without approval still has to hear that an update runs, since the
  /// agent goes away for it.
  fn basics(self) -> Self {
    let Self {
      attempt,
      state,
    } = self;
    Self {
      attempt,
      state: match state {
        UpdateState::Failed(_) => UpdateState::Failed(Self::KEPT_BACK.into()),
        UpdateState::Idle => UpdateState::Idle,
        UpdateState::Installing => UpdateState::Installing,
        UpdateState::Newest => UpdateState::Newest,
      },
    }
  }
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
  /// The reason, for Mako to show. An agent up to 26.12.3 sends the whole error.
  Failed(String),
  /// It has not tried since it started.
  #[default]
  Idle,
  Installing,
  /// It found nothing newer.
  Newest,
}

#[cfg(test)]
mod tests {
  use super::*;

  mod protected {
    use super::*;

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_what_a_later_version_sends() {
        let read = |text: &str| serde_json::from_str::<Protected>(text).unwrap();
        let id = "3fa9c21e".parse().unwrap();
        assert_eq!(
          read(r#"{"type":"give_up","id":"3fa9c21e","new":{"a":1}}"#),
          Protected::GiveUp {
            id,
          }
        );
        assert_eq!(read(r#"{"type":"dance","new":{"a":[1]}}"#), Protected::Unknown);
      }
    }
  }

  mod refused {
    use super::*;

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_a_reason_of_a_later_version() {
        let read = |text: &str| serde_json::from_str::<Outcome>(text).unwrap();
        assert_eq!(
          read(r#"{"type":"refused","why":"full_moon","new":1}"#),
          Outcome::Refused(Refused::Other)
        );
        assert_eq!(
          read(r#"{"type":"refused","why":"not_approved"}"#),
          Outcome::Refused(Refused::NotApproved)
        );
      }
    }
  }

  mod request {
    use super::*;

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_takes_a_greeting_with_and_without_a_secret() {
        for (text, expected) in [
          (r#"{"type":"hello","secret":"0000"}"#, "0000"),
          (r#"{"type":"hello"}"#, ""),
        ] {
          let Request::Hello {
            secret,
          } = serde_json::from_str(text).unwrap()
          else {
            panic!("another message");
          };
          assert_eq!(secret.expose(), expected);
        }
      }
    }

    mod fmt {
      use super::*;

      #[test]
      fn it_prints_no_secret() {
        let hello = Request::Hello {
          secret: Secret::new("0000-marked"),
        };
        assert!(!format!("{hello:?} {hello:#?}").contains("0000"));
      }
    }

    mod serialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_sends_the_secret_as_text() {
        let hello = Request::Hello {
          secret: Secret::new("0000"),
        };
        let sent = serde_json::to_string(&hello).unwrap();
        assert_eq!(sent, r#"{"type":"hello","secret":"0000"}"#);
      }
    }
  }

  mod response {
    use super::*;

    mod basics {
      use pretty_assertions::assert_eq;
      use serde_json::{Value, json};

      use super::*;

      /// The kinds that serde knows, from what it says about one that it does not.
      fn kinds() -> Vec<String> {
        let error = serde_json::from_str::<Response>(r#"{"type":"?"}"#)
          .unwrap_err()
          .to_string();
        let (_, known) = error.split_once("expected one of").unwrap();
        known.split('`').skip(1).step_by(2).map(Into::into).collect()
      }

      #[test]
      fn it_sorts_every_kind() {
        let failed = |reason| json!({"type": "update", "attempt": 2, "state": {"failed": reason}});
        // What the agent has to say, and what of it goes to a Mako that is not approved.
        let open = |message: Value| (message.clone(), Some(message));
        let sorted = [
          open(json!({"type": "approval", "state": "not_approved"})),
          open(json!({"type": "asking", "step": "waits", "seconds": 600})),
          (
            json!({"type": "changes", "entries": [], "failure": "no", "is_last": true}),
            None,
          ),
          open(json!({"type": "history", "readings": [Reading::default()]})),
          (json!({"type": "look", "look": Look::default(), "newest": "a1-1"}), None),
          (json!({"type": "look_failed", "reason": "no"}), None),
          (json!({"type": "looked", "at": 1, "newest": "a1-1"}), None),
          open(json!({"type": "outcome", "outcome": {"type": "done"}, "ticket": 1})),
          open(json!({"type": "refused"})),
          // `Snapshot::basics` has a test of its own.
          (
            json!({"type": "snapshot", "snapshot": Snapshot::default()}),
            Some(json!({"type": "snapshot", "snapshot": Snapshot::default().basics()})),
          ),
          (failed("/srv/mako-agent"), Some(failed(Update::KEPT_BACK))),
          open(json!({
            "type": "welcome", "approval": "offered", "guards": true, "interval_ms": 1000, "looks": true, "now": 5,
            "orders": "accepted", "shortest_ms": 100, "version": "26.12.4",
          })),
        ];
        let names: Vec<_> = sorted
          .iter()
          .map(|(message, _)| message["type"].as_str().unwrap())
          .collect();
        assert_eq!(names, kinds());
        for (message, expected) in sorted {
          let response: Response = serde_json::from_value(message.clone()).unwrap();
          assert_eq!(serde_json::to_value(&response).unwrap(), message);
          let basics = response.basics().map(|basics| serde_json::to_value(basics).unwrap());
          assert_eq!(basics, expected);
        }
      }

      #[test]
      fn it_tells_that_an_update_runs() {
        for state in [UpdateState::Idle, UpdateState::Installing, UpdateState::Newest] {
          let update = Update {
            attempt: 3,
            state,
          };
          let basics = Response::Update(update.clone()).basics();
          assert!(matches!(basics, Some(Response::Update(same)) if same == update));
        }
      }
    }

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      /// The message about the change log as 26.12.3 knows it.
      #[derive(Deserialize)]
      #[serde(rename_all = "snake_case", tag = "type")]
      enum Released {
        Changes { entries: Vec<Entry>, is_last: bool },
      }

      #[test]
      fn it_reads_the_changes_of_an_older_agent_and_an_older_mako_reads_those_of_this_one() {
        let older = r#"{"type":"changes","entries":[],"is_last":true}"#;
        let Response::Changes {
          failure, ..
        } = serde_json::from_str(older).unwrap()
        else {
          panic!("another message");
        };
        assert_eq!(failure, None);
        let sent = Response::Changes {
          entries: Vec::new(),
          failure: Some("permission denied".into()),
          is_last: true,
        };
        let Released::Changes {
          entries,
          is_last,
        } = serde_json::from_str(&serde_json::to_string(&sent).unwrap()).unwrap();
        assert!(entries.is_empty() && is_last);
      }
    }
  }
}
