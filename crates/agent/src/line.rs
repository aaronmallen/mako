//! The connection to one Mako, and the one place that decides what it may hear.

use std::{future::poll_fn, time::Duration};

use futures_util::{SinkExt, StreamExt};
use mako_model::{CONNECTION_LABEL, Response, Snapshot};
use rustls::ProtocolVersion;
use serde::Serialize;
use socket2::SockRef;
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::server::TlsStream;
use tokio_tungstenite::{
  WebSocketStream,
  tungstenite::{self, Message, Utf8Bytes},
};

use crate::visitor::Visitor;

/// How long a Mako may take to read one message, or to ask for something.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// The connection to one Mako. Nothing else holds the socket, so all that the agent says goes through `send`.
pub struct Line(WebSocketStream<TlsStream<TcpStream>>);

impl Line {
  pub const fn new(socket: WebSocketStream<TlsStream<TcpStream>>) -> Self {
    Self(socket)
  }

  /// The bytes that this connection has and no other. An older TLS than 1.3 has none that a program in between could not
  /// share.
  pub fn connection(&self) -> Option<[u8; 32]> {
    let (_, session) = self.0.get_ref().get_ref();
    if session.protocol_version() != Some(ProtocolVersion::TLSv1_3) {
      return None;
    }
    session.export_keying_material([0; 32], CONNECTION_LABEL, None).ok()
  }

  pub async fn next(&mut self) -> Option<Result<Message, tungstenite::Error>> {
    self.0.next().await
  }

  /// Ends the connection, and waits until the other side has read all of it. If this side left first with something
  /// unread, the system could throw away what is still on its way.
  pub async fn part(mut self) -> Result<(), tungstenite::Error> {
    self.0.close(None).await?;
    while self.0.next().await.transpose()?.is_some() {}
    Ok(())
  }

  /// Asks for a sign of life. When the approval ends while the other side is slow to read, it waits no longer, so that
  /// what the approval brought can end.
  pub async fn ping(&mut self, visitor: &Visitor) -> Result<(), tungstenite::Error> {
    within_patience(async {
      tokio::select! {
        biased;
        () = visitor.loss(), if visitor.is_approved() => Ok(()),
        sent = self.0.send(Message::Ping(Default::default())) => sent,
      }
    })
    .await
  }

  /// Sends what this Mako may hear of it at the moment when it goes out, and returns whether that was anything. When the
  /// approval ends while the other side is slow to read, this ends the connection and throws away what still waits here,
  /// since a message that has begun cannot be taken back.
  ///
  /// What the system has taken can still go out after the end of the approval, since nothing tells how much of it the
  /// other side has.
  pub async fn send(&mut self, visitor: &Visitor, saying: impl Into<Saying>) -> Result<bool, tungstenite::Error> {
    let saying = saying.into();
    let was_approved = visitor.is_approved();
    within_patience(async {
      tokio::select! {
        biased;
        () = visitor.loss(), if was_approved => {
          // The system drops what it still holds too, in place of sending it after the end.
          let _ = SockRef::from(self.0.get_ref().get_ref().0).set_linger(Some(Duration::ZERO));
          Err(tungstenite::Error::ConnectionClosed)
        }
        sent = async {
          poll_fn(|context| self.0.poll_ready_unpin(context)).await?;
          let Some(text) = saying.text(was_approved && visitor.is_approved()) else {
            return Ok(false);
          };
          self.0.start_send_unpin(Message::Text(text))?;
          self.0.flush().await.map(|()| true)
        } => sent,
      }
    })
    .await
  }
}

/// What the agent has to say, before `Line::send` decides how much of it goes out.
pub enum Saying {
  Response(Response),
  Snapshot(Words),
}

impl Saying {
  fn text(self, is_approved: bool) -> Option<Utf8Bytes> {
    match self {
      Self::Response(response) => {
        let response = if is_approved { response } else { response.basics()? };
        serde_json::to_string(&response).ok().map(Utf8Bytes::from)
      }
      Self::Snapshot(words) => Some(if is_approved { words.all } else { words.basics }),
    }
  }
}

impl From<Response> for Saying {
  fn from(response: Response) -> Self {
    Self::Response(response)
  }
}

impl From<Words> for Saying {
  fn from(words: Words) -> Self {
    Self::Snapshot(words)
  }
}

/// The finished messages with one snapshot, which all connections share.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Words {
  all: Utf8Bytes,
  /// The one for a Mako that is not approved.
  basics: Utf8Bytes,
}

impl Words {
  pub fn new(snapshot: &Snapshot) -> Option<Self> {
    Some(Self {
      all: message(snapshot)?,
      basics: message(&snapshot.basics())?,
    })
  }

  #[cfg(test)]
  pub fn all(&self) -> &str {
    &self.all
  }
}

/// The words of `Response::Snapshot`.
fn message(snapshot: &Snapshot) -> Option<Utf8Bytes> {
  #[derive(Serialize)]
  #[serde(rename_all = "snake_case", tag = "type")]
  enum Message<'a> {
    Snapshot { snapshot: &'a Snapshot },
  }

  let text = serde_json::to_string(&Message::Snapshot {
    snapshot,
  });
  text.ok().map(Utf8Bytes::from)
}

async fn within_patience<T>(
  sending: impl Future<Output = Result<T, tungstenite::Error>>,
) -> Result<T, tungstenite::Error> {
  timeout(PATIENCE, sending)
    .await
    .map_err(|_| tungstenite::Error::ConnectionClosed)?
}
