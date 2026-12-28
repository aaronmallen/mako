//! PagerDuty, over its Events API v2.
//!
//! The request and the answers come from its docs as they were on 2026-12-27. Nobody has tried them on a real account:
//! <https://developer.pagerduty.com/docs/send-alert-event>,
//! <https://docs.pagerduty.com/developer/events-api-rate-limits> and
//! <https://docs.pagerduty.com/get-started/service-regions>.

use std::time::Duration;

use mako_model::{Region, Secret};
use serde::Serialize;
use serde_json::Value;

use super::{
  wait,
  words::{self, Field, Fields},
};
use crate::{
  call::{Answer, Call, Method},
  message::{Facts, Message, State, Verdict},
};

/// How long to wait after too many events, if PagerDuty asks for no longer time. It takes about 120 a minute.
const TOO_MANY: Duration = Duration::from_secs(30);

#[derive(Serialize)]
struct Details {
  custom_details: Fields,
  severity: &'static str,
  source: String,
  summary: String,
  timestamp: String,
}

#[derive(Serialize)]
struct Event<'a> {
  #[serde(skip_serializing_if = "Option::is_none")]
  client: Option<&'static str>,
  /// The ID of the alert, so an end finds its start also after the watcher restarted.
  dedup_key: String,
  event_action: &'static str,
  #[serde(skip_serializing_if = "Option::is_none")]
  payload: Option<Details>,
  routing_key: &'a str,
}

pub(super) fn call(key: &Secret, region: Region, message: &Message, now: i64) -> Call {
  if let State::Ended(_) = message.state() {
    return end(key, region, message);
  }
  let mut fields = words::fields(message);
  if message.facts().is_none() {
    fields.insert(
      0,
      Field {
        name: "State",
        tag: "state",
        value: "Test".into(),
      },
    );
  }
  fields.push(words::sender());
  let payload = Details {
    custom_details: Fields(fields),
    severity: if message.facts().is_some() { "error" } else { "info" },
    // PagerDuty refuses an event without a source.
    source: message
      .facts()
      .map(Facts::host)
      .map_or_else(|| "Mako".into(), Clone::clone),
    // It takes 1,024 characters, and with its names cut this has far fewer.
    summary: words::first_line(message, now, str::to_owned),
    timestamp: words::stamp(message.date()),
  };
  post(
    region,
    &Event {
      client: Some("Mako"),
      dedup_key: message.id().to_string(),
      event_action: "trigger",
      payload: Some(payload),
      routing_key: key.expose(),
    },
  )
}

/// Closes the incident of an alert or of a test.
pub(super) fn end(key: &Secret, region: Region, message: &Message) -> Call {
  post(
    region,
    &Event {
      client: None,
      dedup_key: message.id().to_string(),
      event_action: "resolve",
      payload: None,
      routing_key: key.expose(),
    },
  )
}

/// A 202 means that PagerDuty accepted the event. Whether an incident follows is up to the settings there.
pub(super) fn verdict(answer: &Answer) -> Verdict {
  match answer.status {
    200..=299 => Verdict::Arrived(None),
    // The docs do not say how PagerDuty answers a wrong key.
    400 if is_about_key(&answer.body) => Verdict::KeyRefused,
    400 => Verdict::MessageRefused,
    429 => Verdict::TryLater(wait(Some(answer.retry_after.unwrap_or_default().max(TOO_MANY)))),
    _ => Verdict::TryLater(wait(answer.retry_after)),
  }
}

/// Whether the answer blames the key. The texts are read for that alone, and go nowhere.
fn is_about_key(body: &[u8]) -> bool {
  let Ok(answer) = serde_json::from_slice::<Value>(body) else {
    return false;
  };
  let errors = answer["errors"].as_array().into_iter().flatten();
  let mut texts = errors.chain([&answer["message"]]).filter_map(Value::as_str);
  texts.any(|text| {
    let text = text.to_lowercase();
    ["routing_key", "routing key", "integration key"]
      .iter()
      .any(|key| text.contains(key))
  })
}

fn post(region: Region, event: &Event<'_>) -> Call {
  let address = match region {
    Region::Eu => "https://events.eu.pagerduty.com/v2/enqueue",
    Region::Us => "https://events.pagerduty.com/v2/enqueue",
  };
  Call::fixed(Method::Post, address)
    .with_header("content-type", "application/json")
    .with_body(serde_json::to_vec(event).expect("plain fields always turn into JSON"))
}

#[cfg(test)]
mod tests {
  use mako_model::Service;
  use mako_stand_in::{Received, Reply};
  use serde_json::json;

  use super::*;
  use crate::{
    destination::tests::{marked, try_message},
    message::tests::{change, disk, messages},
  };

  const KEY: &str = "00000000000000000000000000000000";

  fn json(request: &Received) -> Value {
    serde_json::from_slice(&request.body).unwrap()
  }

  fn service() -> Service {
    Service::PagerDuty {
      key: Some(Secret::new(KEY)),
      region: Region::Us,
    }
  }

  mod call {
    use std::collections::BTreeSet;

    use mako_stand_in::leaks::{self, Place};
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::{alerts::Change, destination::tests::try_end};

    #[tokio::test]
    async fn it_closes_with_the_key_that_opened() {
      let start = change(disk("tank", Some(93.0)), false);
      let end = Change {
        is_end: true,
        ..start.clone()
      };
      // The end comes from another run of the watcher, which has the alert from its file.
      let end = serde_json::from_str(&serde_json::to_string(&Message::from(end)).unwrap()).unwrap();
      let (opened, _) = try_message(&service(), &start.into(), Reply::status(202)).await;
      let (closed, _) = try_message(&service(), &end, Reply::status(202)).await;
      let id = &json(&opened)["dedup_key"];
      assert_eq!(id.as_str().unwrap().len(), 32);
      assert_eq!(
        json(&closed),
        json!({"routing_key": KEY, "event_action": "resolve", "dedup_key": id})
      );
    }

    #[tokio::test]
    async fn it_gives_away_no_more_than_the_spec_allows() {
      let service = marked(|service| matches!(service, Service::PagerDuty { .. }));
      let details = [
        "State",
        "Host",
        "Rule",
        "Kind",
        "Reason",
        "Disk or pool",
        "App",
        "Value",
        "Limit",
        "Over it for",
        "Current version",
        "New version",
        "Started",
        "Time",
        "Alert ID",
        "Sent by",
      ];
      let details = details.map(|name| format!("payload.custom_details.{name}"));
      let mut listed = vec![
        "client",
        "dedup_key",
        "event_action",
        "payload",
        "payload.custom_details",
        "payload.severity",
        "payload.source",
        "payload.summary",
        "payload.timestamp",
        "routing_key",
      ];
      listed.extend(details.iter().map(String::as_str));
      for message in messages() {
        let (request, _) = try_message(&service, &message, Reply::status(202)).await;
        assert_eq!(leaks::forbidden(&request.body), BTreeSet::from([Place::PagerDutyKey]));
        assert_eq!(leaks::unlisted(&request.body, &listed), BTreeSet::new());
        let rest = format!("{} {:?}", request.path, request.headers);
        assert_eq!(leaks::find(rest.as_bytes()), BTreeSet::new());
      }
    }

    #[tokio::test]
    async fn it_opens_an_incident_with_the_facts() {
      let mut change = change(disk("tank", Some(93.0)), false);
      change.at = 1_798_412_650_000;
      change.alert.id = "0f3c9a5be1d24c7f8a6b2d90e4c1f357".to_owned().try_into().unwrap();
      let (request, _) = try_message(&service(), &change.into(), Reply::status(202)).await;
      assert_eq!(
        (request.method.as_str(), request.path.as_str()),
        ("POST", "/v2/enqueue")
      );
      assert_eq!(request.header("content-type"), Some("application/json"));
      let expected = json!({
        "routing_key": KEY,
        "event_action": "trigger",
        "dedup_key": "0f3c9a5be1d24c7f8a6b2d90e4c1f357",
        "client": "Mako",
        "payload": {
          "summary": "nas-01: disk tank over 90% full, now 93%",
          "source": "nas-01",
          "severity": "error",
          "timestamp": "2026-12-27T23:04:10Z",
          "custom_details": {
            "Host": "nas-01",
            "Rule": "Disks",
            "Kind": "Disk nearly full",
            "Disk or pool": "tank",
            "Value": "93%",
            "Limit": "90%",
            "Started": "2026-12-27 23:04 UTC",
            "Alert ID": "0f3c9a5be1d24c7f8a6b2d90e4c1f357",
            "Sent by": format!("Mako {}", env!("CARGO_PKG_VERSION")),
          },
        },
      });
      assert_eq!(json(&request), expected);
    }

    #[tokio::test]
    async fn it_opens_and_closes_a_test_that_names_no_host() {
      assert!(crate::destination::test_stays_open(&service()));
      let test = Message::test(0);
      let (opened, _) = try_message(&service(), &test, Reply::status(202)).await;
      let opened = json(&opened);
      let payload = &opened["payload"];
      assert_eq!(payload["summary"], "Mako test: nothing is wrong");
      assert_eq!(
        (&payload["source"], &payload["severity"]),
        (&json!("Mako"), &json!("info"))
      );
      assert_eq!(payload["custom_details"]["State"], "Test");
      assert_eq!(payload["custom_details"]["Host"], Value::Null);
      let (closed, _) = try_end(&service(), &test, Reply::status(202)).await;
      let closed = json(&closed);
      assert_eq!(
        (&closed["event_action"], &closed["dedup_key"]),
        (&json!("resolve"), &opened["dedup_key"])
      );
    }

    #[test]
    fn it_posts_to_the_region_of_the_account() {
      for (region, address) in [
        (Region::Us, "https://events.pagerduty.com/v2/enqueue"),
        (Region::Eu, "https://events.eu.pagerduty.com/v2/enqueue"),
      ] {
        let call = super::call(&Secret::new(KEY), region, &Message::test(0), 0);
        assert_eq!(call.fixed_url(), Some(address));
      }
    }
  }

  mod verdict {
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test]
    async fn it_reads_the_number_and_whether_the_key_is_to_blame() {
      let refused = |error: &str| {
        let body = json!({"status": "invalid event", "message": "Event object is invalid", "errors": [error]});
        Reply::status(400).with_body(body.to_string())
      };
      let later = |seconds| Verdict::TryLater(wait(Some(Duration::from_secs(seconds))));
      let accepted = json!({"status": "success", "message": "Event processed", "dedup_key": "00"});
      for (reply, expected) in [
        (
          Reply::status(202).with_body(accepted.to_string()),
          Verdict::Arrived(None),
        ),
        (refused("'payload.severity' is invalid"), Verdict::MessageRefused),
        (refused("Length of 'routing_key' is incorrect"), Verdict::KeyRefused),
        (Reply::status(400).with_body("no JSON"), Verdict::MessageRefused),
        (Reply::status(429), later(30)),
        (Reply::status(429).with_header("retry-after", "5"), later(30)),
        (Reply::status(429).with_header("retry-after", "90"), later(90)),
        (Reply::status(500), Verdict::TryLater(None)),
        (Reply::status(599), Verdict::TryLater(None)),
      ] {
        let (_, outcome) = try_message(&service(), &Message::test(0), reply.clone()).await;
        assert_eq!(outcome.verdict, expected, "{reply:?}");
      }
    }
  }
}
