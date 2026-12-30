use std::{collections::VecDeque, io::Write, sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::Value;
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
  MaybeTlsStream, WebSocketStream,
  tungstenite::{self, Bytes, Message, Utf8Bytes, http::StatusCode},
};
use url::Url;
use zeroize::Zeroizing;

use crate::{
  Error, connect,
  ping::Ping,
  tls::{Trust, Verifier},
};

pub const NEWEST: &str = "v27.0.0";

pub struct Client {
  id: u64,
  pending: VecDeque<Value>,
  pub(super) ping: Option<Ping>,
  socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
  verifier: Arc<Verifier>,
  version: &'static str,
}

impl Client {
  pub async fn connect(url: &Url, trust: Trust) -> Result<Self, Error> {
    let verifier = Verifier::new(trust);
    let mut url = url.clone();
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url
      .set_scheme(scheme)
      .map_err(|()| Error::Protocol("invalid address".into()))?;
    let place = url
      .host_str()
      .zip(url.port_or_known_default())
      .map(|(address, port)| format!("{address}:{port}"))
      .ok_or_else(|| Error::Protocol("invalid address".into()))?;
    for version in [NEWEST, "v25.10.0"] {
      url.set_path(&format!("/api/{version}"));
      let connector = verifier.connector()?;
      let connection = timeout(Duration::from_secs(15), async {
        let stream = connect::tcp(&place).await?;
        tokio_tungstenite::client_async_tls_with_config(url.as_str(), stream, None, Some(connector)).await
      })
      .await?;
      match connection {
        Ok((socket, _)) => {
          return Ok(Self {
            id: 0,
            pending: VecDeque::new(),
            ping: None,
            socket,
            verifier,
            version,
          });
        }
        Err(tungstenite::Error::Http(response)) if response.status() == StatusCode::NOT_FOUND => {
          log::debug!("TrueNAS has no {version}");
        }
        // Any other answer may pass, so it says nothing about the version.
        Err(tungstenite::Error::Http(response)) => return Err(Error::Status(response.status())),
        Err(error) => return Err(verifier.explain(error.into())),
      }
    }
    Err(Error::Protocol(
      "this address does not serve the TrueNAS API v25.10 or v27".into(),
    ))
  }

  pub async fn call(&mut self, method: &str, params: impl Serialize) -> Result<Value, Error> {
    result(self.exchange(method, params).await?, method)
  }

  pub fn certificate(&self) -> Option<String> {
    self.verifier.certificate()
  }

  /// Sends a request and waits for the whole answer, which holds either a result or an error.
  pub async fn exchange(&mut self, method: &str, params: impl Serialize) -> Result<Value, Error> {
    timeout(Duration::from_secs(30), async {
      let id = self.request(method, params).await?;
      loop {
        let message = self.receive().await?;
        if message["id"].as_u64() == Some(id) {
          return Ok(message);
        }
        if self.pending.len() == 64 {
          self.pending.pop_front();
        }
        self.pending.push_back(message);
      }
    })
    .await?
  }

  pub async fn next(&mut self) -> Result<Value, Error> {
    if let Some(message) = self.pending.pop_front() {
      return Ok(message);
    }
    self.receive().await
  }

  pub async fn request(&mut self, method: &str, params: impl Serialize) -> Result<u64, Error> {
    self.id += 1;
    let message = message(&Request {
      id: self.id,
      jsonrpc: "2.0",
      method,
      params,
    })?;
    timeout(Duration::from_secs(15), self.socket.send(message)).await??;
    Ok(self.id)
  }

  /// The version of the API that this connection speaks.
  pub const fn version(&self) -> &'static str {
    self.version
  }

  async fn receive(&mut self) -> Result<Value, Error> {
    if let Some(ping) = &mut self.ping {
      return Ok(serde_json::from_str(&ping.text(&mut self.socket).await?)?);
    }
    loop {
      match self.socket.next().await.ok_or(Error::Closed)?? {
        Message::Text(text) => return Ok(serde_json::from_str(&text)?),
        Message::Close(_) => return Err(Error::Closed),
        _ => {}
      }
    }
  }
}

/// Counts what is written, so that a buffer can be made to size.
#[derive(Default)]
struct Length(usize);

impl Write for Length {
  fn flush(&mut self) -> std::io::Result<()> {
    Ok(())
  }

  fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
    self.0 += bytes.len();
    Ok(bytes.len())
  }
}

#[derive(Serialize)]
struct Request<'a, P> {
  id: u64,
  jsonrpc: &'static str,
  method: &'a str,
  params: P,
}

pub fn result(mut message: Value, method: &str) -> Result<Value, Error> {
  if let Some(error) = message.get("error") {
    return Err(Error::Rpc {
      code: error["code"].as_i64().unwrap_or_default(),
      method: method.into(),
    });
  }
  message
    .get_mut("result")
    .map(Value::take)
    .ok_or_else(|| Error::Protocol(format!("{method} sent no result")))
}

/// Writes a request to memory that is cleared after it is sent, since it may hold a password or a key. The buffer never
/// grows, because growing would leave a copy behind.
fn message(request: &impl Serialize) -> Result<Message, Error> {
  let mut length = Length::default();
  serde_json::to_writer(&mut length, request)?;
  let mut text = Zeroizing::new(Vec::with_capacity(length.0));
  serde_json::to_writer(&mut *text, request)?;
  let text = Utf8Bytes::try_from(Bytes::from_owner(text)).map_err(|_| Error::Protocol("invalid request".into()))?;
  Ok(Message::Text(text))
}
