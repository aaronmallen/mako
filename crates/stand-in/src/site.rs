use std::{
  io::{Read, Result, Write},
  net::{SocketAddr, TcpListener, TcpStream},
  sync::{Arc, Barrier, Condvar, Mutex},
  time::Duration,
};

use rustls::{
  ServerConfig, ServerConnection, Stream,
  crypto::CryptoProvider,
  pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};

use crate::{
  Received,
  acceptor::{Acceptor, Limits, wait_for_ever},
  wait,
};

/// How long `wait_for` waits before it fails the test.
const PATIENCE: Duration = Duration::from_secs(20);

/// What is wrong with the certificate of a site. No system trusts any of them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Certificate {
  Expired,
  /// It is made for `elsewhere.example`.
  OtherName,
  /// It names the site and is in date, and the site signed it itself.
  SelfSigned,
}

impl Certificate {
  fn generate(self) -> (CertificateDer<'static>, ServerConfig) {
    let names = match self {
      Self::OtherName => vec!["elsewhere.example".to_owned()],
      Self::Expired | Self::SelfSigned => vec!["localhost".into(), "127.0.0.1".into(), "::1".into()],
    };
    let mut params = rcgen::CertificateParams::new(names).unwrap();
    if self == Self::Expired {
      params.not_before = rcgen::date_time_ymd(2020, 1, 1);
      params.not_after = rcgen::date_time_ymd(2021, 1, 1);
    }
    let key = rcgen::KeyPair::generate().unwrap();
    let certificate: CertificateDer<'static> = params.self_signed(&key).unwrap().der().clone();
    let versions = ServerConfig::builder_with_provider(provider()).with_safe_default_protocol_versions();
    let builder = versions.unwrap().with_no_client_auth();
    let key = PrivatePkcs8KeyDer::from(key.serialize_der());
    let config = builder.with_single_cert(vec![certificate.clone()], key.into());
    (certificate, config.unwrap())
  }
}

/// What a site does with a request.
#[derive(Clone, Debug)]
pub enum Reply {
  Answer {
    body: Vec<u8>,
    headers: Vec<(String, String)>,
    status: u16,
  },
  /// It sends a good answer one byte at a time, with this pause before each.
  Drip(Duration),
  /// It starts a good answer whose body never ends.
  Endless,
  /// It reads the request and ends the connection.
  Hangup,
  /// It reads the request and answers 200 once the test meets it here.
  Held(Arc<Barrier>),
  /// It ends the connection before it reads the request. When it becomes the next reply while the site reads one, that
  /// request does not count.
  Refusal,
  /// It reads the request and says nothing.
  Silence,
}

impl Reply {
  pub fn redirect(address: &str) -> Self {
    Self::status(302).with_header("location", address)
  }

  /// An answer with this number and no body.
  pub fn status(status: u16) -> Self {
    Self::Answer {
      body: Vec::new(),
      headers: Vec::new(),
      status,
    }
  }

  /// Gives an answer this body. The other replies have none.
  pub fn with_body(mut self, text: impl Into<Vec<u8>>) -> Self {
    if let Self::Answer {
      body, ..
    } = &mut self
    {
      *body = text.into();
    }
    self
  }

  /// Adds a header to an answer. The other replies have none.
  pub fn with_header(mut self, name: &str, value: &str) -> Self {
    if let Self::Answer {
      headers, ..
    } = &mut self
    {
      headers.push((name.into(), value.into()));
    }
    self
  }

  fn send(self, mut stream: impl Read + Write) -> Result<()> {
    match self {
      Self::Answer {
        body,
        headers,
        status,
      } => {
        write!(
          stream,
          "HTTP/1.1 {status} Said\r\nconnection: close\r\ncontent-length: {}\r\n",
          body.len()
        )?;
        for (name, value) in headers {
          write!(stream, "{name}: {value}\r\n")?;
        }
        stream.write_all(b"\r\n")?;
        stream.write_all(&body)?;
        stream.flush()
      }
      Self::Drip(pause) => {
        for byte in b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: 2\r\n\r\nok" {
          std::thread::sleep(pause);
          stream.write_all(&[*byte])?;
          stream.flush()?;
        }
        Ok(())
      }
      Self::Endless => {
        stream.write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n")?;
        loop {
          stream.write_all(&[b'a'; 4096])?;
        }
      }
      Self::Hangup | Self::Refusal => Ok(()),
      Self::Held(gate) => {
        gate.wait();
        Self::status(200).send(stream)
      }
      Self::Silence => wait(stream),
    }
  }
}

/// A server that answers as a test tells it. At first it answers 200 to all.
pub struct Site {
  _acceptor: Acceptor,
  address: SocketAddr,
  certificate: Option<CertificateDer<'static>>,
  state: Arc<(Mutex<State>, Condvar)>,
}

impl Site {
  pub fn http() -> Self {
    Self::start("127.0.0.1:0", None)
  }

  pub fn https(certificate: Certificate) -> Self {
    Self::start("127.0.0.1:0", Some(certificate))
  }

  /// Starts a site at an address of this computer, such as `[::1]:0`, over `https` when it has a certificate.
  pub fn start(address: &str, certificate: Option<Certificate>) -> Self {
    Self::start_within(address, certificate, Limits::default())
  }

  fn start_within(address: &str, certificate: Option<Certificate>, limits: Limits) -> Self {
    let listener = TcpListener::bind(address).unwrap();
    let address = listener.local_addr().unwrap();
    assert!(address.ip().is_loopback(), "a test server stays on this computer");
    let (certificate, config) = certificate.map(Certificate::generate).unzip();
    let config = config.map(Arc::new);
    let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
    let shared = state.clone();
    let acceptor = Acceptor::start(listener, limits, move |stream| {
      // A client that leaves early is part of some tests.
      match &config {
        Some(config) => serve_securely(stream, config.clone(), &shared).ok(),
        None => serve(&stream, &stream, &shared).ok(),
      };
    });
    Self {
      _acceptor: acceptor,
      address,
      certificate,
      state,
    }
  }

  /// Sets the replies to the next requests, one for each. The last one stays.
  pub fn answer(&self, replies: impl IntoIterator<Item = Reply>) {
    let mut state = self.state.0.lock().unwrap();
    state.replies = replies.into_iter().collect();
    assert!(!state.replies.is_empty(), "a site needs a reply");
  }

  /// The port, for a test that calls the site by another name.
  pub fn port(&self) -> u16 {
    self.address.port()
  }

  /// All requests that the site has read so far.
  pub fn requests(&self) -> Vec<Received> {
    self.state.0.lock().unwrap().requests.clone()
  }

  /// The address of the site, with no slash at its end.
  pub fn url(&self) -> String {
    let scheme = if self.certificate.is_some() { "https" } else { "http" };
    format!("{scheme}://{}", self.address)
  }

  /// Waits until the site has read so many requests in all, and gives them.
  pub fn wait_for(&self, count: usize) -> Vec<Received> {
    let (state, changed) = &*self.state;
    let is_short = |state: &mut State| state.requests.len() < count;
    let (state, _) = changed
      .wait_timeout_while(state.lock().unwrap(), PATIENCE, is_short)
      .unwrap();
    let requests = state.requests.clone();
    assert!(requests.len() >= count, "{} of {count} requests came", requests.len());
    requests
  }
}

struct State {
  replies: Vec<Reply>,
  requests: Vec<Received>,
}

impl State {
  fn next(&mut self) -> Reply {
    if self.replies.len() > 1 {
      return self.replies.remove(0);
    }
    self.replies[0].clone()
  }

  /// Whether the next reply is to end the connection at once, and takes that reply if so.
  fn refuses(&mut self) -> bool {
    let is_refusal = matches!(self.replies[0], Reply::Refusal);
    if is_refusal {
      self.next();
    }
    is_refusal
  }
}

impl Default for State {
  fn default() -> Self {
    Self {
      replies: vec![Reply::status(200)],
      requests: Vec::new(),
    }
  }
}

fn provider() -> Arc<CryptoProvider> {
  #[expect(deprecated, reason = "aws-lc needs a C toolchain on every target; ring does not")]
  let provider = rustls::crypto::ring::default_provider();
  Arc::new(provider)
}

/// Handles one connection, which carries one request. `socket` is what `stream` runs over, and no clone of it: on Windows
/// a clone has time limits of its own.
fn serve(mut stream: impl Read + Write, socket: &TcpStream, (state, changed): &(Mutex<State>, Condvar)) -> Result<()> {
  if state.lock().unwrap().refuses() {
    return Ok(());
  }
  // A client that leaves before its request is whole takes no reply.
  let received = Received::read(&mut stream)?;
  wait_for_ever(socket)?;
  let reply = {
    let mut state = state.lock().unwrap();
    // Another request can have taken the reply that was next.
    if state.refuses() {
      return Ok(());
    }
    state.requests.push(received);
    state.next()
  };
  changed.notify_all();
  reply.send(stream)
}

fn serve_securely(mut stream: TcpStream, config: Arc<ServerConfig>, state: &(Mutex<State>, Condvar)) -> Result<()> {
  let mut connection = ServerConnection::new(config).unwrap();
  // A client that refuses the certificate leaves here, and takes no reply.
  while connection.is_handshaking() {
    connection.complete_io(&mut stream)?;
  }
  let mut socket = &stream;
  let mut secure = Stream::new(&mut connection, &mut socket);
  serve(&mut secure, &stream, state)?;
  secure.conn.send_close_notify();
  secure.flush()
}

#[cfg(test)]
mod tests {
  use super::*;

  mod reply {
    use super::*;

    mod send {
      use pretty_assertions::assert_eq;

      use super::*;

      /// Notes how many bytes come before each flush.
      #[derive(Default)]
      struct Recorder {
        flushed: Vec<usize>,
        waiting: usize,
      }

      impl Read for Recorder {
        fn read(&mut self, _: &mut [u8]) -> Result<usize> {
          Ok(0)
        }
      }

      impl Write for Recorder {
        fn flush(&mut self) -> Result<()> {
          self.flushed.push(std::mem::take(&mut self.waiting));
          Ok(())
        }

        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
          self.waiting += bytes.len();
          Ok(bytes.len())
        }
      }

      #[test]
      fn it_sends_each_byte_of_a_drip_by_itself() {
        let mut stream = Recorder::default();
        Reply::Drip(Duration::ZERO).send(&mut stream).unwrap();
        assert!(stream.flushed.len() > 10);
        assert_eq!(stream.flushed, vec![1; stream.flushed.len()]);
        assert_eq!(stream.waiting, 0);
      }
    }
  }

  mod serve {
    use pretty_assertions::assert_eq;

    use super::*;

    /// A client that does something else before it sends its request.
    struct Late<'a> {
      act: &'a mut dyn FnMut(),
      answer: Vec<u8>,
      request: &'static [u8],
    }

    impl Read for Late<'_> {
      fn read(&mut self, bytes: &mut [u8]) -> Result<usize> {
        (self.act)();
        self.request.read(bytes)
      }
    }

    impl Write for Late<'_> {
      fn flush(&mut self) -> Result<()> {
        Ok(())
      }

      fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        self.answer.write(bytes)
      }
    }

    #[test]
    fn it_counts_no_request_whose_reply_became_a_refusal_while_it_came() {
      let listener = TcpListener::bind("127.0.0.1:0").unwrap();
      let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
      let state = (Mutex::new(State::default()), Condvar::new());
      state.0.lock().unwrap().replies = vec![Reply::status(204), Reply::Refusal, Reply::status(200)];
      let ask = |request, act: &mut dyn FnMut()| {
        let mut client = Late {
          act,
          answer: Vec::new(),
          request,
        };
        serve(&mut client, &socket, &state).unwrap();
        String::from_utf8(client.answer).unwrap()
      };
      let mut first = String::new();
      let late = ask(b"GET /late HTTP/1.1\r\n\r\n", &mut || {
        first = ask(b"GET /first HTTP/1.1\r\n\r\n", &mut || ());
      });
      assert!(first.starts_with("HTTP/1.1 204 "), "{first}");
      assert_eq!(late, "");
      let state = state.0.lock().unwrap();
      let paths: Vec<_> = state.requests.iter().map(|request| request.path.as_str()).collect();
      assert_eq!(paths, ["/first"]);
      assert_eq!(state.replies.len(), 1);
    }
  }

  mod site {
    use super::*;

    /// Sends a request over a plain connection, and gives all that comes back.
    fn call(site: &Site, request: &str) -> String {
      let mut stream = open(site, request);
      let mut answer = Vec::new();
      // A connection that breaks off gives an error on some systems and the end of the stream on others.
      stream.read_to_end(&mut answer).ok();
      String::from_utf8(answer).unwrap()
    }

    fn open(site: &Site, request: &str) -> TcpStream {
      let mut stream = TcpStream::connect(site.address).unwrap();
      stream.write_all(request.as_bytes()).ok();
      stream
    }

    mod answer {
      use std::{io::ErrorKind, time::Instant};

      use pretty_assertions::assert_eq;

      use super::*;

      const GET: &str = "GET / HTTP/1.1\r\n\r\n";

      #[test]
      fn it_breaks_off_before_or_after_it_read_the_request() {
        let site = Site::http();
        site.answer([Reply::Refusal, Reply::Hangup]);
        assert_eq!(call(&site, GET), "");
        assert_eq!(site.requests().len(), 0);
        assert_eq!(call(&site, GET), "");
        assert_eq!(site.requests().len(), 1);
      }

      #[test]
      fn it_gives_each_reply_in_turn_and_then_the_last_again() {
        let site = Site::http();
        assert!(call(&site, GET).starts_with("HTTP/1.1 200 "));
        let limited = Reply::status(429).with_header("retry-after", "2").with_body("wait");
        site.answer([limited, Reply::redirect("http://127.0.0.1:1/"), Reply::status(204)]);
        let answer = call(&site, GET);
        assert!(
          answer.starts_with("HTTP/1.1 429 ") && answer.contains("retry-after: 2\r\n"),
          "{answer}"
        );
        assert!(answer.ends_with("\r\n\r\nwait"), "{answer}");
        assert!(call(&site, GET).contains("location: http://127.0.0.1:1/\r\n"));
        for _ in 0..2 {
          assert!(call(&site, GET).starts_with("HTTP/1.1 204 "));
        }
      }

      #[test]
      fn it_keeps_its_reply_for_the_next_one_when_a_request_is_not_whole() {
        let site = Site::http();
        site.answer([Reply::status(429), Reply::status(204)]);
        for request in ["", "GET / HTTP/1.1\r\n"] {
          let stream = open(&site, request);
          stream.shutdown(std::net::Shutdown::Write).unwrap();
          // The site ends the connection once it is done with it.
          wait(stream).ok();
        }
        for request in [
          "GET / HTTP/1.1\r\nHost\r\n\r\n",
          "GET / HTTP/1.1\r\nContent-Length: x\r\n\r\n",
        ] {
          assert_eq!(call(&site, request), "");
        }
        assert!(call(&site, GET).starts_with("HTTP/1.1 429 "));
        assert_eq!(site.requests().len(), 1);
      }

      #[test]
      fn it_says_nothing_or_goes_on_for_ever() {
        let site = Site::http();
        site.answer([Reply::Silence, Reply::Endless]);
        let mut silent = open(&site, GET);
        // The other request could get this reply if it came first.
        site.wait_for(1);
        silent.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let error = silent.read(&mut [0]).unwrap_err();
        assert!(
          matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock),
          "{error}"
        );
        let mut much = vec![0; 1 << 20];
        let mut endless = open(&site, GET);
        endless.set_read_timeout(Some(PATIENCE)).unwrap();
        endless.read_exact(&mut much).unwrap();
        assert!(much.ends_with(b"aaaa"));
      }

      #[test]
      fn it_sends_one_byte_at_a_time() {
        let site = Site::http();
        site.answer([Reply::Drip(Duration::from_millis(2))]);
        let start = Instant::now();
        let answer = call(&site, GET);
        assert!(answer.ends_with("ok"), "{answer}");
        assert!(start.elapsed() >= Duration::from_millis(2) * answer.len() as u32);
      }
    }

    mod https {
      use pretty_assertions::assert_eq;
      use rustls::{ClientConfig, ClientConnection, RootCertStore, pki_types::ServerName};

      use super::*;

      /// Calls a site over TLS with this name, trusting its certificate, and gives the answer or why there is none.
      fn ask(kind: Certificate, name: &'static str) -> std::result::Result<String, String> {
        let site = Site::https(kind);
        let mut stream = TcpStream::connect(site.address).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(site.certificate.clone().unwrap()).unwrap();
        let versions = ClientConfig::builder_with_provider(provider()).with_safe_default_protocol_versions();
        let client = versions.unwrap().with_root_certificates(roots).with_no_client_auth();
        let name = ServerName::try_from(name).unwrap();
        let mut connection = ClientConnection::new(Arc::new(client), name).unwrap();
        while connection.is_handshaking() {
          connection.complete_io(&mut stream).map_err(|error| error.to_string())?;
        }
        let mut stream = rustls::StreamOwned::new(connection, stream);
        stream.write_all(b"GET /a HTTP/1.1\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert_eq!(site.requests()[0].path, "/a");
        Ok(answer)
      }

      #[test]
      fn it_shows_a_certificate_that_is_wrong_in_the_way_asked_for() {
        assert!(
          ask(Certificate::SelfSigned, "localhost")
            .unwrap()
            .starts_with("HTTP/1.1 200 ")
        );
        let expired = ask(Certificate::Expired, "localhost").unwrap_err();
        assert!(expired.contains("expired"), "{expired}");
        let other = ask(Certificate::OtherName, "localhost").unwrap_err();
        assert!(other.contains("not valid for name"), "{other}");
        assert!(ask(Certificate::OtherName, "elsewhere.example").is_ok());
      }
    }

    mod start_within {
      use std::time::Instant;

      use super::*;

      const SHORT: Duration = Duration::from_millis(100);

      #[test]
      fn it_gives_up_on_a_client_that_does_not_finish_its_request() {
        let limits = Limits {
          patience: SHORT,
          threads: 1,
        };
        for (certificate, start) in [(None, "GET / HTTP/1.1\r\n"), (Some(Certificate::SelfSigned), "")] {
          let site = Site::start_within("127.0.0.1:0", certificate, limits);
          // More than once, so each one gave its thread back.
          for _ in 0..3 {
            let begun = Instant::now();
            // The site ends a connection at once while the one before still has the thread.
            loop {
              assert!(begun.elapsed() < PATIENCE, "the site keeps its thread");
              let opened = Instant::now();
              let mut idle = open(&site, start);
              idle.set_read_timeout(Some(PATIENCE)).unwrap();
              assert!(!matches!(idle.read(&mut [0]), Ok(1..)));
              assert!(opened.elapsed() < PATIENCE, "the site waits for ever");
              if opened.elapsed() >= SHORT {
                break;
              }
            }
          }
          assert!(site.requests().is_empty());
        }
      }

      #[test]
      fn it_stays_silent_for_longer_than_a_request_may_take() {
        let limits = Limits {
          patience: SHORT,
          ..Limits::default()
        };
        let site = Site::start_within("127.0.0.1:0", None, limits);
        site.answer([Reply::Silence]);
        let mut silent = open(&site, "GET / HTTP/1.1\r\n\r\n");
        silent.set_read_timeout(Some(SHORT * 5)).unwrap();
        // The end of the connection would be no error.
        assert!(silent.read(&mut [0]).is_err());
      }
    }

    mod wait_for {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_each_request_whole() {
        let site = Site::http();
        let address = site.address;
        std::thread::spawn(move || {
          let mut stream = TcpStream::connect(address).unwrap();
          let request = "POST /a?b=c HTTP/1.1\r\nX-Token: 0000: 1\r\nContent-Length: 4\r\n\r\nbody";
          stream.write_all(request.as_bytes()).unwrap();
          wait(stream).ok();
        });
        let request = &site.wait_for(1)[0];
        assert_eq!((request.method.as_str(), request.path.as_str()), ("POST", "/a?b=c"));
        assert_eq!(
          (request.header("x-token"), request.body.as_slice()),
          (Some("0000: 1"), &b"body"[..])
        );
        assert!(request.at.elapsed() < PATIENCE);
      }
    }
  }
}
