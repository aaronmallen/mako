//! A TrueNAS server for tests to talk to. It answers as the documents say, unless a test tells it otherwise.

use std::{
  collections::HashMap,
  sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
  },
  time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use ring::{digest, hmac, pbkdf2};
use rustls::{
  ServerConfig,
  pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};
use tokio::{
  io::{AsyncRead, AsyncWrite},
  net::TcpListener,
  sync::Notify,
  task::JoinHandle,
  time::{Instant, interval},
};
use tokio_tungstenite::{
  WebSocketStream,
  tungstenite::{
    Message,
    handshake::server::{ErrorResponse, Request, Response},
    http::StatusCode,
  },
};

pub use super::client::NEWEST;
use crate::changes::{Guard, lock};

/// The two-factor code of `OWNER`.
pub const CODE: &str = "marked-123456";
/// The one key that the server knows, unless a test sets another. It belongs to `OWNER`.
pub const KEY: &str = "7-Marked64Secret";
/// The key that the server makes.
pub const NEW_KEY: &str = "8-Made64Secret";
pub const OLDER: &str = "v25.10.0";
/// The one user that the server knows.
pub const OWNER: &str = "sam=a,b";
/// What `OWNER` signs in with.
pub const PASSWORD: &str = "marked \"pass\" word";
const SALT: &[u8] = b"sixteen bytes ok";

pub enum Answer {
  /// Sends the live stats every two seconds, and this answer once so much time went by.
  After(Duration, Value),
  Error(Value),
  /// Closes the connection with no answer.
  HangUp,
  /// Sends the live stats that follow `app.query` before this answer too.
  Late(Value),
  Result(Value),
  /// Leaves the request without an answer.
  Silence,
  /// What the server says when no test has a say.
  Usual,
}

/// Signs certificates that this computer trusts, for as long as the tests run.
pub struct Authority(rcgen::Issuer<'static, rcgen::KeyPair>);

impl Authority {
  pub fn generate() -> Self {
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let key = rcgen::KeyPair::generate().unwrap();
    let root = params.self_signed(&key).unwrap();
    crate::tls::TEST_ROOTS.lock().unwrap().push(root.der().clone());
    Self(rcgen::Issuer::new(params, key))
  }

  pub fn sign(&self) -> Certificate {
    let key = rcgen::KeyPair::generate().unwrap();
    let params = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    Certificate {
      der: params.signed_by(&key, &self.0).unwrap().der().clone(),
      key: key.serialize_der(),
    }
  }
}

#[derive(Clone)]
pub struct Certificate {
  pub der: CertificateDer<'static>,
  pub key: Vec<u8>,
}

impl Certificate {
  pub fn self_signed() -> Self {
    let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    Self {
      der: certified.cert.der().clone(),
      key: certified.signing_key.serialize_der(),
    }
  }

  pub fn fingerprint(&self) -> String {
    mako_model::fingerprint(&self.der)
  }
}

#[derive(Clone, Copy)]
pub enum OnPing {
  Delay(Duration),
  HangUp,
  /// Answers once the test calls `answer_ping`.
  Hold,
  Large,
  Silence,
  Usual,
}

/// The server's side of a sign-in with a password.
#[derive(Default)]
struct Codes {
  is_waiting: bool,
  wrong: usize,
}

impl Codes {
  fn answer(&mut self, step: &Value, asks_for_code: bool, is_newest: bool) -> Answer {
    let respond = |kind: &str| Answer::Result(json!({"response_type":kind,"username":OWNER}));
    if step["mechanism"] == "PASSWORD_PLAIN" {
      if step["username"] != OWNER || step["password"] != PASSWORD {
        return respond("AUTH_ERR");
      }
      self.is_waiting = asks_for_code;
      self.wrong = 0;
      return respond(if asks_for_code { "OTP_REQUIRED" } else { "SUCCESS" });
    }
    if step["mechanism"] != "OTP_TOKEN" || !std::mem::take(&mut self.is_waiting) {
      return Answer::Error(json!({"code":-32001,"message":"Method call error","data":{"error":22}}));
    }
    if step["otp_token"] == CODE {
      return respond("SUCCESS");
    }
    if is_newest || self.wrong == 3 {
      return respond("AUTH_ERR");
    }
    self.is_waiting = true;
    self.wrong += 1;
    respond("OTP_REQUIRED")
  }
}

type Handler = Box<dyn FnMut(&Value) -> Answer + Send>;

/// How the server adds its nonce to the one that came.
#[derive(Clone, Copy)]
pub enum Nonces {
  JoinedBytes,
  JoinedText,
}

/// Counts a connection for as long as it is open.
struct Open<'a>(&'a Mutex<Script>);

impl<'a> Open<'a> {
  fn new(script: &'a Mutex<Script>) -> Self {
    lock(script).open += 1;
    Self(script)
  }
}

impl Drop for Open<'_> {
  fn drop(&mut self) {
    lock(self.0).open -= 1;
  }
}

/// The server's side of one login that sends no key.
#[derive(Default)]
struct Scram {
  challenge: String,
  start: String,
}

impl Scram {
  fn answer(&mut self, step: &Value, nonces: Nonces, (key, owner): (&str, &str)) -> Value {
    let (number, secret) = key.split_once('-').unwrap();
    let message = step["rfc_str"].as_str().unwrap();
    let respond = |kind: &str, text: &str| json!({"response_type":"SCRAM_RESPONSE","scram_type":kind,"rfc_str":text});
    let refused = json!({"response_type":"AUTH_ERR"});
    if step["scram_type"] == "CLIENT_FIRST_MESSAGE" {
      self.start = message.strip_prefix("n,,").unwrap().to_owned();
      let (user, nonce) = self.start.split_once(",r=").unwrap();
      if user != format!("n={}:{number}", owner.replace('=', "=3D").replace(',', "=2C")) {
        return refused;
      }
      let nonce = match nonces {
        Nonces::JoinedBytes => STANDARD.encode([STANDARD.decode(nonce).unwrap(), vec![9; 32]].concat()),
        Nonces::JoinedText => format!("{nonce}{}", STANDARD.encode([9; 32])),
      };
      self.challenge = format!("r={nonce},s={},i=5000", STANDARD.encode(SALT));
      return respond("SERVER_FIRST_RESPONSE", &self.challenge);
    }
    let sign = |key: &[u8], text: &[u8]| hmac::sign(&hmac::Key::new(hmac::HMAC_SHA512, key), text);
    let mut salted = [0; 64];
    pbkdf2::derive(
      pbkdf2::PBKDF2_HMAC_SHA512,
      5000.try_into().unwrap(),
      SALT,
      secret.as_bytes(),
      &mut salted,
    );
    let (unproven, proof) = message.rsplit_once(",p=").unwrap();
    let nonce = self.challenge.split(',').next().unwrap();
    assert_eq!(unproven, format!("c=biws,{nonce}"));
    let signed = format!("{},{},{unproven}", self.start, self.challenge);
    let stored = digest::digest(&digest::SHA512, sign(&salted, b"Client Key").as_ref());
    let client_key: Vec<u8> = STANDARD
      .decode(proof)
      .unwrap()
      .iter()
      .zip(sign(stored.as_ref(), signed.as_bytes()).as_ref())
      .map(|(proof, signature)| proof ^ signature)
      .collect();
    if digest::digest(&digest::SHA512, &client_key).as_ref() != stored.as_ref() {
      return refused;
    }
    let signature = sign(sign(&salted, b"Server Key").as_ref(), signed.as_bytes());
    respond("SERVER_FINAL_RESPONSE", &format!("v={}", STANDARD.encode(signature)))
  }
}

pub struct Script {
  /// Lets a ping have its answer.
  answer_ping: Arc<Notify>,
  /// Whether the user has two-factor login.
  pub asks_for_code: bool,
  /// Absent for a server that speaks plain HTTP.
  pub certificate: Option<Certificate>,
  handlers: HashMap<&'static str, Handler>,
  hang_up: Arc<Notify>,
  /// The key that it takes, and who owns that.
  pub key: (String, String),
  /// Has the connection send a ping of its own.
  knock: Arc<Notify>,
  /// Takes the place of the certificate after one connection.
  pub next_certificate: Option<Certificate>,
  pub nonces: Nonces,
  pub on_ping: OnPing,
  /// How many connections are open.
  open: usize,
  /// The path of each connection that came, refused ones too.
  pub paths: Vec<String>,
  pub pings: usize,
  /// How many answers came to a ping.
  pongs: usize,
  /// The method and the parameters of each call, in order.
  pub received: Vec<(String, Value)>,
  /// The live stats: the name of each collection and its fields. One without fields ends.
  pub updates: Vec<(&'static str, Value)>,
  /// How each API version answers. One that is not here is not found.
  pub versions: HashMap<&'static str, StatusCode>,
}

pub struct StandIn {
  pub address: String,
  script: Arc<Mutex<Script>>,
  task: JoinHandle<()>,
}

impl StandIn {
  /// Starts a server that has only this version of the API.
  pub async fn start(version: &'static str) -> Self {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let script = Arc::new(Mutex::new(Script {
      answer_ping: Arc::default(),
      asks_for_code: false,
      certificate: Some(Certificate::self_signed()),
      handlers: HashMap::new(),
      hang_up: Arc::default(),
      key: (KEY.into(), OWNER.into()),
      knock: Arc::default(),
      next_certificate: None,
      nonces: Nonces::JoinedText,
      on_ping: OnPing::Usual,
      open: 0,
      paths: Vec::new(),
      pings: 0,
      pongs: 0,
      received: Vec::new(),
      updates: updates().into(),
      versions: HashMap::from([(version, StatusCode::OK)]),
    }));
    let shared = script.clone();
    let task = tokio::spawn(async move {
      while let Ok((stream, _)) = listener.accept().await {
        stream.set_nodelay(true).unwrap();
        let script = shared.clone();
        tokio::spawn(async move {
          let acceptor = {
            let mut script = lock(&script);
            let acceptor = script.certificate.as_ref().map(acceptor);
            if let Some(next) = script.next_certificate.take() {
              script.certificate = Some(next);
            }
            acceptor
          };
          match acceptor {
            Some(acceptor) => {
              if let Ok(stream) = acceptor.accept(stream).await {
                talk(stream, &script).await;
              }
            }
            None => talk(stream, &script).await,
          }
        });
      }
    });
    Self {
      address,
      script,
      task,
    }
  }

  /// Answers the ping that `OnPing::Hold` holds, or the next one.
  pub fn answer_ping(&self) {
    self.script().answer_ping.notify_one();
  }

  /// How many calls came to these methods.
  pub fn calls(&self, method: &str) -> usize {
    self
      .script()
      .received
      .iter()
      .filter(|(received, _)| received == method)
      .count()
  }

  /// How many logins came of this kind.
  pub fn calls_with(&self, mechanism: &str) -> usize {
    let script = self.script();
    let calls = script.received.iter();
    calls.filter(|(_, sent)| sent[0]["mechanism"] == mechanism).count()
  }

  /// Closes every open connection.
  #[cfg(test)]
  pub async fn hang_up(&self) {
    self.script().hang_up.notify_waiters();
    self
      .until("the end of every connection", |script| script.open == 0)
      .await;
  }

  /// Has the one connection that is open send a ping of its own.
  pub fn knock(&self) {
    self.script().knock.notify_one();
  }

  pub fn on(&self, method: &'static str, handler: impl FnMut(&Value) -> Answer + Send + 'static) {
    self.script().handlers.insert(method, Box::new(handler));
  }

  pub fn script(&self) -> Guard<'_, Script> {
    lock(&self.script)
  }

  /// Waits until Mako has done all that is due: it asked, heard the answer, and did what came of that.
  #[cfg(test)]
  pub async fn settle(&self) {
    for _ in 0..3 {
      let count = self.script().pongs;
      self.knock();
      self.until("an answer to a ping", |script| script.pongs > count).await;
    }
  }

  /// Waits until this is true.
  #[cfg(test)]
  pub async fn until(&self, what: &str, is_true: impl Fn(&Script) -> bool) {
    crate::clock::until(what, || is_true(&self.script())).await;
  }
}

impl Drop for StandIn {
  fn drop(&mut self) {
    self.task.abort();
  }
}

pub fn acceptor(certificate: &Certificate) -> tokio_rustls::TlsAcceptor {
  acceptor_with(certificate, rustls::DEFAULT_VERSIONS)
}

pub fn acceptor_with(
  certificate: &Certificate,
  versions: &[&'static rustls::SupportedProtocolVersion],
) -> tokio_rustls::TlsAcceptor {
  #[expect(deprecated, reason = "the same provider as the client")]
  let provider = rustls::crypto::ring::default_provider();
  let config = ServerConfig::builder_with_provider(Arc::new(provider))
    .with_protocol_versions(versions)
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
      vec![certificate.der.clone()],
      PrivatePkcs8KeyDer::from(certificate.key.clone()).into(),
    )
    .unwrap();
  tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

fn reply(method: &str) -> Answer {
  Answer::Result(match method {
    "api_key.create" => json!({"id":8,"name":"","key":NEW_KEY}),
    "api_key.delete" => json!(true),
    "app.query" => json!([
      {"name":"photos","state":"RUNNING","version":"1.0.1","latest_version":"1.0.2","upgrade_available":true,
       "image_updates_available":false,"metadata":{"app_version":"0.9.0"},"latest_app_version":"0.9.1"},
      {"name":"files","state":"RUNNING","version":"3.1.5","latest_version":null,"upgrade_available":false,
       "image_updates_available":false,"metadata":{},"action_required":true}
    ]),
    "container.query" => json!([
      {"id":15,"name":"dev-shell","description":"Debian 13","status":{"state":"RUNNING","pid":1}},
      {"id":16,"name":"sandbox","description":"","status":{"state":"SUSPENDED","pid":null}}
    ]),
    "auth.me" => json!({"pw_name":OWNER,"pw_uid":3000,"privilege":{}}),
    "auth.login_with_api_key" | "core.subscribe" => json!(true),
    "privilege.become_readonly" => return Answer::Error(json!({"code":-32601,"message":"unknown"})),
    "reporting.graphs" => json!([{"name":"interface","identifiers":["eno1","br-1"]}]),
    "reporting.get_data" => json!([
      {"name":"cpu","identifier":"cpu","legend":["time","cpu","cpu0"],"data":[[1000,25,50]]},
      {"name":"memory","identifier":"memory","legend":["time","available"],"data":[[1000,500]]},
      {"name":"arcsize","identifier":"arcsize","legend":["time","size"],"data":[[1000,250]]},
      {"name":"interface","identifier":"eno1","legend":["time","received","sent"],"data":[[1000,8,16]]}
    ]),
    "system.info" => json!({"loadavg":[1.5,1.0,0.5],"uptime_seconds":120.5,"physmem":1000}),
    _ => Value::Null,
  })
}

async fn send_updates(socket: &mut WebSocketStream<impl AsyncRead + AsyncWrite + Unpin>, script: &Mutex<Script>) {
  let updates = lock(script).updates.clone();
  for (collection, fields) in updates {
    let update = if fields.is_null() {
      json!({"method":"notify_unsubscribed","params":{"collection":collection,"error":null}})
    } else {
      json!({"method":"collection_update","params":{"collection":collection,"fields":fields}})
    };
    let _ = socket.send(Message::text(update.to_string())).await;
  }
}

async fn talk(stream: impl AsyncRead + AsyncWrite + Unpin, script: &Mutex<Script>) {
  let (answer_ping, hang_up, knock) = {
    let script = lock(script);
    (script.answer_ping.clone(), script.hang_up.clone(), script.knock.clone())
  };
  // It hears of an end that comes while it answers something, too.
  let mut end = std::pin::pin!(hang_up.notified());
  let _open = Open::new(script);
  let is_newest = AtomicBool::new(false);
  let choose = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
    let path = request.uri().path().to_owned();
    let mut script = lock(script);
    let status = path
      .strip_prefix("/api/")
      .and_then(|version| script.versions.get(version).copied())
      .unwrap_or(StatusCode::NOT_FOUND);
    is_newest.store(path.ends_with(NEWEST), Ordering::SeqCst);
    script.paths.push(path);
    if status == StatusCode::OK {
      return Ok(response);
    }
    let mut refusal = ErrorResponse::new(None);
    *refusal.status_mut() = status;
    Err(refusal)
  };
  let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, choose).await else {
    return;
  };
  let mut scram = Scram::default();
  let mut codes = Codes::default();
  let mut late: Option<(Instant, Value)> = None;
  let mut timer = interval(Duration::from_secs(2));
  loop {
    let message = tokio::select! {
      () = &mut end => return,
      () = knock.notified() => {
        let _ = socket.send(Message::Ping(Default::default())).await;
        continue;
      }
      _ = timer.tick(), if late.is_some() => {
        if let Some((_, answer)) = late.take_if(|(at, _)| *at <= Instant::now()) {
          let _ = socket.send(Message::text(answer.to_string())).await;
        }
        send_updates(&mut socket, script).await;
        continue;
      }
      message = socket.next() => message,
    };
    if let Some(Ok(Message::Pong(_))) = message {
      lock(script).pongs += 1;
      continue;
    }
    if let Some(Ok(Message::Ping(payload))) = message {
      let action = {
        let mut script = lock(script);
        script.pings += 1;
        script.on_ping
      };
      match action {
        OnPing::Delay(delay) => {
          tokio::time::sleep(delay).await;
          tokio::time::sleep(delay).await;
          let _ = socket.flush().await;
        }
        OnPing::HangUp => return,
        OnPing::Hold => {
          tokio::select! {
            () = &mut end => return,
            () = answer_ping.notified() => {}
          }
          let _ = socket.flush().await;
        }
        OnPing::Large | OnPing::Silence => {
          // Replace the automatic answer with one that has no matching number.
          let _ = socket.send(Message::Pong(Default::default())).await;
          if matches!(action, OnPing::Large) {
            let text = format!(r#"{{"id":0,"result":"{}"}}"#, "x".repeat(3 * 1024 * 1024));
            let _ = socket.send(Message::text(text)).await;
            let _ = socket.send(Message::Pong(payload)).await;
          }
        }
        OnPing::Usual => continue,
      }
      send_updates(&mut socket, script).await;
      continue;
    }
    let Some(Ok(Message::Text(text))) = message else {
      return;
    };
    let request: Value = serde_json::from_str(&text).unwrap();
    let method = request["method"].as_str().unwrap();
    let answer = {
      let mut script = lock(script);
      script.received.push((method.to_owned(), request["params"].clone()));
      let (asks_for_code, nonces, key) = (script.asks_for_code, script.nonces, script.key.clone());
      let handler = script.handlers.get_mut(method);
      match handler.map_or(Answer::Usual, |handler| handler(&request["params"])) {
        Answer::Usual if method == "auth.login_ex" => {
          let step = &request["params"][0];
          if step["mechanism"] == "SCRAM" {
            Answer::Result(scram.answer(step, nonces, (&key.0, &key.1)))
          } else {
            codes.answer(step, asks_for_code, is_newest.load(Ordering::SeqCst))
          }
        }
        Answer::Usual => reply(method),
        answer => answer,
      }
    };
    let answer = match answer {
      Answer::After(time, result) => {
        late = Some((Instant::now() + time, json!({"id":request["id"],"result":result})));
        continue;
      }
      Answer::Error(error) => json!({"id":request["id"],"error":error}),
      Answer::HangUp => return,
      Answer::Late(result) => {
        send_updates(&mut socket, script).await;
        json!({"id":request["id"],"result":result})
      }
      Answer::Result(result) => json!({"id":request["id"],"result":result}),
      Answer::Silence => continue,
      Answer::Usual => unreachable!("the server always has an answer"),
    };
    if socket.send(Message::text(answer.to_string())).await.is_err() {
      return;
    }
    if method == "app.query" {
      send_updates(&mut socket, script).await;
    }
  }
}

fn updates() -> [(&'static str, Value); 3] {
  [
    (
      "app.stats",
      json!([{"app_name":"photos","cpu_usage":2.5,"memory":64,"blkio":{"read":9,"write":4},
      "networks":[{"rx_bytes":100,"tx_bytes":20},{"rx_bytes":50,"tx_bytes":30}]}]),
    ),
    (
      "container.metrics",
      json!({"15":{"cpu":{"cpu_user_percentage":30.0,"cpu_system_percentage":10.0},
      "mem_usage":{"mem_usage_ram_mib":2.0},"io":{"io_read_kib_s":1.0,"io_write_kib_s":-2.0}}}),
    ),
    (
      "reporting.realtime",
      json!({
        "cpu":{"cpu":{"usage":30},"cpu0":{"usage":20,"temp":40},"cpu1":{"usage":40,"temp":45}},
        "disks":{"busy":1,"read_bytes":10,"read_ops":1,"write_bytes":20,"write_ops":1},
        "interfaces":{"eno1":{"link_state":"LINK_STATE_UP","received_bytes_rate":7,"sent_bytes_rate":3},
          "br-1":{"link_state":"LINK_STATE_UP","received_bytes_rate":7,"sent_bytes_rate":3}},
        "memory":{"arc_free_memory":125,"arc_size":250,"physical_memory_available":500,"physical_memory_total":1000},
        "pools":{"tank":{"available":60,"total":100,"used":40},"empty":{}}
      }),
    ),
  ]
}
