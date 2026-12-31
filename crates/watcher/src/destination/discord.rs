//! Discord, over the webhook of a channel.
//!
//! The request and the answers come from its docs as they were on 2026-12-27. Nobody has tried them on a real channel:
//! <https://docs.discord.com/developers/resources/webhook>,
//! <https://docs.discord.com/developers/resources/message>,
//! <https://docs.discord.com/developers/topics/rate-limits> and
//! <https://docs.discord.com/developers/topics/opcodes-and-status-codes>.
//!
//! The flag that turns previews of links off would hide Mako's own card too. So `plain` changes each name so that
//! Discord finds no link in it.

use std::time::Duration;

use mako_model::Secret;
use reqwest::Url;
use serde::Serialize;
use serde_json::Value;

use super::words::{self, VERSION};
use crate::{
  call::{Answer, Call, Method},
  message::{Message, Scope, State, Verdict, Wait},
};

const GLOBAL: &str = "x-ratelimit-global";
/// The headers of an answer that count.
pub(super) const HEADERS: [&str; 3] = [GLOBAL, RESET_AFTER, SCOPE];
const RESET_AFTER: &str = "x-ratelimit-reset-after";
const SCOPE: &str = "x-ratelimit-scope";
/// The code in the answer for a webhook that somebody removed.
const UNKNOWN_WEBHOOK: i64 = 10_015;

#[derive(Serialize)]
struct Body {
  allowed_mentions: Mentions,
  /// What a phone shows.
  content: String,
  embeds: [Card; 1],
}

#[derive(Serialize)]
struct Card {
  color: u32,
  description: &'static str,
  fields: Vec<CardField>,
  footer: Footer,
  title: &'static str,
}

#[derive(Serialize)]
struct CardField {
  inline: bool,
  name: &'static str,
  value: String,
}

#[derive(Serialize)]
struct Footer {
  text: String,
}

/// Who a message may call. Nobody, whatever a name says.
#[derive(Serialize)]
struct Mentions {
  parse: [&'static str; 0],
}

pub(super) fn call(address: &Secret, message: &Message, now: i64) -> Call {
  let (color, title) = match message.state() {
    State::Ended(_) => (0x8d9692, "Ended"),
    State::Started(_) => (0xd9534f, "Started"),
    State::Test => (0x4a7bd0, "Test"),
  };
  let fields = words::fields(message).into_iter().map(|field| CardField {
    inline: true,
    name: field.name,
    value: plain(&field.value),
  });
  // A name has at most 800 bytes, so with a sign before each letter it still fits in the 1,024 characters of a field.
  let body = Body {
    allowed_mentions: Mentions {
      parse: [],
    },
    content: words::first_line(message, now, plain),
    embeds: [Card {
      color,
      description: words::sentence(message),
      fields: fields.collect(),
      footer: Footer {
        text: format!("Mako {VERSION}"),
      },
      title,
    }],
  };
  Call::fixed(Method::Post, &waiting(address))
    .with_header("content-type", "application/json")
    .with_body(serde_json::to_vec(&body).expect("plain fields always turn into JSON"))
}

/// Whether the answer says that the thread in the address is not there. That Discord uses another code than the one for
/// a webhook is a guess from its list of codes.
pub(super) fn lacks_thread(address: &Secret, answer: &Answer) -> bool {
  if answer.status != 404 {
    return false;
  }
  let has_thread = Url::parse(address.expose()).is_ok_and(|url| url.query_pairs().any(|(name, _)| name == "thread_id"));
  has_thread
    && json(answer)["code"]
      .as_i64()
      .is_some_and(|code| code != UNKNOWN_WEBHOOK)
}

pub(super) fn verdict(answer: &Answer) -> Verdict {
  match answer.status {
    200..=299 => Verdict::Arrived(None),
    400 => Verdict::MessageRefused,
    401 | 403 => Verdict::KeyRefused,
    404 => Verdict::Gone,
    429 => Verdict::TryLater(too_many(answer)),
    _ => Verdict::TryLater(super::wait(answer.retry_after)),
  }
}

fn json(answer: &Answer) -> Value {
  serde_json::from_slice(&answer.body).unwrap_or_default()
}

/// Puts a backslash before each sign that Discord would read as more than text.
fn plain(text: &str) -> String {
  let digits = text.bytes().take_while(u8::is_ascii_digit).count();
  let mut plain = String::new();
  let mut has_dot = false;
  for (at, letter) in text.char_indices() {
    let is_sign = match letter {
      // Bold, code and the like, a spoiler, a link with a name, a mention, a time, an emoji and a web address.
      '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '[' | ']' | ':' | '@' => true,
      // A heading, a list or a quote.
      '#' | '-' | '+' | '>' => at == 0,
      // A list with numbers.
      '.' | ')' => at > 0 && at == digits && matches!(text[at + 1..].chars().next(), None | Some(' ')),
      // An invitation such as `discord.gg/name`, which needs no `https`.
      '/' => has_dot,
      _ => false,
    };
    has_dot = letter == '.' || has_dot && letter != ' ';
    if is_sign {
      plain.push('\\');
    }
    plain.push(letter);
  }
  plain
}

/// The longest wait that the answer names, and whether every webhook has to wait.
fn too_many(answer: &Answer) -> Option<Wait> {
  let body = json(answer);
  let header = |name: &str| {
    answer
      .headers
      .iter()
      .find(|(known, _)| known == name)
      .map(|(_, value)| value)
  };
  let named = header(RESET_AFTER).and_then(|value| value.parse().ok());
  let seconds = [body["retry_after"].as_f64(), named].into_iter().flatten();
  let times = seconds.filter_map(|seconds| Duration::try_from_secs_f64(seconds).ok());
  let is_global = body["global"] == true
    || header(GLOBAL).is_some_and(|value| value.eq_ignore_ascii_case("true"))
    || header(SCOPE).is_some_and(|value| value == "global");
  times.chain(answer.retry_after).max().map(|time| Wait {
    scope: if is_global { Scope::Service } else { Scope::Destination },
    time,
  })
}

/// The address with the wish to hear whether Discord kept the message.
fn waiting(address: &Secret) -> String {
  Url::parse(address.expose()).map_or_else(
    // The call then fails, since this is no address.
    |_| String::new(),
    |mut url| {
      url.query_pairs_mut().append_pair("wait", "true");
      url.into()
    },
  )
}

#[cfg(test)]
mod tests {
  use mako_model::Service;
  use mako_stand_in::{Received, Reply};
  use serde_json::json;

  use super::*;
  use crate::{
    Now, StateFile, Watcher,
    destination::tests::{marked, try_message},
    message::tests::{change, disk, messages},
  };

  const ADDRESS: &str = "https://discord.com/api/webhooks/000000000000000000/PLACEHOLDER";

  fn body(request: &Received) -> Value {
    serde_json::from_slice(&request.body).unwrap()
  }

  fn service(address: &str) -> Service {
    Service::Discord {
      address: Some(Secret::new(address)),
    }
  }

  mod call {
    use std::collections::BTreeSet;

    use mako_stand_in::leaks::{self, Place};
    use pretty_assertions::assert_eq;

    use super::*;

    const FIELDS: [&str; 13] = [
      "allowed_mentions",
      "allowed_mentions.parse",
      "content",
      "embeds",
      "embeds.color",
      "embeds.description",
      "embeds.fields",
      "embeds.fields.inline",
      "embeds.fields.name",
      "embeds.fields.value",
      "embeds.footer",
      "embeds.footer.text",
      "embeds.title",
    ];

    #[tokio::test]
    async fn it_asks_for_an_answer_and_keeps_the_thread() {
      for (query, expected) in [("", "?wait=true"), ("?thread_id=5", "?thread_id=5&wait=true")] {
        let service = service(&format!("{ADDRESS}{query}"));
        let (request, _) = try_message(&service, &Message::test(0), Reply::status(200)).await;
        let path = format!("/api/webhooks/000000000000000000/PLACEHOLDER{expected}");
        assert_eq!((request.method, request.path), ("POST".to_owned(), path));
      }
      let call = super::super::call(&Secret::new(ADDRESS), &Message::test(0), 0);
      assert_eq!(call.fixed_url(), Some(format!("{ADDRESS}?wait=true").as_str()));
    }

    #[tokio::test]
    async fn it_drops_what_somebody_added_to_the_address_in_the_file() {
      let folder = tempfile::tempdir().unwrap();
      let item = json!({
        "id": "0000000000000001",
        "value": {
          "name": "Place",
          "service": {"discord": {"address": format!("{ADDRESS}?with_components=true&thread_id=5&wait=false")}},
        },
        "version": 7,
      });
      let contents = json!({"format": 1, "id": "0".repeat(32), "setup": {"destinations": [item]}});
      mako_files::save(&folder.path().join("watcher.json"), contents.to_string().as_bytes()).unwrap();
      let watcher = Watcher::open(StateFile::new(folder.path()), Now::default()).unwrap();
      let item = &watcher.setup().destinations[0];
      assert_eq!(
        (item.id().to_string().as_str(), item.version()),
        ("0000000000000001", 7)
      );
      let (request, _) = try_message(item.value().service(), &Message::test(0), Reply::status(200)).await;
      assert_eq!(
        request.path,
        "/api/webhooks/000000000000000000/PLACEHOLDER?thread_id=5&wait=true"
      );
    }

    #[tokio::test]
    async fn it_gives_away_no_more_than_the_spec_allows() {
      let service = marked(|service| matches!(service, Service::Discord { .. }));
      for message in messages() {
        let (request, _) = try_message(&service, &message, Reply::status(200)).await;
        assert_eq!(leaks::forbidden(&request.body), BTreeSet::new());
        assert_eq!(leaks::unlisted(&request.body, &FIELDS), BTreeSet::new());
        assert_eq!(
          leaks::find(request.path.as_bytes()),
          BTreeSet::from([Place::DiscordAddress])
        );
        assert_eq!(
          leaks::find(format!("{:?}", request.headers).as_bytes()),
          BTreeSet::new()
        );
      }
    }

    #[tokio::test]
    async fn it_shows_one_line_and_one_card() {
      let mut change = change(disk("tank", Some(93.0)), false);
      change.at = 9000;
      change.alert.id = "0f3c9a5be1d24c7f8a6b2d90e4c1f357".to_owned().try_into().unwrap();
      let (request, _) = try_message(&service(ADDRESS), &change.into(), Reply::status(200)).await;
      let field = |name: &str, value: &str| json!({"inline": true, "name": name, "value": value});
      let expected = json!({
        "allowed_mentions": {"parse": []},
        "content": "nas-01: disk tank over 90% full, now 93%",
        "embeds": [{
          "color": 0xd9534f,
          "description": "A disk or pool is over its limit.",
          "fields": [
            field("Host", "nas-01"),
            field("Rule", "Disks"),
            field("Kind", "Disk nearly full"),
            field("Disk or pool", "tank"),
            field("Value", "93%"),
            field("Limit", "90%"),
            field("Started", "1970-01-01 00\\:00 UTC"),
            field("Alert ID", "0f3c9a5be1d24c7f8a6b2d90e4c1f357"),
          ],
          "footer": {"text": format!("Mako {VERSION}")},
          "title": "Started",
        }],
      });
      assert_eq!(body(&request), expected);
    }

    #[tokio::test]
    async fn it_stays_within_the_limits_with_the_longest_names() {
      for letter in ["*", "*\u{301}", "漢", "\\"] {
        let name = letter.repeat(300);
        let mut change = change(disk(&name, Some(93.0)), false);
        (change.alert.host_name, change.alert.rule_name) = (name.clone(), name);
        let (request, _) = try_message(&service(ADDRESS), &change.into(), Reply::status(200)).await;
        let body = body(&request);
        let length = |text: &Value| text.as_str().unwrap().chars().count();
        assert!(length(&body["content"]) <= 2000);
        let fields = body["embeds"][0]["fields"].as_array().unwrap();
        assert!(fields.iter().all(|field| length(&field["value"]) <= 1024));
        let all: usize = fields
          .iter()
          .map(|field| length(&field["name"]) + length(&field["value"]))
          .sum();
        assert!(all < 5000, "{all}");
      }
    }

    #[tokio::test]
    async fn it_turns_every_name_into_plain_text() {
      for (name, expected) in [
        ("**nas**", r"\*\*nas\*\*"),
        ("`nas`", r"\`nas\`"),
        ("# nas", r"\# nas"),
        ("> nas", r"\> nas"),
        ("- nas", r"\- nas"),
        ("1. nas", r"1\. nas"),
        ("||nas||", r"\|\|nas\|\|"),
        ("[nas](https://a.example)", r"\[nas\](https\://a.example)"),
        ("https://a.example", r"https\://a.example"),
        ("discord.gg/nas", r"discord.gg\/nas"),
        ("@everyone", r"\@everyone"),
        ("<@1>", r"\<\@1>"),
        ("<#1>", r"\<#1>"),
        ("<t:0>", r"\<t\:0>"),
        (":smile:", r"\:smile\:"),
        ("nas\\", r"nas\\"),
        ("/srv", "/srv"),
        ("nas-01.lan", "nas-01.lan"),
      ] {
        let mut change = change(disk(name, None), true);
        (change.alert.host_name, change.alert.rule_name) = (name.into(), name.into());
        let (request, _) = try_message(&service(ADDRESS), &change.into(), Reply::status(200)).await;
        let body = body(&request);
        // The first line cuts a name of more than 20 letters.
        if name.len() <= 20 {
          let line = format!("Ended: {expected}, disk {expected} over 90% full");
          assert_eq!(body["content"], line);
        }
        for at in [0, 1, 3] {
          assert_eq!(body["embeds"][0]["fields"][at]["value"], expected);
        }
        assert_eq!(body["allowed_mentions"], json!({"parse": []}));
      }
    }
  }

  mod verdict {
    use mako_model::CallFailure;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::message::Outcome;

    async fn verdict(address: &str, reply: Reply) -> Outcome {
      try_message(&service(address), &Message::test(0), reply).await.1
    }

    #[tokio::test]
    async fn it_reads_the_number() {
      for (status, expected) in [
        (200, Verdict::Arrived(None)),
        (204, Verdict::Arrived(None)),
        (400, Verdict::MessageRefused),
        (401, Verdict::KeyRefused),
        (403, Verdict::KeyRefused),
        (404, Verdict::Gone),
        (500, Verdict::TryLater(None)),
      ] {
        assert_eq!(
          verdict(ADDRESS, Reply::status(status)).await.verdict,
          expected,
          "{status}"
        );
      }
    }

    #[tokio::test]
    async fn it_tells_a_missing_thread_from_a_webhook_that_is_gone() {
      let threaded = format!("{ADDRESS}?thread_id=5");
      let answer = |code: i64| Reply::status(404).with_body(json!({"code": code, "message": "Unknown"}).to_string());
      assert_eq!(verdict(&threaded, answer(10_015)).await.verdict, Verdict::Gone);
      assert_eq!(verdict(&threaded, Reply::status(404)).await.verdict, Verdict::Gone);
      assert_eq!(verdict(ADDRESS, answer(10_003)).await.verdict, Verdict::Gone);
      let outcome = verdict(&threaded, answer(10_003)).await;
      assert_eq!(
        (outcome.answer, outcome.verdict),
        (Err(CallFailure::NoThread), Verdict::KeyRefused)
      );
    }

    #[tokio::test]
    async fn it_waits_the_longest_time_and_says_for_whom() {
      let limited = |seconds: f64, is_global: bool| {
        let body = json!({"message": "You are being rate limited.", "retry_after": seconds, "global": is_global});
        Reply::status(429).with_body(body.to_string())
      };
      for (reply, scope, millis) in [
        (limited(64.57, false), Scope::Destination, 64_570),
        (
          limited(64.57, false).with_header("Retry-After", "65"),
          Scope::Destination,
          65_000,
        ),
        (
          limited(1.0, false).with_header("X-RateLimit-Reset-After", "2.5"),
          Scope::Destination,
          2500,
        ),
        (
          limited(1.0, false).with_header("X-RateLimit-Scope", "shared"),
          Scope::Destination,
          1000,
        ),
        (limited(1.0, true), Scope::Service, 1000),
        (
          limited(1.0, false).with_header("X-RateLimit-Global", "true"),
          Scope::Service,
          1000,
        ),
        (
          limited(1.0, false).with_header("X-RateLimit-Scope", "global"),
          Scope::Service,
          1000,
        ),
        (
          Reply::status(429).with_header("Retry-After", "3"),
          Scope::Destination,
          3000,
        ),
      ] {
        let expected = Wait {
          scope,
          time: Duration::from_millis(millis),
        };
        let outcome = verdict(ADDRESS, reply.clone()).await;
        assert_eq!(outcome.verdict, Verdict::TryLater(Some(expected)), "{reply:?}");
      }
      assert_eq!(
        verdict(ADDRESS, Reply::status(429)).await.verdict,
        Verdict::TryLater(None)
      );
    }
  }
}
