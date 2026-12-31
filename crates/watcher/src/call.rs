//! The one way in which the watcher calls a service: a destination of alerts, or the outside address.
//!
//! An address, a header and a body can each hold a secret. So nothing here gives an error of a library on, prints any
//! of the three, or writes a line to the log.

use std::{error::Error, fmt, io, sync::Arc, time::Duration};

use mako_model::{CallFailure, Secret};
use reqwest::{
  Client, ClientBuilder, Url,
  dns::{Addrs, Name, Resolve, Resolving},
  header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER},
  redirect::Policy,
};
use time::{OffsetDateTime, PrimitiveDateTime, macros::format_description};

/// How much of an answer the watcher reads.
const ANSWER: usize = 64 * 1024;
/// How long a call takes at most, from the lookup of the name to the end of the answer.
const PATIENCE: Duration = Duration::from_secs(10);

/// What a service said. Its text can repeat what it was sent, so this has no way to print it.
pub struct Answer {
  /// At most 64 KiB of it.
  pub body: Vec<u8>,
  /// The headers that the caller asked for and that came, with their names in small letters.
  pub headers: Vec<(String, String)>,
  /// How long the service asks to wait before the next call.
  pub retry_after: Option<Duration>,
  pub status: u16,
}

impl Answer {
  /// Turns an answer that is no success into a failure, for a caller that needs no more than its number.
  pub fn success(self) -> Result<Self, CallFailure> {
    if (200..300).contains(&self.status) {
      return Ok(self);
    }
    Err(CallFailure::Status(self.status))
  }
}

/// One request. It has no way to print itself.
pub struct Call {
  body: Vec<u8>,
  headers: Vec<(String, Secret)>,
  is_fixed: bool,
  method: Method,
  url: Secret,
}

impl Call {
  /// Calls a service whose address Mako knows, such as PagerDuty. It goes over `https`, and the system has to trust the
  /// certificate.
  pub fn fixed(method: Method, url: &str) -> Self {
    Self::new(method, url, true)
  }

  /// Calls an address that the user gave, over `http` or `https`. The owner of Mako decided that its safety is up to
  /// the user, so any certificate will do.
  pub fn own(method: Method, url: &str) -> Self {
    Self::new(method, url, false)
  }

  fn new(method: Method, url: &str, is_fixed: bool) -> Self {
    Self {
      body: Vec::new(),
      headers: Vec::new(),
      is_fixed,
      method,
      url: Secret::new(url),
    }
  }

  pub fn with_body(mut self, body: impl Into<Vec<u8>>) -> Self {
    self.body = body.into();
    self
  }

  /// Adds a header. `Authorization` goes in the place of a user name and password in the address.
  pub fn with_header(mut self, name: &str, value: &str) -> Self {
    self.headers.push((name.to_owned(), Secret::new(value)));
    self
  }
}

/// Makes the calls. It keeps no connection and no cookie from one call to the next.
pub struct Caller {
  fixed: Option<Client>,
  own: Option<Client>,
  patience: Duration,
  /// Which host is where.
  #[cfg(any(test, feature = "stand-in"))]
  stand_ins: Vec<(String, Url)>,
}

impl Caller {
  pub fn new() -> Self {
    // A system with no certificates at all gives no client. Each call to a fixed address then fails as not trusted.
    Self {
      fixed: client().https_only(true).build().ok(),
      own: client()
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .tls_built_in_root_certs(false)
        .build()
        .ok(),
      patience: PATIENCE,
      #[cfg(any(test, feature = "stand-in"))]
      stand_ins: stand_ins(&std::env::var(STAND_INS).unwrap_or_default()),
    }
  }

  /// Makes a call, and gives the answer with the headers that `wanted` names.
  pub async fn send(&self, call: Call, wanted: &[&str]) -> Result<Answer, CallFailure> {
    let answer = tokio::time::timeout(self.patience, self.exchange(call, wanted));
    answer.await.unwrap_or(Err(CallFailure::NoAnswer))
  }

  async fn exchange(&self, call: Call, wanted: &[&str]) -> Result<Answer, CallFailure> {
    let url = Url::parse(call.url.expose()).map_err(|_| CallFailure::NoSuchAddress)?;
    if call.is_fixed && url.scheme() != "https" {
      return Err(CallFailure::NotTrusted);
    }
    let is_fixed = call.is_fixed;
    #[cfg(any(test, feature = "stand-in"))]
    let (url, is_fixed) = self.stand_in(url, is_fixed);
    let client = if is_fixed { &self.fixed } else { &self.own };
    let client = client.as_ref().ok_or(CallFailure::NotTrusted)?;
    let method = match call.method {
      Method::Get => reqwest::Method::GET,
      Method::Post => reqwest::Method::POST,
    };
    let request = client.request(method, url).headers(headers(&call.headers)?);
    let request = if call.body.is_empty() {
      request
    } else {
      request.body(call.body)
    };
    let mut answer = request.send().await.map_err(|error| failure(&error))?;
    let status = answer.status().as_u16();
    if (300..400).contains(&status) {
      return Err(CallFailure::Redirect);
    }
    let header = |name: &str| answer.headers().get(name).and_then(|value| value.to_str().ok());
    let found = wanted
      .iter()
      .filter_map(|name| Some((name.to_lowercase(), header(name)?.to_owned())));
    let headers = found.collect();
    let retry_after = header(RETRY_AFTER.as_str()).and_then(|value| retry_after(value, OffsetDateTime::now_utc()));
    let mut body = Vec::new();
    // A connection that breaks off here gives a part of the answer, which would mislead the caller.
    while body.len() < ANSWER
      && let Some(chunk) = answer.chunk().await.map_err(|error| failure(&error))?
    {
      body.extend_from_slice(&chunk[..chunk.len().min(ANSWER - body.len())]);
    }
    Ok(Answer {
      body,
      headers,
      retry_after,
      status,
    })
  }
}

impl Default for Caller {
  fn default() -> Self {
    Self::new()
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Method {
  Get,
  Post,
}

/// Looks names up as the system does, with an error that tells a name nobody knows from a host that is off.
struct Names;

impl Resolve for Names {
  fn resolve(&self, name: Name) -> Resolving {
    Box::pin(async move {
      let name = name.as_str().to_owned();
      let found = tokio::net::lookup_host((name, 0)).await.map_err(|_| Unknown)?;
      Ok(Box::new(found) as Addrs)
    })
  }
}

#[derive(Debug)]
struct Unknown;

impl fmt::Display for Unknown {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str("no such name")
  }
}

impl Error for Unknown {}

fn client() -> ClientBuilder {
  Client::builder()
    .dns_resolver(Arc::new(Names))
    .http1_only()
    // An answer that is packed small could take any room once it is unpacked.
    .no_brotli()
    .no_deflate()
    .no_gzip()
    .no_zstd()
    .pool_max_idle_per_host(0)
    .redirect(Policy::none())
    .user_agent(concat!("Mako/", env!("CARGO_PKG_VERSION")))
}

fn failure(error: &reqwest::Error) -> CallFailure {
  let mut cause: Option<&(dyn Error + 'static)> = Some(error);
  while let Some(error) = cause {
    if error.is::<Unknown>() {
      return CallFailure::NoSuchAddress;
    }
    if let Some(rustls::Error::InvalidCertificate(_)) = error.downcast_ref() {
      return CallFailure::NotTrusted;
    }
    // An `io::Error` gives the source of what it holds, and leaves out what it holds.
    let held = error.downcast_ref::<io::Error>().and_then(io::Error::get_ref);
    cause = held.map(|held| held as _).or_else(|| error.source());
  }
  if error.is_connect() {
    CallFailure::NoConnection
  } else {
    CallFailure::NoAnswer
  }
}

fn headers(headers: &[(String, Secret)]) -> Result<HeaderMap, CallFailure> {
  let mut map = HeaderMap::new();
  for (name, value) in headers {
    // The setup was checked before, so this is a mistake of Mako, and nothing goes out.
    let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| CallFailure::NoConnection)?;
    let mut value = HeaderValue::from_str(value.expose()).map_err(|_| CallFailure::NoConnection)?;
    value.set_sensitive(true);
    map.insert(name, value);
  }
  Ok(map)
}

/// Reads how long a service asks to wait: seconds, with or without a fraction, or a date.
fn retry_after(value: &str, now: OffsetDateTime) -> Option<Duration> {
  let value = value.trim();
  if let Ok(seconds) = value.parse() {
    return Duration::try_from_secs_f64(seconds).ok();
  }
  let format =
    format_description!("[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT");
  let date = PrimitiveDateTime::parse(value, format).ok()?.assume_utc();
  // A date that has passed asks for no wait.
  Some((date - now).try_into().unwrap_or_default())
}

/// The variable that sends the calls to a fixed address to a server of a test: `host=url`, with a space between two. No
/// release has it, and `scripts/package/agent` looks for its name in the program.
#[cfg(any(test, feature = "stand-in"))]
pub const STAND_INS: &str = "MAKO_STAND_IN_SERVICES";

#[cfg(test)]
impl Call {
  /// The address, if Mako knows it and checks its certificate.
  pub(crate) fn fixed_url(&self) -> Option<&str> {
    self.is_fixed.then(|| self.url.expose())
  }

  /// The same request to a server of the test, with the path as it was.
  pub(crate) fn to(mut self, site: &mako_stand_in::Site) -> Self {
    let url = Url::parse(self.url.expose()).unwrap();
    let rest = &url[url::Position::BeforePath..];
    self.url = Secret::new(site.url() + rest);
    self.is_fixed = false;
    self
  }
}

#[cfg(test)]
impl Caller {
  /// Waits this long for an answer.
  pub(crate) const fn with_patience(mut self, patience: Duration) -> Self {
    self.patience = patience;
    self
  }
}

#[cfg(any(test, feature = "stand-in"))]
impl Caller {
  /// Sends the calls to the fixed addresses to these servers: `host=url`, with a space between two.
  pub fn with_stand_ins(mut self, text: &str) -> Self {
    self.stand_ins = stand_ins(text);
    self
  }

  /// The address to call for this one. A server of a test has no certificate that the system trusts.
  fn stand_in(&self, mut url: Url, is_fixed: bool) -> (Url, bool) {
    let mut known = self.stand_ins.iter();
    let Some((_, site)) = known.find(|(host, _)| is_fixed && url.host_str() == Some(host)) else {
      return (url, is_fixed);
    };
    let place = "a stand-in has a scheme, a host and a port";
    url.set_scheme(site.scheme()).expect(place);
    url.set_host(site.host_str()).expect(place);
    url.set_port(site.port()).expect(place);
    (url, false)
  }
}

#[cfg(any(test, feature = "stand-in"))]
fn stand_ins(text: &str) -> Vec<(String, Url)> {
  let pairs = text.split_whitespace().map(|pair| {
    let (host, url) = pair.split_once('=').expect("a stand-in is host=url");
    (host.to_owned(), url.parse().expect("a stand-in has an address"))
  });
  pairs.collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  mod caller {
    use super::*;

    mod send {
      use std::net::TcpListener;

      use mako_stand_in::{Certificate, Reply, Site};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::recorder::LINES;

      /// It stands in each part of a call that can hold a secret.
      const MARK: &str = "00MARKED00";
      /// An address where nothing can listen, since a system never gives this port away.
      const NOWHERE: &str = "http://127.0.0.1:0";

      /// Knows no name at all, and asks nobody.
      struct Nobody;

      impl Resolve for Nobody {
        fn resolve(&self, _: Name) -> Resolving {
          Box::pin(async { Err(Unknown.into()) })
        }
      }

      fn caller(patience: Duration) -> Caller {
        Caller::new().with_patience(patience)
      }

      async fn get(url: &str) -> Result<Answer, CallFailure> {
        caller(PATIENCE).send(Call::own(Method::Get, url), &[]).await
      }

      /// A caller that finds no address by its name.
      fn without_names(patience: Duration) -> Caller {
        Caller {
          own: client().dns_resolver(Arc::new(Nobody)).build().ok(),
          ..caller(patience)
        }
      }

      #[tokio::test]
      async fn it_checks_the_certificate_of_a_fixed_address() {
        for kind in [Certificate::Expired, Certificate::OtherName, Certificate::SelfSigned] {
          let site = Site::https(kind);
          let answer = caller(PATIENCE).send(Call::fixed(Method::Post, &site.url()), &[]).await;
          assert_eq!(answer.err(), Some(CallFailure::NotTrusted), "{kind:?}");
          assert_eq!(site.requests().len(), 0);
        }
        let site = Site::http();
        let answer = caller(PATIENCE).send(Call::fixed(Method::Get, &site.url()), &[]).await;
        assert_eq!(
          (answer.err(), site.requests().len()),
          (Some(CallFailure::NotTrusted), 0)
        );
      }

      #[tokio::test]
      async fn it_ends_in_time_also_when_the_answer_drips_in() {
        let site = Site::http();
        for reply in [Reply::Silence, Reply::Drip(Duration::from_millis(50))] {
          site.answer([reply]);
          let start = std::time::Instant::now();
          let call = Call::own(Method::Get, &site.url());
          let answer = caller(Duration::from_millis(500)).send(call, &[]).await;
          assert_eq!(answer.err(), Some(CallFailure::NoAnswer));
          assert!(start.elapsed() >= Duration::from_millis(500));
        }
      }

      #[tokio::test]
      async fn it_follows_no_redirect() {
        let (site, other) = (Site::http(), Site::http());
        site.answer([Reply::redirect(&other.url())]);
        let call = Call::own(Method::Post, &site.url()).with_header("authorization", MARK);
        assert_eq!(
          caller(PATIENCE).send(call, &[]).await.err(),
          Some(CallFailure::Redirect)
        );
        assert_eq!((site.requests().len(), other.requests().len()), (1, 0));
      }

      #[tokio::test]
      async fn it_leaks_nothing_with_any_failure() {
        let lines = *LINES;
        let (site, secure) = (Site::http(), Site::https(Certificate::SelfSigned));
        // It has a site of its own, since on a slow computer the call can end before the site reads it.
        let silent = Site::http();
        silent.answer([Reply::Silence]);
        site.answer([
          Reply::Hangup,
          Reply::redirect(&format!("http://box.lan/{MARK}")),
          Reply::status(403).with_body(MARK).with_header("x-said", MARK),
        ]);
        let place = |url: String| url.replacen("://", &format!("://sam:{MARK}@"), 1) + &format!("/{MARK}?key={MARK}");
        let own = |url: String| Call::own(Method::Post, &place(url));
        let mut said = String::new();
        // Only the call that nobody answers uses up its time.
        let (short, long) = (Duration::from_millis(500), Duration::from_secs(60));
        for (call, patience, expected) in [
          (own(site.url()), long, CallFailure::NoAnswer),
          (own(silent.url()), short, CallFailure::NoAnswer),
          (own(site.url()), long, CallFailure::Redirect),
          (own(site.url()), long, CallFailure::Status(403)),
          (own(NOWHERE.into()), long, CallFailure::NoConnection),
          (own("http://nobody.invalid".into()), long, CallFailure::NoSuchAddress),
          (
            Call::fixed(Method::Post, &place(secure.url())),
            long,
            CallFailure::NotTrusted,
          ),
        ] {
          let call = call.with_body(MARK).with_header("x-token", MARK);
          let caller = if expected == CallFailure::NoSuchAddress {
            without_names(patience)
          } else {
            caller(patience)
          };
          let answer = caller.send(call, &[]).await;
          let failure = answer.and_then(Answer::success).err().unwrap();
          assert_eq!(failure, expected);
          said += &format!("{failure} {failure:?} ");
        }
        let logged = lines.text();
        // The crates below do log, or this test would prove nothing.
        assert!(logged.contains("reqwest"), "{logged}");
        for text in [said, logged] {
          assert!(!text.contains(MARK), "{text}");
        }
      }

      #[tokio::test]
      async fn it_reads_64_kib_of_an_answer_and_no_more() {
        let site = Site::http();
        site.answer([Reply::Endless]);
        assert_eq!(get(&site.url()).await.unwrap_or_else(|_| panic!()).body.len(), ANSWER);
      }

      #[tokio::test]
      async fn it_sends_a_name_and_password_unless_there_is_a_header() {
        let site = Site::http();
        let url = site.url().replace("://", "://sam:pa%20ss@");
        get(&url).await.ok().unwrap();
        let call = Call::own(Method::Get, &url).with_header("Authorization", "Bearer 0000");
        caller(PATIENCE).send(call, &[]).await.ok().unwrap();
        let sent = site.requests();
        assert_eq!(sent[0].header("authorization"), Some("Basic c2FtOnBhIHNz"));
        let all = |name: &str| sent[1].headers.iter().filter(|(known, _)| known == name).count();
        assert_eq!(
          (sent[1].header("authorization"), all("authorization")),
          (Some("Bearer 0000"), 1)
        );
      }

      #[tokio::test]
      async fn it_sends_only_what_it_was_given_and_its_own_name() {
        let site = Site::http();
        let answer = Reply::status(429).with_body("slow").with_header("X-Limit", "5");
        site.answer([
          answer
            .with_header("retry-after", "1.5")
            .with_header("set-cookie", "a=b"),
          Reply::status(200),
        ]);
        let caller = caller(PATIENCE);
        let call = || Call::own(Method::Post, &format!("{}/hook?a=b", site.url())).with_body("{}");
        let answer = caller
          .send(call().with_header("x-token", "0000"), &["x-limit", "x-none"])
          .await
          .ok()
          .unwrap();
        assert_eq!((answer.status, answer.body.as_slice()), (429, &b"slow"[..]));
        assert_eq!(answer.headers, [("x-limit".to_owned(), "5".to_owned())]);
        assert_eq!(answer.retry_after, Some(Duration::from_millis(1500)));
        caller.send(call(), &[]).await.ok().unwrap();
        let sent = site.requests();
        assert_eq!((sent[0].method.as_str(), sent[0].path.as_str()), ("POST", "/hook?a=b"));
        assert_eq!(
          (sent[0].header("x-token"), sent[0].body.as_slice()),
          (Some("0000"), &b"{}"[..])
        );
        assert_eq!(
          sent[1].header("user-agent"),
          Some(concat!("Mako/", env!("CARGO_PKG_VERSION")))
        );
        let mut names: Vec<_> = sent[1].headers.iter().map(|(name, _)| name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["accept", "content-length", "host", "user-agent"]);
      }

      #[tokio::test]
      async fn it_takes_any_address_and_certificate_of_the_users_own() {
        for kind in [
          None,
          Some(Certificate::Expired),
          Some(Certificate::OtherName),
          Some(Certificate::SelfSigned),
        ] {
          let site = Site::start("127.0.0.1:0", kind);
          let named = site.url().replace("127.0.0.1", "localhost");
          for url in [site.url(), named] {
            assert_eq!(get(&url).await.map(|answer| answer.status).ok(), Some(200), "{kind:?}");
          }
        }
        // Some build machines have no IPv6.
        if TcpListener::bind("[::1]:0").is_ok() {
          let site = Site::start("[::1]:0", Some(Certificate::SelfSigned));
          assert_eq!(get(&site.url()).await.map(|answer| answer.status).ok(), Some(200));
        }
      }

      #[tokio::test]
      async fn it_tells_whether_a_request_can_have_arrived() {
        let site = Site::http();
        site.answer([Reply::Hangup]);
        let cut = get(&site.url()).await.err().unwrap();
        let closed = get(NOWHERE).await.err().unwrap();
        let call = Call::own(Method::Get, "http://nobody.invalid");
        let unknown = without_names(PATIENCE).send(call, &[]).await.err().unwrap();
        assert_eq!(
          [cut, closed, unknown],
          [
            CallFailure::NoAnswer,
            CallFailure::NoConnection,
            CallFailure::NoSuchAddress
          ]
        );
        assert_eq!(
          [cut, closed, unknown].map(CallFailure::may_have_arrived),
          [true, false, false]
        );
      }
    }
  }

  mod names {
    use super::*;

    mod resolve {
      use super::*;

      #[tokio::test]
      async fn it_says_that_a_name_is_unknown() {
        // No system takes this name, so it asks no server about it.
        let error = Names.resolve("no\0body".parse().unwrap()).await.err().unwrap();
        assert!(error.is::<Unknown>(), "{error:?}");
      }
    }
  }

  mod retry_after {
    use pretty_assertions::assert_eq;
    use time::macros::datetime;

    use super::*;

    #[test]
    fn it_reads_seconds_and_dates_and_nothing_else() {
      let now = datetime!(1994-11-06 08:49:00 UTC);
      for (value, seconds) in [
        ("3", Some(3.0)),
        (" 0.25 ", Some(0.25)),
        ("Sun, 06 Nov 1994 08:49:37 GMT", Some(37.0)),
        ("Sun, 06 Nov 1994 08:48:00 GMT", Some(0.0)),
        ("-1", None),
        ("nan", None),
        ("inf", None),
        ("soon", None),
        ("", None),
      ] {
        assert_eq!(retry_after(value, now), seconds.map(Duration::from_secs_f64), "{value}");
      }
    }
  }
}
