//! Sentry, its own service or a server of the user, over the envelopes that take its events.
//!
//! The request and the answers come from its docs as they were on 2026-12-27. Nobody has tried them on a real project:
//! <https://develop.sentry.dev/sdk/foundations/transport/authentication/>,
//! <https://develop.sentry.dev/sdk/foundations/envelopes/>,
//! <https://develop.sentry.dev/sdk/foundations/envelopes/event-payloads/> and
//! <https://develop.sentry.dev/sdk/foundations/transport/rate-limiting/>.
//!
//! Nothing that goes to this address can close an issue. So an end is one more event in the issue of its start.

use std::time::Duration;

use mako_model::{Bytes, Dsn, Secret};
use reqwest::Url;
use serde::{Serialize, Serializer};

use super::{
  wait,
  words::{self, Field, VERSION},
};
use crate::{
  call::{Answer, Call, Method},
  message::{self, Facts, Kind, Message, State, Verdict},
};

/// The headers of an answer that count.
pub(super) const HEADERS: [&str; 1] = [LIMITS];
const LIMITS: &str = "x-sentry-rate-limits";
/// How many characters a tag holds.
const TAG: usize = 200;
/// How long to wait after too many events, if Sentry does not say.
const TOO_MANY: Duration = Duration::from_secs(60);

#[derive(Serialize)]
struct Event<'a> {
  event_id: &'a str,
  timestamp: String,
  platform: &'static str,
  level: &'static str,
  message: String,
  /// The ID of the alert, so its start and its end land in one issue, and no other alert does.
  fingerprint: [String; 1],
  tags: Tags,
}

#[derive(Serialize)]
struct Item {
  #[serde(rename = "type")]
  kind: &'static str,
  length: usize,
}

#[derive(Serialize)]
struct Start<'a> {
  event_id: &'a str,
  sent_at: String,
}

struct Tags(Vec<Field>);

impl Serialize for Tags {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_map(self.0.iter().map(|field| (field.tag, tag(&field.value))))
  }
}

/// The request for a message, or nothing if this is no DSN.
pub(super) fn call(dsn: &Secret, message: &Message, now: i64) -> Option<Call> {
  let dsn = Dsn::parse(dsn.expose()).ok()?;
  let address = address(dsn.url())?;
  let method = Method::Post;
  // The certificate of a server of the user is up to the user, as with a webhook.
  let call = if dsn.is_hosted() {
    Call::fixed(method, &address)
  } else {
    Call::own(method, &address)
  };
  let call = call
    .with_header("content-type", "application/x-sentry-envelope")
    .with_header("x-sentry-auth", &auth(dsn.url()))
    .with_body(envelope(message, now));
  Some(call)
}

/// What to do after an answer. Each one can ask for a wait, also one that took the event.
pub(super) fn verdict(answer: &Answer) -> Verdict {
  let limit = limit(answer);
  match answer.status {
    200..=299 => Verdict::Arrived(wait(limit)),
    400 | 413 => Verdict::MessageRefused,
    401 | 403 | 404 => Verdict::KeyRefused,
    429 => Verdict::TryLater(wait(limit.or(answer.retry_after).or(Some(TOO_MANY)))),
    _ => Verdict::TryLater(wait(limit.or(answer.retry_after))),
  }
}

/// Where the events go: the address of the DSN with no key, and with the number of the project behind `api`.
fn address(dsn: &Url) -> Option<String> {
  let mut url = dsn.clone();
  let (path, project) = dsn.path().rsplit_once('/')?;
  url.set_path(&format!("{path}/api/{project}/envelope/"));
  url.set_username("").ok()?;
  url.set_password(None).ok()?;
  Some(url.into())
}

fn auth(dsn: &Url) -> String {
  let key = dsn.username();
  // Old servers have a second key, which they want to see.
  let secret = dsn.password().map(|secret| format!(", sentry_secret={secret}"));
  let secret = secret.unwrap_or_default();
  format!("Sentry sentry_version=7, sentry_client=mako/{VERSION}, sentry_key={key}{secret}")
}

/// The name of a kind for a search in Sentry.
const fn code(kind: Kind) -> &'static str {
  match kind {
    Kind::AgentUpdate => "agent_update",
    Kind::AppCrashed => "app_crashed",
    Kind::AppNeedsAction => "app_needs_action",
    Kind::AppUpdate => "app_update",
    Kind::Cpu => "cpu",
    Kind::CpuTemperature => "cpu_temperature",
    Kind::Disk => "disk_nearly_full",
    Kind::Download => "download",
    Kind::Gpu => "gpu",
    Kind::GpuTemperature => "gpu_temperature",
    Kind::HostDown => "host_down",
    Kind::Latency => "latency",
    Kind::Load => "load",
    Kind::Memory => "memory",
    Kind::Upload => "upload",
  }
}

/// Three lines of JSON: the envelope, what is in it, and the event.
fn envelope(message: &Message, now: i64) -> Vec<u8> {
  let id = uuid(message.event());
  let (level, note) = match message.state() {
    State::Ended(_) | State::Test => ("info", " Mako cannot close this issue: resolve it here."),
    State::Started(_) => ("error", ""),
  };
  let first_line = words::first_line(message, now, str::to_owned);
  let event = Event {
    event_id: &id,
    timestamp: words::stamp(message.date()),
    platform: "other",
    level,
    // Sentry makes the title of the issue from the first line.
    message: format!("{first_line}\n{}{note}", words::sentence(message)),
    fingerprint: [message.id().to_string()],
    tags: Tags(tags(message)),
  };
  let start = Start {
    event_id: &id,
    sent_at: words::stamp(message::date(now)),
  };
  let event = json(&event);
  let item = Item {
    kind: "event",
    length: event.len(),
  };
  [json(&start), json(&item), event].join(&b'\n')
}

fn json(value: &impl Serialize) -> Vec<u8> {
  serde_json::to_vec(value).expect("plain fields always turn into JSON")
}

/// The longest limit in the answer that holds for events. Several stand behind each other with a comma, each as seconds,
/// kinds of data with `;` between them, and more that does not matter here.
fn limit(answer: &Answer) -> Option<Duration> {
  let (_, limits) = answer.headers.iter().find(|(name, _)| name == LIMITS)?;
  let limits = limits.split(',').filter_map(|limit| {
    let mut parts = limit.trim().split(':');
    let seconds: f64 = parts.next()?.trim().parse().ok()?;
    let kinds = parts.next().unwrap_or_default().trim();
    let is_ours = kinds.is_empty() || kinds.split(';').any(|kind| matches!(kind.trim(), "default" | "error"));
    is_ours.then(|| Duration::try_from_secs_f64(seconds).ok())?
  });
  limits.max()
}

/// The most of a text that fits in a tag.
fn tag(text: &str) -> String {
  let fits = |limit: &usize| message::cut(text, *limit).chars().count() <= TAG;
  let limit = (0..=TAG).rev().find(fits).unwrap_or_default();
  message::name(message::cut(text, limit), TAG)
}

fn tags(message: &Message) -> Vec<Field> {
  let state = match message.state() {
    State::Ended(_) => "ended",
    State::Started(_) => "started",
    State::Test => "test",
  };
  let mut tags = vec![Field {
    name: "State",
    tag: "state",
    value: state.into(),
  }];
  tags.extend(
    words::fields(message)
      .into_iter()
      .map(|field| match message.facts().map(Facts::kind) {
        Some(kind) if field.tag == "kind" => Field {
          value: code(kind).into(),
          ..field
        },
        _ => field,
      }),
  );
  tags.push(Field {
    value: VERSION.into(),
    ..words::sender()
  });
  tags
}

/// The ID as a random UUID of version 4, which has two places that are not random.
fn uuid(id: Bytes<16>) -> String {
  let mut text = id.to_string();
  let variant = match &text[16..17] {
    "0" | "4" | "8" | "c" => "8",
    "1" | "5" | "9" | "d" => "9",
    "2" | "6" | "a" | "e" => "a",
    _ => "b",
  };
  text.replace_range(16..17, variant);
  text.replace_range(12..13, "4");
  text
}

#[cfg(test)]
mod tests {
  use mako_model::Service;
  use mako_stand_in::{Received, Reply};
  use serde_json::{Value, json};

  use super::*;
  use crate::{
    destination::tests::{marked, try_message},
    message::tests::{change, disk, messages},
  };

  const DSN: &str = "https://00000000000000000000000000000000@o0.ingest.sentry.io/0";

  fn lines(envelope: &[u8]) -> Vec<Value> {
    let lines = envelope.split(|byte| *byte == b'\n');
    lines.map(|line| serde_json::from_slice(line).unwrap()).collect()
  }

  async fn sent(dsn: &str, message: &Message) -> Received {
    try_message(&service(dsn), message, Reply::status(200)).await.0
  }

  fn service(dsn: &str) -> Service {
    Service::Sentry {
      dsn: Some(Secret::new(dsn)),
    }
  }

  mod call {
    use std::collections::BTreeSet;

    use mako_stand_in::{
      Certificate, Site,
      leaks::{self, Place},
    };
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::{alerts::Change, call::Caller, destination::send};

    #[tokio::test]
    async fn it_gives_away_no_more_than_the_spec_allows() {
      let service = marked(|service| matches!(service, Service::Sentry { .. }));
      let tags = [
        "state",
        "host",
        "rule",
        "kind",
        "reason",
        "disk",
        "app",
        "value",
        "last_value",
        "limit",
        "minutes",
        "current_version",
        "new_version",
        "started",
        "ended",
        "time",
        "alert_id",
        "mako",
      ];
      let tags = tags.map(|name| format!("tags.{name}"));
      let mut listed = vec![
        "event_id",
        "timestamp",
        "platform",
        "level",
        "message",
        "fingerprint",
        "tags",
      ];
      listed.extend(tags.iter().map(String::as_str));
      for message in messages() {
        let (request, _) = try_message(&service, &message, Reply::status(200)).await;
        assert_eq!(leaks::forbidden(&request.body), BTreeSet::new());
        assert_eq!(leaks::find(request.path.as_bytes()), BTreeSet::new());
        let parts: Vec<_> = request.body.split(|byte| *byte == b'\n').collect();
        assert_eq!(leaks::unlisted(parts[0], &["event_id", "sent_at"]), BTreeSet::new());
        assert_eq!(leaks::unlisted(parts[1], &["type", "length"]), BTreeSet::new());
        assert_eq!(leaks::unlisted(parts[2], &listed), BTreeSet::new());
        for (name, value) in &request.headers {
          let expected = if name == "x-sentry-auth" {
            BTreeSet::from([Place::SentryKey])
          } else {
            BTreeSet::new()
          };
          assert_eq!(leaks::find(value.as_bytes()), expected, "{name}");
        }
      }
    }

    #[tokio::test]
    async fn it_posts_an_event_with_the_facts() {
      let mut change = change(disk("Büro", Some(93.0)), false);
      change.at = 1_798_412_650_000;
      change.alert.id = "0f3c9a5be1d24c7f8a6b2d90e4c1f357".to_owned().try_into().unwrap();
      let message = change.into();
      let request = sent(DSN, &message).await;
      assert_eq!(
        (request.method.as_str(), request.path.as_str()),
        ("POST", "/api/0/envelope/")
      );
      assert_eq!(request.header("content-type"), Some("application/x-sentry-envelope"));
      let auth = format!(
        "Sentry sentry_version=7, sentry_client=mako/{VERSION}, sentry_key={}",
        "0".repeat(32)
      );
      assert_eq!(request.header("x-sentry-auth"), Some(auth.as_str()));
      let parts = lines(&request.body);
      let id = parts[0]["event_id"].as_str().unwrap();
      let length = request.body.split(|byte| *byte == b'\n').next_back().unwrap().len();
      assert_eq!(parts[1], json!({"type": "event", "length": length}));
      let expected = json!({
        "event_id": id,
        "timestamp": "2026-12-27T23:04:10Z",
        "platform": "other",
        "level": "error",
        "message": "nas-01: disk Büro over 90% full, now 93%\nA disk or pool is over its limit.",
        "fingerprint": ["0f3c9a5be1d24c7f8a6b2d90e4c1f357"],
        "tags": {
          "state": "started",
          "host": "nas-01",
          "rule": "Disks",
          "kind": "disk_nearly_full",
          "disk": "Büro",
          "value": "93%",
          "limit": "90%",
          "started": "2026-12-27 23:04 UTC",
          "alert_id": "0f3c9a5be1d24c7f8a6b2d90e4c1f357",
          "mako": VERSION,
        },
      });
      assert_eq!(parts[2], expected);
    }

    #[tokio::test]
    async fn it_puts_an_end_in_the_issue_of_its_start_with_an_id_of_its_own() {
      let start = change(disk("tank", Some(93.0)), false);
      let end = Change {
        is_end: true,
        ..start.clone()
      };
      let (start, end) = (Message::from(start), Message::from(end));
      let events = [&start, &start, &end].map(|message| lines(&envelope(message, 9000))[2].clone());
      let ids = events.each_ref().map(|event| event["event_id"].as_str().unwrap());
      assert_eq!(ids[0], ids[1]);
      assert_ne!(ids[0], ids[2]);
      assert_eq!(events[0]["fingerprint"], events[2]["fingerprint"]);
      assert_ne!(events[0]["fingerprint"][0], ids[0]);
      assert_eq!(events[2]["level"], "info");
      let text = events[2]["message"].as_str().unwrap();
      assert!(
        text.ends_with("say which. Mako cannot close this issue: resolve it here."),
        "{text}"
      );
    }

    #[tokio::test]
    async fn it_reaches_a_server_of_the_user_and_checks_only_sentry() {
      for site in [Site::http(), Site::https(Certificate::SelfSigned)] {
        let dsn = site.url().replace("://", "://aa:bb@") + "/errors/7";
        let outcome = send(&Caller::new(), &service(&dsn), &Message::test(0), 0).await;
        assert_eq!(outcome.verdict, Verdict::Arrived(None));
        let request = site.requests().remove(0);
        assert_eq!(request.path, "/errors/api/7/envelope/");
        let auth = request.header("x-sentry-auth").unwrap();
        assert!(auth.ends_with("sentry_key=aa, sentry_secret=bb"), "{auth}");
        assert_eq!(request.header("authorization"), None);
      }
      let call = |dsn: &str| super::super::call(&Secret::new(dsn), &Message::test(0), 0).unwrap();
      assert_eq!(
        call(DSN).fixed_url(),
        Some("https://o0.ingest.sentry.io/api/0/envelope/")
      );
      assert_eq!(call("https://aa@errors.lan/1").fixed_url(), None);
    }

    #[test]
    fn it_says_when_it_goes_out() {
      let start = &lines(&envelope(&Message::test(0), 1_798_412_651_000))[0];
      assert_eq!(start["sent_at"], "2026-12-27T23:04:11Z");
    }
  }

  mod tag {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_holds_200_characters_and_no_half_ones() {
      assert_eq!(tag(&"a".repeat(200)), "a".repeat(200));
      assert_eq!(tag(&"e\u{301}".repeat(150)), "e\u{301}".repeat(100));
      assert_eq!(tag(&format!("a{}", "\u{301}".repeat(300))), "unnamed");
    }
  }

  mod uuid {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_marks_a_random_id_as_version_4() {
      let id = "ffffffffffffffffffffffffffffffff".to_owned().try_into().unwrap();
      assert_eq!(uuid(id), "ffffffffffff4fffbfffffffffffffff");
      for _ in 0..50 {
        let text = uuid(Bytes::random().unwrap());
        assert!(
          text.len() == 32 && &text[12..13] == "4" && "89ab".contains(&text[16..17]),
          "{text}"
        );
      }
    }
  }

  mod verdict {
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test]
    async fn it_reads_the_number_and_the_limits() {
      let limits = |status, limits| Reply::status(status).with_header("X-Sentry-Rate-Limits", limits);
      let time = |seconds| wait(Some(Duration::from_secs(seconds)));
      for (reply, expected) in [
        (Reply::status(200).with_body("{\"id\":\"00\"}"), Verdict::Arrived(None)),
        (limits(200, "60:error:key"), Verdict::Arrived(time(60))),
        (limits(200, "60:transaction:key"), Verdict::Arrived(None)),
        (Reply::status(400), Verdict::MessageRefused),
        (Reply::status(413), Verdict::MessageRefused),
        (Reply::status(401), Verdict::KeyRefused),
        (Reply::status(403), Verdict::KeyRefused),
        (Reply::status(404), Verdict::KeyRefused),
        (Reply::status(429), Verdict::TryLater(time(60))),
        (
          Reply::status(429).with_header("retry-after", "2700"),
          Verdict::TryLater(time(2700)),
        ),
        (
          limits(429, "2700:default;error;security:organization").with_header("retry-after", "5"),
          Verdict::TryLater(time(2700)),
        ),
        (
          limits(429, "9000:transaction:key, 10:error:project:quota, 50::organization"),
          Verdict::TryLater(time(50)),
        ),
        (limits(429, "soon, :, 5"), Verdict::TryLater(time(5))),
        (Reply::status(500), Verdict::TryLater(None)),
      ] {
        let (_, outcome) = try_message(&service(DSN), &Message::test(0), reply.clone()).await;
        assert_eq!(outcome.verdict, expected, "{reply:?}");
      }
    }
  }
}
