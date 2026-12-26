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
  let token: Token = token.ok_or(Error::MissingToken)?.parse()?;
  let (address, port) = host.endpoint()?;
  let address = if address.contains(':') {
    format!("[{address}]")
  } else {
    address
  };
  let verifier = Verifier::new(Trust::Exact(token.certificate().clone()));
  let (mut socket, _) = timeout(
    Duration::from_secs(15),
    tokio_tungstenite::connect_async_tls_with_config(
      format!("wss://{address}:{}/", port.unwrap_or(mako_model::AGENT_PORT)),
      None,
      true,
      Some(verifier.connector()?),
    ),
  )
  .await?
  .map_err(|error| verifier.explain(error.into()))?;
  send(
    &mut socket,
    &Request::Hello {
      secret: token.secret().clone(),
    },
  )
  .await?;
  let (interval_ms, behind, version) = match receive(&mut socket).await? {
    Response::Welcome {
      interval_ms,
      now,
      version,
    } => (interval_ms, clock_gap(mako_model::now() - now), version),
    Response::Refused => return Err(Error::Refused),
    _ => return Err(Error::Protocol("the agent did not greet Mako".into())),
  };
  let since = reporter.latest().map(|latest| latest - behind);
  send(
    &mut socket,
    &Request::Stream {
      since,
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
  use super::*;

  mod clock_gap {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_ignores_network_delay() {
      assert_eq!([12, -1999, 2000, -60_000].map(clock_gap), [0, 0, 2000, -60_000]);
    }
  }
}
