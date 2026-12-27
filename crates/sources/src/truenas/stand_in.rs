//! A TrueNAS server for tests to talk to. It answers as the documents say, unless a test tells it otherwise.

use std::{
  collections::HashMap,
  sync::{Arc, Mutex, MutexGuard},
};

use futures_util::{SinkExt, StreamExt};
use rustls::{
  ServerConfig,
  pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};
use tokio::{
  io::{AsyncRead, AsyncWrite},
  net::TcpListener,
  task::JoinHandle,
};
use tokio_tungstenite::tungstenite::{
  Message,
  handshake::server::{ErrorResponse, Request, Response},
  http::StatusCode,
};

pub const OLDER: &str = "v25.10.0";

pub enum Answer {
  Error(Value),
  /// Closes the connection with no answer.
  HangUp,
  Result(Value),
}

type Handler = Box<dyn FnMut(&Value) -> Answer + Send>;

#[derive(Clone)]
pub struct Certificate {
  pub der: CertificateDer<'static>,
  pub key: Vec<u8>,
}

/// Signs certificates that this computer trusts, for as long as the tests run.
pub struct Authority(rcgen::Issuer<'static, rcgen::KeyPair>);

impl Authority {
  pub fn new() -> Self {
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

pub struct Script {
  /// Absent for a server that speaks plain HTTP.
  pub certificate: Option<Certificate>,
  /// Takes the place of the certificate after one connection.
  pub next_certificate: Option<Certificate>,
  /// The path of each connection that came, refused ones too.
  pub paths: Vec<String>,
  /// The method and the parameters of each call, in order.
  pub received: Vec<(String, Value)>,
  /// How each API version answers. One that is not here is not found.
  pub versions: HashMap<&'static str, StatusCode>,
  handlers: HashMap<&'static str, Handler>,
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
      certificate: Some(Certificate::self_signed()),
      handlers: HashMap::new(),
      next_certificate: None,
      paths: Vec::new(),
      received: Vec::new(),
      versions: HashMap::from([(version, StatusCode::OK)]),
    }));
    let shared = script.clone();
    let task = tokio::spawn(async move {
      while let Ok((stream, _)) = listener.accept().await {
        let script = shared.clone();
        tokio::spawn(async move {
          let acceptor = {
            let mut script = script.lock().unwrap();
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

  /// How many calls came to these methods.
  pub fn calls(&self, method: &str) -> usize {
    self
      .script()
      .received
      .iter()
      .filter(|(received, _)| received == method)
      .count()
  }

  pub fn on(&self, method: &'static str, handler: impl FnMut(&Value) -> Answer + Send + 'static) {
    self.script().handlers.insert(method, Box::new(handler));
  }

  pub fn script(&self) -> MutexGuard<'_, Script> {
    self.script.lock().unwrap()
  }
}

impl Drop for StandIn {
  fn drop(&mut self) {
    self.task.abort();
  }
}

pub fn acceptor(certificate: &Certificate) -> tokio_rustls::TlsAcceptor {
  #[expect(deprecated, reason = "the same provider as the client")]
  let provider = rustls::crypto::ring::default_provider();
  let config = ServerConfig::builder_with_provider(Arc::new(provider))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
      vec![certificate.der.clone()],
      PrivatePkcs8KeyDer::from(certificate.key.clone()).into(),
    )
    .unwrap();
  tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

async fn talk(stream: impl AsyncRead + AsyncWrite + Unpin, script: &Mutex<Script>) {
  let choose = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
    let path = request.uri().path().to_owned();
    let mut script = script.lock().unwrap();
    let status = path
      .strip_prefix("/api/")
      .and_then(|version| script.versions.get(version).copied())
      .unwrap_or(StatusCode::NOT_FOUND);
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
  while let Some(Ok(Message::Text(text))) = socket.next().await {
    let request: Value = serde_json::from_str(&text).unwrap();
    let method = request["method"].as_str().unwrap();
    let answer = {
      let mut script = script.lock().unwrap();
      script.received.push((method.to_owned(), request["params"].clone()));
      match script.handlers.get_mut(method) {
        Some(handler) => handler(&request["params"]),
        None => reply(method),
      }
    };
    let answer = match answer {
      Answer::Error(error) => json!({"id":request["id"],"error":error}),
      Answer::HangUp => return,
      Answer::Result(result) => json!({"id":request["id"],"result":result}),
    };
    if socket.send(Message::text(answer.to_string())).await.is_err() {
      return;
    }
    if method == "app.query" {
      for (collection, fields) in updates() {
        let update = json!({"method":"collection_update","params":{"collection":collection,"fields":fields}});
        let _ = socket.send(Message::text(update.to_string())).await;
      }
    }
  }
}

fn reply(method: &str) -> Answer {
  Answer::Result(match method {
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
    "auth.me" => json!({"pw_name":"sam","pw_uid":3000,"privilege":{}}),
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
