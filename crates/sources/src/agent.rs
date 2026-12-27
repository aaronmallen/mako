use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use mako_config::Host;
use mako_model::{Request, Response, Token};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

use crate::{
  Error, Event,
  source::Reporter,
  tls::{Trust, Verifier},
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub async fn run(host: &Host, token: Option<&String>, reporter: &mut Reporter) -> Result<(), Error> {
  // Only an agent at 26.12.1 asks for the secret, and only a host added by Mako 26.12.1 has one.
  let secret = token
    .and_then(|token| token.parse::<Token>().ok())
    .map_or_else(String::new, |token| token.secret().clone());
  let (address, port) = host.endpoint()?;
  let address = if address.contains(':') {
    format!("[{address}]")
  } else {
    address
  };
  let verifier = Verifier::new(Trust::Any);
  let (mut socket, _) = timeout(
    Duration::from_secs(15),
    tokio_tungstenite::connect_async_tls_with_config(
      format!("wss://{address}:{}/", port.unwrap_or(mako_model::AGENT_PORT)),
      None,
      true,
      Some(verifier.connector()?),
    ),
  )
  .await??;
  send(
    &mut socket,
    &Request::Hello {
      secret,
    },
  )
  .await?;
  let (interval_ms, behind, version) = match receive(&mut socket).await? {
    Response::Welcome {
      interval_ms,
      now,
      version,
      ..
    } => (interval_ms, clock_gap(mako_model::now() - now), version),
    Response::Refused => return Err(Error::OldAgent),
    _ => return Err(Error::Protocol("the agent did not greet Mako".into())),
  };
  let since = reporter.latest().map(|latest| latest - behind);
  send(
    &mut socket,
    &Request::Stream {
      since,
      updates: false,
    },
  )
  .await?;
  reporter.send(Event::Connected(format!(
    "agent {version} · pushes every {}s",
    interval_ms as f64 / 1000.0
  )));
  loop {
    match receive(&mut socket).await? {
      Response::History {
        readings,
      } => reporter.send(Event::History(
        readings
          .into_iter()
          .map(|reading| {
            let at = reading.at() + behind;
            reading.with_at(at)
          })
          .collect(),
      )),
      Response::Snapshot {
        snapshot,
      } => {
        let at = snapshot.at() + behind;
        reporter.send(Event::Snapshot(Box::new(snapshot.with_at(at))));
      }
      Response::Update(_) => {}
      Response::Refused
      | Response::Welcome {
        ..
      } => return Err(Error::Protocol("the agent greeted Mako twice".into())),
    }
  }
}

/// Network delay looks like a small clock difference, so this counts only a gap of two seconds or more.
fn clock_gap(milliseconds: i64) -> i64 {
  if milliseconds.abs() < 2000 { 0 } else { milliseconds }
}

async fn receive(socket: &mut Socket) -> Result<Response, Error> {
  timeout(Duration::from_secs(20), async {
    loop {
      match socket.next().await.ok_or(Error::Closed)?? {
        Message::Text(text) => return Ok(serde_json::from_str(&text)?),
        Message::Close(_) => return Err(Error::Closed),
        _ => {}
      }
    }
  })
  .await?
}

async fn send(socket: &mut Socket, request: &Request) -> Result<(), Error> {
  let text = serde_json::to_string(request)?;
  timeout(Duration::from_secs(15), socket.send(Message::text(text))).await??;
  Ok(())
}

#[cfg(test)]
mod tests {
  use mako_config::SourceType;
  use tokio::sync::mpsc;

  use super::*;
  use crate::truenas::stand_in::{Certificate, acceptor};

  mod clock_gap {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_ignores_network_delay() {
      assert_eq!([12, -1999, 2000, -60_000].map(clock_gap), [0, 0, 2000, -60_000]);
    }
  }
  mod run {
    use super::*;

    /// Connects once to an agent that acts as 26.12.1 did, and says why that ended.
    async fn connect_once(secret: &str, token: Option<String>) -> (Error, Option<Event>) {
      let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
      let host = Host::new("box", &listener.local_addr().unwrap().to_string(), SourceType::Agent).unwrap();
      let expected = format!(r#"{{"type":"hello","secret":"{secret}"}}"#);
      tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let stream = acceptor(&Certificate::self_signed()).accept(stream).await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let hello = socket.next().await.unwrap().unwrap();
        let answer = if hello.to_text().unwrap() == expected {
          r#"{"type":"welcome","interval_ms":1000,"now":0,"version":"26.12.1"}"#
        } else {
          r#"{"type":"refused"}"#
        };
        socket.send(Message::text(answer)).await.unwrap();
        socket.next().await;
      });
      let (sender, mut receiver) = mpsc::unbounded_channel();
      let error = run(&host, token.as_ref(), &mut Reporter::new(sender, None))
        .await
        .unwrap_err();
      (error, receiver.recv().await)
    }

    #[tokio::test]
    async fn it_sends_a_first_release_the_token_it_knows() {
      let token = Token::new([7; 32], b"another certificate");
      let (_, event) = connect_once(token.secret(), Some(token.to_string())).await;
      assert!(matches!(event, Some(Event::Connected(_))), "{event:?}");
    }

    #[tokio::test]
    async fn it_says_to_update_a_first_release_that_refuses() {
      for token in [None, Some("1-truenas-key".into())] {
        let (error, event) = connect_once("secret", token).await;
        assert!(event.is_none());
        assert!(!error.stop().is_some());
        assert!(error.to_string().contains("mako-agent update"), "{error}");
      }
    }
  }
}
