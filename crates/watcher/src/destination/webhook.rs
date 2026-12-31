//! A webhook of the user: Mako's own JSON to any address. `docs/alerts.md` describes it for the user, and later
//! versions have to keep it.

use mako_model::{DownReason, Header, Secret};
use serde::Serialize;

use super::{wait, words};
use crate::{
  call::{Answer, Call, Method},
  message::{Facts, Kind, Message, State, Unit, Verdict},
};

/// The body of the request. A field that does not apply is there as `null`.
#[derive(Serialize)]
struct Body<'a> {
  // The order is the one in the docs.
  format: u32,
  id: String,
  state: &'static str,
  kind: Option<Kind>,
  time: String,
  host: Option<&'a str>,
  rule: Option<&'a str>,
  item: Option<&'a str>,
  value: Option<f64>,
  limit: Option<f64>,
  unit: Option<Unit>,
  minutes: Option<u32>,
  reason: Option<DownReason>,
  current_version: Option<&'a str>,
  new_version: Option<&'a str>,
  sender: Sender,
}

#[derive(Serialize)]
struct Sender {
  name: &'static str,
  version: &'static str,
}

pub(super) fn call(address: &Secret, header: Option<&Header>, message: &Message) -> Call {
  let body = serde_json::to_vec(&body(message)).expect("plain fields always turn into JSON");
  let call = Call::own(Method::Post, address.expose())
    .with_header("content-type", "application/json")
    .with_body(body);
  match header {
    Some(Header {
      name,
      value: Some(value),
    }) => call.with_header(name, value.expose()),
    _ => call,
  }
}

pub(super) fn verdict(answer: &Answer) -> Verdict {
  match answer.status {
    200..=299 => Verdict::Arrived(None),
    400 | 413 | 415 | 422 => Verdict::MessageRefused,
    401 | 403 | 404 | 410 => Verdict::KeyRefused,
    _ => Verdict::TryLater(wait(answer.retry_after)),
  }
}

fn body(message: &Message) -> Body<'_> {
  let facts = message.facts();
  let kind = facts.map(Facts::kind);
  let (current_version, new_version) = facts.map(Facts::versions).unwrap_or_default();
  Body {
    format: 1,
    id: message.id().to_string(),
    state: match message.state() {
      State::Ended(_) => "ended",
      State::Started(_) => "started",
      State::Test => "test",
    },
    kind,
    time: words::stamp(message.date()),
    host: facts.map(|facts| facts.host().as_str()),
    rule: facts.map(|facts| facts.rule().as_str()),
    item: facts.and_then(Facts::item),
    value: facts.and_then(|facts| facts.trouble().value()),
    limit: facts.and_then(Facts::limit),
    unit: kind.and_then(Kind::unit),
    minutes: facts.and_then(Facts::minutes),
    reason: facts.and_then(Facts::reason),
    current_version,
    new_version,
    sender: Sender {
      name: "Mako",
      version: words::VERSION,
    },
  }
}

#[cfg(test)]
mod tests {
  use mako_model::Service;
  use mako_stand_in::{
    Certificate, Reply, Site,
    leaks::{self, Place},
  };

  use super::*;
  use crate::{
    destination::{
      send,
      tests::{NOW, marked, try_message},
    },
    message::tests::{change, disk, messages},
  };

  fn hook(address: &str, header: Option<(&str, &str)>) -> Service {
    Service::Webhook {
      address: Some(Secret::new(address)),
      header: header.map(|(name, value)| Header {
        name: name.into(),
        value: Some(Secret::new(value)),
      }),
    }
  }

  mod call {
    use std::collections::BTreeSet;

    use pretty_assertions::assert_eq;
    use serde_json::{Value, json};

    use super::*;
    use crate::{alerts::Change, call::Caller};

    /// The page that describes the body.
    const PAGE: &str = include_str!("../../../../docs/alerts.md");

    #[tokio::test]
    async fn it_gives_away_no_more_than_the_page_says() {
      let service = marked(|service| matches!(service, Service::Webhook { .. }));
      let table = PAGE.split("## ").find(|part| part.starts_with("The fields")).unwrap();
      let table = table.split("The kinds, ").next().unwrap();
      let names = table
        .lines()
        .filter_map(|line| line.strip_prefix("| `")?.split('`').next());
      let listed: Vec<_> = names.collect();
      assert_eq!(listed.len(), 18);
      for message in messages() {
        let (request, _) = try_message(&service, &message, Reply::status(200)).await;
        assert_eq!(leaks::forbidden(&request.body), BTreeSet::new());
        assert_eq!(leaks::unlisted(&request.body, &listed), BTreeSet::new());
        assert_eq!(
          leaks::find(request.path.as_bytes()),
          BTreeSet::from([Place::WebhookPath])
        );
        for (name, value) in &request.headers {
          let expected = if name == "x-token" {
            BTreeSet::from([Place::WebhookHeader])
          } else {
            BTreeSet::new()
          };
          assert_eq!(leaks::find(value.as_bytes()), expected, "{name}");
        }
      }
    }

    #[tokio::test]
    async fn it_posts_the_header_in_place_of_a_password() {
      let service = hook("http://sam:pw@box.lan/hook?a=b", Some(("Authorization", "Bearer 0000")));
      let (request, _) = try_message(&service, &Message::test(0), Reply::status(200)).await;
      assert_eq!((request.method.as_str(), request.path.as_str()), ("POST", "/hook?a=b"));
      assert_eq!(request.header("authorization"), Some("Bearer 0000"));
      assert_eq!(request.header("content-type"), Some("application/json"));
    }

    #[test]
    fn it_sends_the_examples_of_the_page() {
      let blocks = PAGE
        .split("```json\n")
        .skip(1)
        .map(|block| block.split("```").next().unwrap());
      let examples: Vec<Value> = blocks.map(|block| serde_json::from_str(block).unwrap()).collect();
      let id = examples[0]["id"].as_str().unwrap().to_owned();
      let mut start = change(disk("tank", Some(93.0)), false);
      start.at = 1_798_412_650_000;
      start.alert.id = id.try_into().unwrap();
      let mut end = Change {
        at: start.at + 3_000_000,
        is_end: true,
        ..start.clone()
      };
      end.alert.trouble = disk("tank", Some(88.0));
      let test_id = examples[2]["id"].as_str().unwrap().to_owned().try_into().unwrap();
      let messages = [
        start.into(),
        end.into(),
        Message::test(1_798_412_650_000).with_id(test_id),
      ];
      assert_eq!(examples.len(), messages.len());
      for (mut example, message) in examples.into_iter().zip(messages) {
        example["sender"]["version"] = json!(env!("CARGO_PKG_VERSION"));
        assert_eq!(serde_json::to_value(body(&message)).unwrap(), example);
      }
    }

    #[test]
    fn it_sends_latency_in_milliseconds_even_when_the_last_value_is_missing() {
      let mut sent = Vec::new();
      for message in messages() {
        let data = serde_json::to_value(body(&message)).unwrap();
        if data["kind"] == "latency" {
          assert_eq!(data["unit"], "milliseconds");
          assert_eq!(data["limit"], json!(90.0));
          assert_eq!(data["minutes"], 5);
          assert_eq!(data["reason"], Value::Null);
          sent.push(json!([data["state"], data["value"]]));
        }
      }
      assert_eq!(
        sent,
        [json!(["started", 93.4]), json!(["ended", 93.4]), json!(["ended", null])]
      );
    }

    #[tokio::test]
    async fn it_works_with_any_address_of_the_user() {
      let sites = [
        Site::http(),
        Site::https(Certificate::SelfSigned),
        Site::https(Certificate::Expired),
      ];
      for site in sites {
        let address = site.url().replace("://", "://sam:pw@") + "/hook";
        let outcome = send(&Caller::new(), &hook(&address, None), &Message::test(0), NOW).await;
        assert_eq!((outcome.answer, outcome.verdict), (Ok(200), Verdict::Arrived(None)));
        assert_eq!(site.requests()[0].header("authorization"), Some("Basic c2FtOnB3"));
      }
    }
  }

  mod verdict {
    use std::time::Duration;

    use mako_model::CallFailure;
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test]
    async fn it_reads_the_number_and_how_long_to_wait() {
      let service = hook("http://box.lan/hook", None);
      for (status, expected) in [
        (200, Verdict::Arrived(None)),
        (204, Verdict::Arrived(None)),
        (299, Verdict::Arrived(None)),
        (400, Verdict::MessageRefused),
        (413, Verdict::MessageRefused),
        (415, Verdict::MessageRefused),
        (422, Verdict::MessageRefused),
        (401, Verdict::KeyRefused),
        (403, Verdict::KeyRefused),
        (404, Verdict::KeyRefused),
        (410, Verdict::KeyRefused),
        (408, Verdict::TryLater(None)),
        (429, Verdict::TryLater(None)),
        (500, Verdict::TryLater(None)),
      ] {
        let (_, outcome) = try_message(&service, &Message::test(0), Reply::status(status)).await;
        assert_eq!(outcome.verdict, expected, "{status}");
        let is_there = expected == Verdict::Arrived(None);
        assert_eq!(
          outcome.answer,
          if is_there {
            Ok(status)
          } else {
            Err(CallFailure::Status(status))
          }
        );
      }
      let busy = Reply::status(503).with_header("retry-after", "120");
      let (_, outcome) = try_message(&service, &Message::test(0), busy).await;
      assert_eq!(outcome.verdict, Verdict::TryLater(wait(Some(Duration::from_secs(120)))));
    }
  }
}
