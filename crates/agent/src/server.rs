use std::{
  net::{Ipv4Addr, SocketAddr},
  sync::Arc,
  time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use mako_model::{Request, Response};
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
use socket2::{Domain, Socket, Type};
use tokio::{
  net::{TcpListener, TcpStream},
  sync::{Semaphore, broadcast::error::RecvError},
  time::timeout,
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};
use tokio_tungstenite::{
  WebSocketStream,
  tungstenite::{self, Message, Utf8Bytes, protocol::WebSocketConfig},
};

use crate::{
  Error,
  identity::Identity,
  sampler::{INTERVAL, Samples},
};

const CONNECTIONS: usize = 32;
const HISTORY_CHUNK: usize = 2000;
const PATIENCE: Duration = Duration::from_secs(10);

type Stream = WebSocketStream<TlsStream<TcpStream>>;

pub fn bind(address: SocketAddr) -> Result<TcpListener, Error> {
  match listen(address) {
    Err(_) if address.ip().is_unspecified() && address.is_ipv6() => {
      Ok(listen(SocketAddr::from((Ipv4Addr::UNSPECIFIED, address.port())))?)
    }
    listener => Ok(listener?),
  }
}

pub async fn serve(listener: TcpListener, identity: &Identity, samples: Samples) -> Result<(), Error> {
  #[expect(deprecated, reason = "aws-lc needs a C toolchain on every target; ring does not")]
  let provider = rustls::crypto::ring::default_provider();
  let config = ServerConfig::builder_with_provider(Arc::new(provider))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(
      vec![identity.certificate.clone().into()],
      PrivatePkcs8KeyDer::from(identity.key.clone()).into(),
    )?;
  let acceptor = TlsAcceptor::from(Arc::new(config));
  let secret: Arc<str> = identity.token().secret().as_str().into();
  let slots = Arc::new(Semaphore::new(CONNECTIONS));
  loop {
    let (stream, peer) = match listener.accept().await {
      Ok(connection) => connection,
      Err(error) => {
        eprintln!("mako-agent: {error}");
        tokio::time::sleep(Duration::from_secs(1)).await;
        continue;
      }
    };
    let Ok(slot) = slots.clone().try_acquire_owned() else {
      continue;
    };
    let (acceptor, samples, secret) = (acceptor.clone(), samples.clone(), secret.clone());
    tokio::spawn(async move {
      match timeout(PATIENCE, greet(stream, &acceptor, &secret)).await {
        Ok(Ok(Some((socket, since)))) => {
          eprintln!("mako-agent: {peer} connected");
          let _ = push(socket, since, &samples).await;
          eprintln!("mako-agent: {peer} left");
        }
        Ok(Ok(None)) => eprintln!("mako-agent: {peer} sent a wrong token"),
        Ok(Err(_)) | Err(_) => {}
      }
      drop(slot);
    });
  }
}

async fn greet(
  stream: TcpStream,
  acceptor: &TlsAcceptor,
  secret: &str,
) -> Result<Option<(Stream, Option<i64>)>, tungstenite::Error> {
  let limits = WebSocketConfig::default()
    .max_frame_size(Some(4096))
    .max_message_size(Some(4096));
  let stream = acceptor.accept(stream).await?;
  let mut socket = tokio_tungstenite::accept_async_with_config(stream, Some(limits)).await?;
  let Some(Request::Hello {
    secret: offered,
  }) = request(&mut socket).await?
  else {
    return Ok(None);
  };
  if !is_same(&offered, secret) {
    socket.send(message(&Response::Refused)).await?;
    socket.close(None).await?;
    return Ok(None);
  }
  let welcome = Response::Welcome {
    interval_ms: INTERVAL.as_millis() as u64,
    now: mako_model::now(),
    version: env!("CARGO_PKG_VERSION").into(),
  };
  socket.send(message(&welcome)).await?;
  Ok(match request(&mut socket).await? {
    Some(Request::Stream {
      since,
    }) => Some((socket, since)),
    _ => None,
  })
}

fn is_same(offered: &str, secret: &str) -> bool {
  let digest = |text: &str| ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
  digest(offered).as_ref() == digest(secret).as_ref()
}

fn listen(address: SocketAddr) -> std::io::Result<TcpListener> {
  let socket = Socket::new(Domain::for_address(address), Type::STREAM, None)?;
  if address.is_ipv6() {
    socket.set_only_v6(false)?;
  }
  #[cfg(unix)]
  socket.set_reuse_address(true)?;
  socket.set_nonblocking(true)?;
  socket.bind(&address.into())?;
  socket.listen(128)?;
  TcpListener::from_std(socket.into())
}

fn message(response: &Response) -> Message {
  Message::text(serde_json::to_string(response).unwrap_or_default())
}

async fn push(mut socket: Stream, since: Option<i64>, samples: &Samples) -> Result<(), tungstenite::Error> {
  let mut live = samples.live.subscribe();
  let history = samples.history.lock().unwrap().since(since);
  for chunk in history.chunks(HISTORY_CHUNK) {
    let history = Response::History {
      readings: chunk.to_vec(),
    };
    send(&mut socket, message(&history)).await?;
  }
  loop {
    tokio::select! {
      snapshot = live.recv() => match snapshot {
        Ok(text) => send(&mut socket, Message::Text(text)).await?,
        Err(RecvError::Lagged(_)) => {}
        Err(RecvError::Closed) => return Ok(()),
      },
      incoming = socket.next() => match incoming {
        Some(Ok(message)) if !message.is_close() => {}
        Some(Err(error)) => return Err(error),
        _ => return Ok(()),
      },
    }
  }
}

async fn request(socket: &mut Stream) -> Result<Option<Request>, tungstenite::Error> {
  match socket.next().await.transpose()? {
    Some(Message::Text(text)) => Ok(parse(&text)),
    _ => Ok(None),
  }
}

fn parse(text: &Utf8Bytes) -> Option<Request> {
  serde_json::from_str(text).ok()
}

async fn send(socket: &mut Stream, message: Message) -> Result<(), tungstenite::Error> {
  timeout(PATIENCE, socket.send(message))
    .await
    .map_err(|_| tungstenite::Error::ConnectionClosed)?
}

#[cfg(test)]
mod tests {
  use mako_config::{Host, SourceType};
  use mako_model::{Reading, Token};
  use mako_sources::{Event, Source};
  use tokio::sync::mpsc;
  use zeroize::Zeroizing;

  use super::*;
  use crate::sampler;

  mod serve {
    use pretty_assertions::assert_eq;

    use super::*;

    struct Agent {
      address: SocketAddr,
      samples: Samples,
      token: Token,
    }

    impl Agent {
      fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let identity = Identity::create(folder.path()).unwrap();
        let listener = bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let samples = sampler::start(folder.path()).unwrap();
        let agent = Self {
          address: listener.local_addr().unwrap(),
          samples: samples.clone(),
          token: identity.token(),
        };
        tokio::spawn(async move { serve(listener, &identity, samples).await });
        agent
      }

      async fn events(&self, token: String, count: usize) -> Vec<Event> {
        let host = Host::new("box", &self.address.to_string(), SourceType::Agent).unwrap();
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let source = Source::new(host)
          .with_token(Some(Zeroizing::new(token)))
          .with_latest(Some(20_000));
        let task = tokio::spawn(source.run(sender));
        let mut events = Vec::new();
        while events.len() < count {
          events.push(timeout(PATIENCE, receiver.recv()).await.unwrap().unwrap());
        }
        task.abort();
        events
      }
    }

    #[tokio::test]
    async fn it_fills_the_gap_and_then_pushes_snapshots() {
      let agent = Agent::start();
      for second in 0..60 {
        let reading = Reading::default().with_at(second * 1000).with_cpu(Some(1.0));
        agent.samples.history.lock().unwrap().push(reading);
      }
      let events = agent.events(agent.token.to_string(), 4).await;
      let [
        Event::Connected(detail),
        Event::History(history),
        Event::Snapshot(first),
        Event::Snapshot(second),
      ] = &events[..]
      else {
        panic!("{events:?}");
      };
      assert_eq!(
        detail,
        concat!("agent ", env!("CARGO_PKG_VERSION"), " · pushes every 1s")
      );
      let seeded = history.iter().filter(|reading| reading.at() < 50_000);
      assert_eq!(seeded.count(), 2);
      assert!(first.memory().total() > 0);
      assert!(second.at() > first.at());
    }

    #[tokio::test]
    async fn it_sends_nothing_to_an_agent_with_another_certificate() {
      let agent = Agent::start();
      let other = Identity::create(tempfile::tempdir().unwrap().path()).unwrap();
      let stranger = agent.events(other.token().to_string(), 1).await;
      assert!(
        matches!(&stranger[..], [Event::CertificateChanged { .. }]),
        "{stranger:?}"
      );
      assert!(!is_same("", agent.token.secret()));
      assert!(!is_same(&agent.token.secret()[1..], agent.token.secret()));
    }
  }
}
