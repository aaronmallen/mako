use std::{collections::VecDeque, sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
  MaybeTlsStream, WebSocketStream,
  tungstenite::{self, Message, http::StatusCode},
};
use url::Url;

use crate::{
  Error,
  tls::{Trust, Verifier},
};

pub const NEWEST: &str = "v27.0.0";

pub struct Client {
  id: u64,
  pending: VecDeque<Value>,
  socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
  verifier: Arc<Verifier>,
}

impl Client {
  pub async fn connect(url: &Url, certificate: Option<String>) -> Result<(Self, &'static str), Error> {
    let verifier = Verifier::new(Trust::Remembered(certificate));
    let mut url = url.clone();
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url
      .set_scheme(scheme)
      .map_err(|()| Error::Protocol("invalid address".into()))?;
    for version in [NEWEST, "v25.10.0"] {
      url.set_path(&format!("/api/{version}"));
      let connection = timeout(
        Duration::from_secs(15),
        tokio_tungstenite::connect_async_tls_with_config(url.as_str(), None, true, Some(verifier.connector()?)),
      )
      .await?;
      match connection {
        Ok((socket, _)) => {
          let client = Self {
            id: 0,
            pending: VecDeque::new(),
            socket,
            verifier,
          };
          return Ok((client, version));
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

  pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, Error> {
    timeout(Duration::from_secs(30), async {
      let id = self.request(method, params).await?;
      loop {
        let message = self.receive().await?;
        if message["id"].as_u64() == Some(id) {
          return result(message, method);
        }
        if self.pending.len() == 64 {
          self.pending.pop_front();
        }
        self.pending.push_back(message);
      }
    })
    .await?
  }

  pub fn certificate(&self) -> Option<String> {
    self.verifier.certificate()
  }

  pub async fn next(&mut self) -> Result<Value, Error> {
    if let Some(message) = self.pending.pop_front() {
      return Ok(message);
    }
    self.receive().await
  }

  pub async fn request(&mut self, method: &str, params: Value) -> Result<u64, Error> {
    self.id += 1;
    let request = json!({"id":self.id,"jsonrpc":"2.0","method":method,"params":params});
    timeout(
      Duration::from_secs(15),
      self.socket.send(Message::text(request.to_string())),
    )
    .await??;
    Ok(self.id)
  }

  async fn receive(&mut self) -> Result<Value, Error> {
    loop {
      match self.socket.next().await.ok_or(Error::Closed)?? {
        Message::Text(text) => return Ok(serde_json::from_str(&text)?),
        Message::Close(_) => return Err(Error::Closed),
        _ => {}
      }
    }
  }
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
