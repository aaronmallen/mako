//! The checks of the keys and addresses that a user pastes. They look at the text alone: no name is looked up and no
//! address is called. Each gives back the text to keep.

use std::fmt;

use getset::{CopyGetters, Getters};
use url::Url;

use super::check::Problem;

/// How many characters an address has at most.
const ADDRESS: usize = 2000;
const HEADER_NAME: usize = 100;
const HEADER_VALUE: usize = 4000;
const PAGER_DUTY_KEY: usize = 32;
/// The headers that Mako sets itself, or that would change where a message ends.
const RESERVED: [&str; 6] = [
  "connection",
  "content-length",
  "content-type",
  "host",
  "transfer-encoding",
  "user-agent",
];

/// The address that Sentry gives to a project, which holds its key.
#[derive(Clone, CopyGetters, Eq, Getters, PartialEq)]
pub struct Dsn {
  /// Whether it belongs to Sentry's own service, and not to a server of the user.
  #[getset(get_copy = "pub")]
  is_hosted: bool,
  /// The user name is the public key, and the last part of the path is the number of the project.
  #[getset(get = "pub")]
  url: Url,
}

impl Dsn {
  pub fn parse(text: &str) -> Result<Self, Problem> {
    let wrong = |problem| match problem {
      Problem::NotWeb | Problem::WrongAddress => Problem::NotDsn,
      problem => problem,
    };
    let mut url = parse(text).map_err(wrong)?;
    if url.username().is_empty() {
      return Err(Problem::NotDsn);
    }
    let path = url.path().trim_end_matches('/').to_owned();
    if !path.rsplit('/').next().is_some_and(is_number) {
      return Err(Problem::NoProject);
    }
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);
    // A name with a dot at its end is the same one.
    let is_hosted = url.host_str().is_some_and(|host| {
      let host = host.strip_suffix('.').unwrap_or(host);
      host == "sentry.io" || host.ends_with(".sentry.io")
    });
    // The key never goes to Sentry in the open, also when somebody typed it so.
    if is_hosted && url.scheme() == "http" {
      url
        .set_port(None)
        .and_then(|()| url.set_scheme("https"))
        .map_err(|()| Problem::NotDsn)?;
    }
    Ok(Self {
      is_hosted,
      url,
    })
  }
}

impl fmt::Debug for Dsn {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("Dsn")
      .field("is_hosted", &self.is_hosted)
      .finish_non_exhaustive()
  }
}

pub fn discord(text: &str) -> Result<String, Problem> {
  let wrong = |problem| match problem {
    Problem::NotWeb | Problem::WrongAddress => Problem::NotDiscord,
    problem => problem,
  };
  let url = parse(text).map_err(wrong)?;
  let host = url.host_str().unwrap_or_default();
  let site = ["ptb.", "canary."]
    .iter()
    .find_map(|front| host.strip_prefix(front))
    .unwrap_or(host);
  let is_bare = url.port().is_none() && url.username().is_empty() && url.password().is_none();
  if !matches!(site, "discord.com" | "discordapp.com") || !is_bare {
    return Err(Problem::NotDiscord);
  }
  if url.scheme() != "https" {
    return Err(Problem::PlainHttp);
  }
  let is_version = |part: &str| part.strip_prefix('v').is_some_and(is_number);
  let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
  let rest = match parts.as_slice() {
    ["api", "webhooks", rest @ ..] => rest,
    ["api", version, "webhooks", rest @ ..] if is_version(version) => rest,
    _ => return Err(Problem::NotDiscord),
  };
  match rest {
    [] | [_] => return Err(Problem::CutShort),
    [number, code] if is_number(number) && code.bytes().all(is_code) => {}
    _ => return Err(Problem::NotDiscord),
  }
  let thread = url
    .query_pairs()
    .find(|(name, value)| name == "thread_id" && is_number(value))
    .map_or_else(String::new, |(_, number)| format!("?thread_id={number}"));
  Ok(format!("https://{host}/{}{thread}", parts.join("/")))
}

pub fn header_name(text: &str) -> Result<String, Problem> {
  let name = limited(text, HEADER_NAME)?;
  let is_sign = |byte: u8| b"!#$%&'*+-.^_`|~".contains(&byte);
  if !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || is_sign(byte)) {
    return Err(Problem::WrongHeaderName);
  }
  if RESERVED.contains(&name.to_ascii_lowercase().as_str()) {
    return Err(Problem::ReservedHeader);
  }
  Ok(name.to_owned())
}

pub fn header_value(text: &str) -> Result<String, Problem> {
  let value = limited(text, HEADER_VALUE)?;
  if !value.bytes().all(|byte| matches!(byte, b' '..=b'~')) {
    return Err(Problem::WrongHeaderValue);
  }
  Ok(value.to_owned())
}

pub fn pager_duty(text: &str) -> Result<String, Problem> {
  let key = limited(text, usize::MAX)?;
  if !key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
    return Err(Problem::WrongKey);
  }
  if key.len() != PAGER_DUTY_KEY {
    return Err(Problem::WrongLength {
      expected: PAGER_DUTY_KEY,
      length: key.len(),
    });
  }
  Ok(key.to_owned())
}

/// Any address at `http` or `https`. The owner of Mako decided that its safety is up to the user.
pub fn web(text: &str) -> Result<String, Problem> {
  parse(text).map(|_| text.trim().to_owned())
}

fn is_code(byte: u8) -> bool {
  byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

fn is_number(text: &str) -> bool {
  !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Takes off the spaces around a text, and refuses one that is empty or too long.
fn limited(text: &str, most: usize) -> Result<&str, Problem> {
  let text = text.trim();
  let length = text.chars().count();
  match length {
    0 => Err(Problem::Missing),
    length if length > most => Err(Problem::TooLong {
      length,
      most,
    }),
    _ => Ok(text),
  }
}

fn parse(text: &str) -> Result<Url, Problem> {
  let text = limited(text, ADDRESS)?;
  let starts_with = |scheme: &str| {
    let start = text.as_bytes().get(..scheme.len());
    start.is_some_and(|start| start.eq_ignore_ascii_case(scheme.as_bytes()))
  };
  if !starts_with("http://") && !starts_with("https://") {
    return Err(Problem::NotWeb);
  }
  // The parser would leave a line break out without a word, and so change the address.
  if text
    .chars()
    .any(|character| character.is_whitespace() || character.is_control())
  {
    return Err(Problem::Space);
  }
  Url::parse(text).map_err(|_| Problem::WrongAddress)
}

#[cfg(test)]
mod tests {
  use super::*;

  const KEY: &str = "00000000000000000000000000000000";

  mod discord {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_only_a_thread_of_the_query() {
      for (typed, kept) in [
        (
          " https://discord.com/api/webhooks/123/a-B_0\n",
          "https://discord.com/api/webhooks/123/a-B_0",
        ),
        (
          "https://ptb.discord.com/api/v10/webhooks/1/a/",
          "https://ptb.discord.com/api/v10/webhooks/1/a",
        ),
        (
          "HTTPS://canary.DiscordApp.com/api/webhooks/1/a",
          "https://canary.discordapp.com/api/webhooks/1/a",
        ),
        (
          "https://discord.com/api/webhooks/1/a?wait=true&thread_id=42&x=1#top",
          "https://discord.com/api/webhooks/1/a?thread_id=42",
        ),
        (
          "https://discord.com/api/webhooks/1/a?thread_id=no",
          "https://discord.com/api/webhooks/1/a",
        ),
      ] {
        assert_eq!(discord(typed).as_deref(), Ok(kept));
      }
    }

    #[test]
    fn it_tells_each_way_to_be_wrong_apart() {
      for (typed, problem) in [
        ("", Problem::Missing),
        ("abc", Problem::NotDiscord),
        ("https://example.com/api/webhooks/1/a", Problem::NotDiscord),
        ("https://discord.com.example.com/api/webhooks/1/a", Problem::NotDiscord),
        ("https://evil.discord.com/api/webhooks/1/a", Problem::NotDiscord),
        ("https://sam@discord.com/api/webhooks/1/a", Problem::NotDiscord),
        ("https://discord.com:8443/api/webhooks/1/a", Problem::NotDiscord),
        ("https://discord.com/channels/1/2", Problem::NotDiscord),
        ("https://discord.com/api/webhooks/1/a/slack", Problem::NotDiscord),
        ("https://discord.com/api/webhooks/a/1", Problem::NotDiscord),
        ("http://discord.com/api/webhooks/1/a", Problem::PlainHttp),
        ("https://discord.com/api/webhooks/", Problem::CutShort),
        ("https://discord.com/api/webhooks/123", Problem::CutShort),
        ("https://discord.com/api/webhooks/1/a b", Problem::Space),
      ] {
        assert_eq!(discord(typed), Err(problem), "{typed}");
      }
    }
  }

  mod dsn {
    use super::*;

    mod parse {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_calls_sentry_itself_over_https_alone() {
        for (typed, is_hosted, kept) in [
          (
            "https://key@o0.ingest.sentry.io/7",
            true,
            "https://key@o0.ingest.sentry.io/7",
          ),
          ("http://key@sentry.io:80/7", true, "https://key@sentry.io/7"),
          ("http://key@sentry.io./7", true, "https://key@sentry.io./7"),
          (
            "http://key@o0.ingest.sentry.io./7",
            true,
            "https://key@o0.ingest.sentry.io./7",
          ),
          (
            "http://key@o0.ingest.us.sentry.io:8080/7/",
            true,
            "https://key@o0.ingest.us.sentry.io/7",
          ),
          (
            "http://key:old@box.lan:9000/sentry/7?a=1",
            false,
            "http://key:old@box.lan:9000/sentry/7",
          ),
          ("https://key@notsentry.io/7", false, "https://key@notsentry.io/7"),
          ("http://key@notsentry.io./7", false, "http://key@notsentry.io./7"),
        ] {
          let dsn = Dsn::parse(typed).unwrap();
          assert_eq!((dsn.is_hosted(), dsn.url().as_str()), (is_hosted, kept));
        }
      }

      #[test]
      fn it_tells_each_way_to_be_wrong_apart() {
        for (typed, problem) in [
          (" ", Problem::Missing),
          (KEY, Problem::NotDsn),
          ("ftp://key@sentry.io/7", Problem::NotDsn),
          ("https://sentry.io/7", Problem::NotDsn),
          ("https://key@sentry.io", Problem::NoProject),
          ("https://key@sentry.io/seven", Problem::NoProject),
        ] {
          assert_eq!(Dsn::parse(typed), Err(problem), "{typed}");
        }
      }
    }
  }

  mod header_name {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_refuses_the_headers_that_mako_sets() {
      for name in [
        "Connection",
        "Content-Length",
        "Content-Type",
        "Host",
        "Transfer-Encoding",
        "User-Agent",
      ] {
        assert_eq!(header_name(name), Err(Problem::ReservedHeader), "{name}");
      }
    }

    #[test]
    fn it_takes_letters_digits_and_the_signs_of_http() {
      assert_eq!(header_name(" Authorization ").as_deref(), Ok("Authorization"));
      let signs = "aZ09!#$%&'*+-.^_`|~";
      assert_eq!(header_name(signs).as_deref(), Ok(signs));
      for wrong in ["a b", "a:b", "é", "a\r\nb", "a/b"] {
        assert_eq!(header_name(wrong), Err(Problem::WrongHeaderName), "{wrong}");
      }
      let length = Problem::TooLong {
        length: 101,
        most: 100,
      };
      assert_eq!(header_name(&"a".repeat(101)), Err(length));
      assert_eq!(header_name(""), Err(Problem::Missing));
    }
  }

  mod header_value {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_takes_plain_ascii_on_one_line() {
      assert_eq!(header_value(" Bearer 0~! \n").as_deref(), Ok("Bearer 0~!"));
      assert_eq!(header_value(&"0".repeat(4000)).unwrap().len(), 4000);
      for wrong in ["a\r\nHost: b", "é", "a\tb", "a\0"] {
        assert_eq!(header_value(wrong), Err(Problem::WrongHeaderValue), "{wrong}");
      }
      let length = Problem::TooLong {
        length: 4001,
        most: 4000,
      };
      assert_eq!(header_value(&"0".repeat(4001)), Err(length));
      assert_eq!(header_value(" "), Err(Problem::Missing));
    }
  }

  mod pager_duty {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_takes_32_letters_and_digits() {
      assert_eq!(pager_duty(&format!(" {KEY}\n")).as_deref(), Ok(KEY));
      let length = Problem::WrongLength {
        expected: 32,
        length: 20,
      };
      assert_eq!(pager_duty(&KEY[..20]), Err(length));
      assert_eq!(pager_duty(&KEY.replacen('0', "-", 1)), Err(Problem::WrongKey));
      assert_eq!(pager_duty(""), Err(Problem::Missing));
    }
  }

  mod web {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_refuses_only_what_is_no_web_address() {
      for (typed, problem) in [
        ("", Problem::Missing),
        ("box.lan/hook", Problem::NotWeb),
        ("ftp://box.lan", Problem::NotWeb),
        ("http:box.lan", Problem::NotWeb),
        ("https://box.lan/a b", Problem::Space),
        ("https://box.lan/a\nb", Problem::Space),
        ("https://", Problem::WrongAddress),
        ("https://[::1", Problem::WrongAddress),
        ("https://box.lan:99999", Problem::WrongAddress),
      ] {
        assert_eq!(web(typed), Err(problem), "{typed}");
      }
      let long = format!("https://box.lan/{}", "a".repeat(1985));
      let problem = Problem::TooLong {
        length: 2001,
        most: 2000,
      };
      assert_eq!(web(&long), Err(problem));
      assert_eq!(web(&long[..2000]).unwrap().len(), 2000);
    }

    #[test]
    fn it_takes_any_address_of_the_users_own() {
      for address in [
        "http://localhost",
        "http://box:8123/api/hook",
        "https://192.0.2.20",
        "http://[fd00::9]:8080/a?b=c",
        "https://sam:0000@box.lan/hook#a",
        "HTTPS://Box.lan",
      ] {
        assert_eq!(web(&format!("\t{address} ")).as_deref(), Ok(address));
      }
    }
  }
}
