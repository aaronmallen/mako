use std::{
  net::{Ipv4Addr, SocketAddr},
  sync::Arc,
  time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use mako_model::{Reading, Request, Response};
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
use socket2::{Domain, Socket, Type};
use tokio::{
  net::{TcpListener, TcpStream},
  sync::{Semaphore, watch},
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
  update::Orders,
};

const CONNECTIONS: usize = 32;
const HISTORY_CHUNK: usize = 2000;
/// How long the connections may take to end before an update starts the new version.
const PARTING: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(10);

type Stream = WebSocketStream<TlsStream<TcpStream>>;

/// What a Mako asked for when it connected.
struct Wish {
  interval_ms: Option<u64>,
  since: Option<i64>,
  /// Whether it knows the message about an update.
  updates: bool,
}

pub fn bind(address: SocketAddr) -> Result<TcpListener, Error> {
  match listen(address) {
    Err(_) if address.ip().is_unspecified() && address.is_ipv6() => {
      Ok(listen(SocketAddr::from((Ipv4Addr::UNSPECIFIED, address.port())))?)
    }
    listener => Ok(listener?),
  }
}

/// Serves every Mako that connects until `end` is done, and returns what that gave. Before that it tells each of them
/// the last there is to say about an update, and ends the connections.
pub async fn serve<T>(
  listener: TcpListener,
  identity: &Identity,
  samples: &Samples,
  orders: &Orders,
  end: impl Future<Output = T>,
) -> Result<T, Error> {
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
  let slots = Arc::new(Semaphore::new(CONNECTIONS));
  let (open, closing) = watch::channel(());
  tokio::pin!(end);
  let result = loop {
    let accepted = tokio::select! {
      result = &mut end => break result,
      accepted = listener.accept() => accepted,
    };
    let (stream, peer) = match accepted {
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
    let (acceptor, closing) = (acceptor.clone(), closing.clone());
    let (orders, samples) = (orders.clone(), samples.clone());
    tokio::spawn(async move {
      if let Ok(Ok(Some((socket, wish)))) = timeout(PATIENCE, greet(stream, &acceptor, &orders)).await {
        eprintln!("mako-agent: {peer} connected");
        let _ = push(socket, wish, &samples, &orders, closing).await;
        eprintln!("mako-agent: {peer} left");
      }
      drop(slot);
    });
  };
  drop((listener, open));
  // Each connection gives its slot back once it has ended.
  let _ = timeout(PARTING, slots.acquire_many(CONNECTIONS as u32)).await;
  Ok(result)
}

/// Lets in anyone who says hello. An agent only sends stats, so whoever can reach it may read them.
async fn greet(
  stream: TcpStream,
  acceptor: &TlsAcceptor,
  orders: &Orders,
) -> Result<Option<(Stream, Wish)>, tungstenite::Error> {
  let limits = WebSocketConfig::default()
    .max_frame_size(Some(4096))
    .max_message_size(Some(4096));
  let stream = acceptor.accept(stream).await?;
  let mut socket = tokio_tungstenite::accept_async_with_config(stream, Some(limits)).await?;
  let Some(Request::Hello {
    ..
  }) = request(&mut socket).await?
  else {
    return Ok(None);
  };
  let welcome = Response::Welcome {
    interval_ms: INTERVAL.as_millis() as u64,
    now: mako_model::now(),
    orders: Some(orders.answer()),
    version: env!("CARGO_PKG_VERSION").into(),
  };
  socket.send(message(&welcome)).await?;
  Ok(match request(&mut socket).await? {
    Some(Request::Stream {
      interval_ms,
      since,
      updates,
    }) => Some((
      socket,
      Wish {
        interval_ms,
        since,
        updates,
      },
    )),
    _ => None,
  })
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

fn parse(text: &Utf8Bytes) -> Option<Request> {
  serde_json::from_str(text).ok()
}

/// Ends the connection, and waits until the other side has read all of it. If this side left first with something
/// unread, the system could throw away what is still on its way.
async fn part(mut socket: Stream) -> Result<(), tungstenite::Error> {
  socket.close(None).await?;
  while socket.next().await.transpose()?.is_some() {}
  Ok(())
}

/// Sends the history, then snapshots at the pace that the client asked for, and takes the orders that arrive meanwhile. The state of an update
/// goes before all else, so that no long history and no fast update can hide it.
async fn push(
  mut socket: Stream,
  wish: Wish,
  samples: &Samples,
  orders: &Orders,
  mut closing: watch::Receiver<()>,
) -> Result<(), tungstenite::Error> {
  let mut live = samples.subscribe(wish.interval_ms);
  let mut update = orders.subscribe();
  update.mark_changed();
  let history = samples.history.lock().unwrap().since(wish.since);
  let mut history = history.chunks(HISTORY_CHUNK).map(<[Reading]>::to_vec);
  let mut chunk = history.next();
  loop {
    tokio::select! {
      biased;
      Ok(()) = update.changed(), if wish.updates => {
        let latest = Response::Update(update.borrow_and_update().clone());
        send(&mut socket, message(&latest)).await?;
      }
      // Nothing is ever sent here. The other end goes when an update is done.
      _ = closing.changed() => return part(socket).await,
      incoming = socket.next() => match incoming {
        Some(Ok(Message::Text(text))) => if matches!(parse(&text), Some(Request::Update)) {
          orders.begin();
        },
        Some(Ok(message)) if !message.is_close() => {}
        Some(Err(error)) => return Err(error),
        _ => return Ok(()),
      },
      () = std::future::ready(()), if chunk.is_some() => {
        let readings = chunk.take().unwrap_or_default();
        send(&mut socket, message(&Response::History { readings })).await?;
        chunk = history.next();
      }
      Ok(()) = live.changed() => {
        let snapshot = live.borrow_and_update().clone();
        if let Some(text) = snapshot {
          send(&mut socket, Message::Text(text)).await?;
        }
      }
    }
  }
}

async fn request(socket: &mut Stream) -> Result<Option<Request>, tungstenite::Error> {
  match socket.next().await.transpose()? {
    Some(Message::Text(text)) => Ok(parse(&text)),
    _ => Ok(None),
  }
}

async fn send(socket: &mut Stream, message: Message) -> Result<(), tungstenite::Error> {
  timeout(PATIENCE, socket.send(message))
    .await
    .map_err(|_| tungstenite::Error::ConnectionClosed)?
}

#[cfg(test)]
mod tests {
  use mako_config::{Host, SourceType};
  use mako_model::{Token, Update, UpdateOrders, UpdateState};
  use mako_sources::{Event, Source};
  use tokio::sync::mpsc;
  use zeroize::Zeroizing;

  use super::*;
  use crate::{sampler, update};

  mod serve {
    use std::path::PathBuf;

    use mako_updater::Updater;
    use pretty_assertions::assert_eq;
    use tokio::sync::oneshot;

    use super::*;

    const ORDER: &str = r#"{"type":"update"}"#;

    struct Agent {
      address: SocketAddr,
      certificate: Vec<u8>,
      samples: Samples,
      /// Gives the program to start once an update is done.
      #[cfg_attr(not(unix), expect(dead_code, reason = "the tests that update need shell scripts"))]
      serving: oneshot::Receiver<PathBuf>,
      token: Token,
    }

    impl Agent {
      fn start() -> Self {
        Self::start_with(UpdateOrders::Off, None)
      }

      fn start_at(address: SocketAddr, answer: UpdateOrders, updater: Option<Updater>) -> Self {
        let (tell, told) = std::sync::mpsc::channel();
        let (end, serving) = oneshot::channel();
        std::thread::spawn(move || {
          let runtime = tokio::runtime::Runtime::new().unwrap();
          let program = runtime.block_on(async {
            let folder = tempfile::tempdir().unwrap();
            let identity = Identity::create(folder.path()).unwrap();
            let listener = bind(address).unwrap();
            let samples = sampler::start(folder.path()).unwrap();
            let address = listener.local_addr().unwrap();
            tell
              .send((address, identity.certificate.clone(), samples.clone(), identity.token()))
              .unwrap();
            let orders = Orders::new(answer);
            let end = update::watch(updater, &orders);
            serve(listener, &identity, &samples, &orders, end).await.unwrap()
          });
          runtime.shutdown_background();
          let _ = end.send(program);
        });
        let (address, certificate, samples, token) = told.recv().unwrap();
        Self {
          address,
          certificate,
          samples,
          serving,
          token,
        }
      }

      /// Runs an agent as `main` does. Whatever it still has to say when it ends is lost.
      fn start_with(answer: UpdateOrders, updater: Option<Updater>) -> Self {
        Self::start_at("127.0.0.1:0".parse().unwrap(), answer, updater)
      }

      /// Connects as a Mako that knows about updates, and returns what the agent does with an order.
      async fn connect(&self) -> (Client, Option<UpdateOrders>) {
        let mut socket = self.dial().await;
        say(&mut socket, r#"{"type":"hello"}"#).await;
        let Some(Response::Welcome {
          orders, ..
        }) = hear(&mut socket).await
        else {
          panic!("no welcome");
        };
        say(&mut socket, r#"{"type":"stream","since":null,"updates":true}"#).await;
        (socket, orders)
      }

      /// Opens a connection with none of Mako's own code.
      async fn dial(&self) -> Client {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.certificate.clone().into()).unwrap();
        #[expect(deprecated, reason = "the same provider as the agent")]
        let provider = rustls::crypto::ring::default_provider();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
          .with_safe_default_protocol_versions()
          .unwrap()
          .with_root_certificates(roots)
          .with_no_client_auth();
        let stream = TcpStream::connect(self.address).await.unwrap();
        let name = "mako-agent".try_into().unwrap();
        let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
          .connect(name, stream)
          .await
          .unwrap();
        let (socket, _) = tokio_tungstenite::client_async("wss://mako-agent/", stream)
          .await
          .unwrap();
        socket
      }

      async fn events(&self, token: Option<String>, count: usize) -> Vec<Event> {
        let host = Host::new("box", &self.address.to_string(), SourceType::Agent).unwrap();
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let source = Source::new(host.target())
          .with_token(token.map(Zeroizing::new))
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

    type Client = WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;

    /// The next message, or nothing once the agent has ended the connection the right way.
    async fn hear<T: serde::de::DeserializeOwned>(socket: &mut Client) -> Option<T> {
      match timeout(PATIENCE, socket.next()).await.unwrap()?.unwrap() {
        Message::Close(_) => None,
        message => Some(serde_json::from_str(message.to_text().unwrap()).unwrap()),
      }
    }

    async fn hear_snapshot(socket: &mut Client) -> Box<mako_model::Snapshot> {
      loop {
        if let Response::Snapshot {
          snapshot,
        } = hear(socket).await.unwrap()
        {
          return snapshot;
        }
      }
    }

    async fn hear_update(socket: &mut Client) -> Option<(u64, UpdateState)> {
      loop {
        if let Response::Update(Update {
          attempt,
          state,
        }) = hear(socket).await?
        {
          return Some((attempt, state));
        }
      }
    }

    async fn say(socket: &mut Client, text: &str) {
      socket.send(Message::text(text)).await.unwrap();
    }

    /// The answers as Mako 26.12.1 reads them. These stay as they are when the types in `mako-model` change.
    #[expect(dead_code, reason = "the tests read their shape alone")]
    mod first_release {
      use serde::Deserialize;

      #[derive(Debug, Default, Deserialize)]
      #[serde(default)]
      pub struct App {
        action_required: bool,
        cpu: f64,
        disk: Option<DiskUse>,
        memory: u64,
        name: String,
        network: Option<(f64, f64)>,
        state: AppState,
        update: Option<String>,
        version: String,
      }

      #[derive(Debug, Default, Deserialize)]
      #[serde(rename_all = "SCREAMING_SNAKE_CASE")]
      pub enum AppState {
        Crashed,
        Deploying,
        Running,
        #[default]
        Stopped,
        Stopping,
        Suspended,
      }

      #[derive(Debug, Default, Deserialize)]
      #[serde(rename_all = "snake_case")]
      pub enum CacheType {
        Arc,
        #[default]
        Page,
      }

      #[derive(Debug, Deserialize)]
      #[serde(rename_all = "snake_case")]
      pub enum DiskUse {
        Rate(f64, f64),
        Total(f64, f64),
      }

      #[derive(Debug, Deserialize)]
      pub struct Gpu {
        fan: Option<f64>,
        memory_total: Option<u64>,
        memory_used: Option<u64>,
        name: String,
        power: Option<f64>,
        power_limit: Option<f64>,
        temperature: Option<f64>,
        usage: f64,
      }

      #[derive(Debug, Deserialize)]
      pub struct Interface {
        download: f64,
        name: String,
        upload: f64,
      }

      #[derive(Debug, Default, Deserialize)]
      #[serde(default)]
      pub struct Memory {
        arc_free: Option<u64>,
        cache: CacheType,
        cached: u64,
        swap_total: u64,
        swap_used: u64,
        total: u64,
        used: u64,
      }

      #[derive(Debug, Deserialize)]
      pub struct Process {
        cpu: f64,
        memory: u64,
        name: String,
        pid: u32,
        user: String,
      }

      #[derive(Debug, Deserialize)]
      pub struct Reading {
        at: i64,
        cpu: Option<f64>,
        disk: Option<f64>,
        download: Option<f64>,
        gpu: Option<f64>,
        load: Option<f64>,
        memory: Option<f64>,
        upload: Option<f64>,
      }

      #[derive(Debug, Deserialize)]
      #[serde(rename_all = "snake_case", tag = "type")]
      pub enum Response {
        History {
          readings: Vec<Reading>,
        },
        Refused,
        Snapshot {
          snapshot: Box<Snapshot>,
        },
        Welcome {
          interval_ms: u64,
          now: i64,
          version: String,
        },
      }

      #[derive(Debug, Default, Deserialize)]
      #[serde(default)]
      pub struct Snapshot {
        at: i64,
        containers: Option<Vec<App>>,
        core_count: usize,
        cores: Vec<f64>,
        cpu: f64,
        cpu_temperature: Option<f64>,
        disk_read: Option<f64>,
        disk_write: Option<f64>,
        gpus: Vec<Gpu>,
        interfaces: Vec<Interface>,
        load: Option<[f64; 3]>,
        memory: Memory,
        tasks: Tasks,
        pub update_error: Option<String>,
        uptime: u64,
        volumes: Vec<Volume>,
      }

      #[derive(Debug, Deserialize)]
      #[serde(rename_all = "snake_case", tag = "type", content = "items")]
      pub enum Tasks {
        Apps(Vec<App>),
        Processes(Vec<Process>),
      }

      impl Default for Tasks {
        fn default() -> Self {
          Self::Processes(Vec::new())
        }
      }

      #[derive(Debug, Deserialize)]
      pub struct Volume {
        name: String,
        total: u64,
        used: u64,
      }
    }

    /// The programs in these releases are shell scripts.
    #[cfg(unix)]
    mod orders {
      use mako_monitor::{AgentUpdate, Monitor};
      use mako_stand_in::{Fault, Releases};
      use pretty_assertions::assert_eq;

      use super::*;

      const NEW: &[u8] = b"#!/bin/sh\necho mako-agent 99.9.9\n";

      struct Lab {
        agent: Agent,
        folder: tempfile::TempDir,
        releases: Releases,
      }

      impl Lab {
        /// An agent at a time when nothing newer is out.
        async fn current() -> Self {
          let lab = Self::start(Updater::VERSION, Fault::None, false);
          let (mut socket, orders) = lab.agent.connect().await;
          assert_eq!(orders, Some(UpdateOrders::Accepted));
          assert_eq!(hear_update(&mut socket).await, Some((0, UpdateState::Idle)));
          lab
        }

        /// Starts an agent that can update, at a time when this release is on offer.
        fn start(version: &str, fault: Fault, is_held: bool) -> Self {
          let folder = tempfile::tempdir().unwrap();
          let program = folder.path().join("mako-agent");
          std::fs::write(&program, "the old version").unwrap();
          std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
          let releases = Releases::start();
          releases.offer(version, NEW, fault);
          if is_held {
            releases.hold();
          }
          let updater = Updater::custom(releases.manifest(), releases.key(), program).for_agent();
          Self {
            agent: Agent::start_with(UpdateOrders::Accepted, Some(updater)),
            folder,
            releases,
          }
        }

        /// Connects once the agent is in this state.
        async fn connect(&self, attempt: u64, state: UpdateState) -> Client {
          let (mut socket, _) = self.agent.connect().await;
          assert_eq!(hear_update(&mut socket).await, Some((attempt, state)));
          socket
        }

        /// Waits until the agent hands over to the new version.
        async fn finish(self) {
          let program = timeout(PATIENCE, self.agent.serving).await.unwrap().unwrap();
          assert_eq!(program, self.folder.path().join("mako-agent"));
          assert_eq!(std::fs::read(program).unwrap(), NEW);
          assert_eq!(self.releases.downloads(), 1);
        }
      }

      struct NoKeyring;

      impl mako_config::Keyring for NoKeyring {
        fn delete(&self, _: &Host) -> Result<(), mako_config::Error> {
          Ok(())
        }

        fn load(&self, _: &Host) -> Result<Option<Zeroizing<String>>, mako_config::Error> {
          Ok(None)
        }

        fn save(&self, _: &Host, _: &str) -> Result<(), mako_config::Error> {
          Ok(())
        }
      }

      #[tokio::test]
      async fn it_ends_a_connection_that_orders_before_the_greeting_is_done() {
        let lab = Lab::current().await;
        lab.releases.offer("99.9.9", NEW, Fault::None);
        let mut socket = lab.agent.dial().await;
        say(&mut socket, ORDER).await;
        assert!(!matches!(socket.next().await, Some(Ok(Message::Text(_)))));
        let mut socket = lab.agent.dial().await;
        say(&mut socket, r#"{"type":"hello"}"#).await;
        hear::<Response>(&mut socket).await.unwrap();
        say(&mut socket, ORDER).await;
        assert!(!matches!(socket.next().await, Some(Ok(Message::Text(_)))));
        lab.connect(0, UpdateState::Idle).await;
        assert_eq!(lab.releases.downloads(), 0);
      }

      #[tokio::test]
      async fn it_installs_once_and_tells_every_mako_before_it_ends() {
        let lab = Lab::current().await;
        let mut first = lab.connect(0, UpdateState::Idle).await;
        let mut second = lab.connect(0, UpdateState::Idle).await;
        lab.releases.offer("99.9.9", NEW, Fault::None);
        // The agent takes nothing from an order but its kind.
        let order = r#"{"type":"update","version":"1.0.0","url":"http://127.0.0.1:1/file"}"#;
        tokio::join!(say(&mut first, order), say(&mut second, order));
        for socket in [&mut first, &mut second] {
          assert_eq!(hear_update(socket).await, Some((1, UpdateState::Installing)));
          assert_eq!(hear_update(socket).await, None);
        }
        lab.finish().await;
      }

      #[tokio::test]
      async fn it_joins_an_order_to_the_update_that_runs_and_goes_on_alone() {
        let lab = Lab::start("99.9.9", Fault::None, true);
        let mut socket = lab.connect(0, UpdateState::Idle).await;
        say(&mut socket, ORDER).await;
        assert_eq!(hear_update(&mut socket).await, Some((1, UpdateState::Installing)));
        say(&mut socket, ORDER).await;
        say(&mut socket, ORDER).await;
        hear_snapshot(&mut socket).await;
        hear_snapshot(&mut socket).await;
        drop(socket);
        let mut other = lab.connect(1, UpdateState::Installing).await;
        lab.releases.let_go();
        assert_eq!(hear_update(&mut other).await, None);
        lab.finish().await;
      }

      /// Mako 26.12.1 ends the connection over a message that it does not know.
      #[tokio::test]
      async fn it_keeps_the_first_release_connected_through_an_update() {
        let lab = Lab::start("99.9.9", Fault::MissingSystem, false);
        let mut old = lab.agent.dial().await;
        say(&mut old, r#"{"type":"hello","secret":""}"#).await;
        hear::<first_release::Response>(&mut old).await.unwrap();
        say(&mut old, r#"{"type":"stream","since":null}"#).await;
        let mut hear_old = async || loop {
          if let first_release::Response::Snapshot {
            snapshot,
          } = hear(&mut old).await?
          {
            return Some(snapshot);
          }
        };
        let (mut socket, _) = lab.agent.connect().await;
        say(&mut socket, ORDER).await;
        while !matches!(hear_update(&mut socket).await.unwrap(), (1, UpdateState::Failed(_))) {}
        // It says that an agent tries again within an hour, and this one does not.
        for _ in 0..2 {
          assert_eq!(hear_old().await.unwrap().update_error, None);
        }
        lab.releases.offer("99.9.9", NEW, Fault::None);
        lab.releases.hold();
        say(&mut socket, ORDER).await;
        while hear_update(&mut socket).await.unwrap() != (2, UpdateState::Installing) {}
        for _ in 0..2 {
          hear_old().await.unwrap();
        }
        lab.releases.let_go();
        timeout(PATIENCE, async { while hear_old().await.is_some() {} })
          .await
          .unwrap();
        lab.finish().await;
      }

      #[tokio::test]
      async fn it_says_why_each_try_failed_and_starts_a_new_one_when_told() {
        let lab = Lab::current().await;
        let mut socket = lab.connect(0, UpdateState::Idle).await;
        let mut reasons = Vec::new();
        for attempt in 1..=3 {
          lab.releases.offer("99.9.9", NEW, Fault::WrongSignature);
          say(&mut socket, ORDER).await;
          loop {
            match hear_update(&mut socket).await.unwrap() {
              (number, UpdateState::Installing) => assert_eq!(number, attempt),
              (number, UpdateState::Failed(reason)) => {
                assert_eq!(number, attempt);
                reasons.push(reason);
                break;
              }
              other => panic!("{other:?}"),
            }
          }
        }
        assert_eq!(reasons[0], reasons[2]);
        let program = std::fs::read_to_string(lab.folder.path().join("mako-agent"));
        assert_eq!(program.unwrap(), "the old version");
        lab.connect(3, UpdateState::Failed(reasons[0].clone())).await;

        for version in ["26.1.1", Updater::VERSION] {
          lab.releases.offer(version, NEW, Fault::None);
          say(&mut socket, ORDER).await;
          while hear_update(&mut socket).await.unwrap().1 != UpdateState::Newest {}
        }
        // The three with a wrong signature.
        assert_eq!(lab.releases.downloads(), 3);
      }

      #[test]
      fn it_shows_two_makos_a_failure_and_then_an_update() {
        let wait = |what: &str, is_done: &dyn Fn() -> bool| {
          for _ in 0..1000 {
            if is_done() {
              return;
            }
            std::thread::sleep(Duration::from_millis(20));
          }
          panic!("{what}");
        };
        let lab = tokio::runtime::Runtime::new().unwrap().block_on(Lab::current());
        let address = lab.agent.address;
        let folder = tempfile::tempdir().unwrap();
        let makos = ["one", "two"].map(|name| {
          let file = |end: &str| Some(folder.path().join(format!("{name}.{end}")));
          let mako = Monitor::open_with(file("toml"), file("db"), Arc::new(NoKeyring)).unwrap();
          let host = Host::new("box", &address.to_string(), SourceType::Agent).unwrap();
          mako.add_host(host, "").unwrap();
          mako
        });
        let all = |update: &AgentUpdate| {
          wait(&format!("never {update:?}"), &|| {
            makos.iter().all(|mako| {
              let hosts = mako.hosts();
              hosts[0].agent().as_ref().is_some_and(|agent| agent.update() == update)
            })
          });
        };
        let are_online = || makos.iter().all(|mako| mako.hosts()[0].snapshot().is_some());
        wait("not online", &are_online);
        let agent = makos[0].hosts()[0].agent().clone().unwrap();
        assert_eq!(agent.version(), Updater::VERSION);
        assert_eq!(agent.orders(), Some(UpdateOrders::Accepted));

        lab.releases.offer("99.9.9", NEW, Fault::None);
        std::fs::remove_file(lab.folder.path().join("mako-agent")).unwrap();
        assert!(makos[0].update_agent("box"));
        all(&AgentUpdate::Failed("No such file or directory (os error 2)".into()));

        std::fs::write(lab.folder.path().join("mako-agent"), "the old version").unwrap();
        std::fs::set_permissions(
          lab.folder.path().join("mako-agent"),
          std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        lab.releases.hold();
        // The other one tries again.
        assert!(makos[1].update_agent("box"));
        all(&AgentUpdate::Installing);
        lab.releases.let_go();
        all(&AgentUpdate::Restarting);
        lab.agent.serving.blocking_recv().unwrap();
        let _next = Agent::start_at(address, UpdateOrders::Accepted, None);
        wait("not online again", &are_online);
        all(&AgentUpdate::None);
      }
    }

    #[tokio::test]
    async fn it_fills_the_gap_and_then_pushes_snapshots() {
      let agent = Agent::start();
      for second in 0..60 {
        let reading = Reading::default().with_at(second * 1000).with_cpu(Some(1.0));
        agent.samples.history.lock().unwrap().push(reading);
      }
      let events = agent.events(None, 6).await;
      let [
        Event::Agent {
          orders: Some(UpdateOrders::Off),
          version,
          ..
        },
        Event::Connected(detail),
        Event::Update(_),
        Event::History(history),
        Event::Snapshot(first),
        Event::Snapshot(second),
      ] = &events[..]
      else {
        panic!("{events:?}");
      };
      assert_eq!(version, Updater::VERSION);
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
    async fn it_sends_a_slow_client_the_first_snapshot_at_once() {
      let agent = Agent::start();
      let mut fast = agent.connect().await.0;
      hear_snapshot(&mut fast).await;
      let mut slow = agent.dial().await;
      say(&mut slow, r#"{"type":"hello"}"#).await;
      hear::<Response>(&mut slow).await.unwrap();
      say(&mut slow, r#"{"type":"stream","since":null,"interval_ms":10000}"#).await;
      let (first, _) = tokio::join!(hear_snapshot(&mut slow), hear_snapshot(&mut fast));
      // The one that it gets at once is from before it came.
      let newest = hear_snapshot(&mut fast).await;
      assert!(first.at() < newest.at());
    }

    #[tokio::test]
    async fn it_serves_every_mako_at_once_whatever_token_it_has() {
      let agent = Agent::start();
      // From before the agent was installed again, so its certificate is another one too.
      let stale = Token::new([9; 32], b"another certificate");
      let (known, other, none) = tokio::join!(
        agent.events(Some(agent.token.to_string()), 6),
        agent.events(Some(stale.to_string()), 6),
        agent.events(None, 6)
      );
      for events in [known, other, none] {
        assert!(matches!(events.last(), Some(Event::Snapshot(_))), "{events:?}");
      }
    }

    #[tokio::test]
    async fn it_takes_no_order_when_updates_are_off_or_impossible() {
      for answer in [UpdateOrders::Off, UpdateOrders::Impossible] {
        let agent = Agent::start_with(answer, None);
        let (mut socket, orders) = agent.connect().await;
        assert_eq!(orders, Some(answer));
        assert_eq!(hear_update(&mut socket).await, Some((0, UpdateState::Idle)));
        say(&mut socket, ORDER).await;
        // The agent reads an order before it sends another snapshot.
        hear_snapshot(&mut socket).await;
        hear_snapshot(&mut socket).await;
        let (mut other, _) = agent.connect().await;
        assert_eq!(hear_update(&mut other).await, Some((0, UpdateState::Idle)));
      }
    }

    #[tokio::test]
    async fn it_understands_the_words_of_the_first_release() {
      let agent = Agent::start();
      for second in 0..60 {
        let reading = Reading::default().with_at(second * 1000).with_cpu(Some(1.0));
        agent.samples.history.lock().unwrap().push(reading);
      }
      let secret = agent.token.secret();
      for hello in [
        &format!(r#"{{"type":"hello","secret":"{secret}"}}"#),
        r#"{"type":"hello","secret":"wrong"}"#,
        r#"{"type":"hello","secret":""}"#,
        r#"{"type":"hello"}"#,
      ] {
        let mut socket = agent.dial().await;
        say(&mut socket, hello).await;
        let welcome = hear(&mut socket).await;
        assert!(matches!(welcome, Some(first_release::Response::Welcome { .. })));
        say(&mut socket, r#"{"type":"stream","since":null}"#).await;
        let history = hear(&mut socket).await;
        assert!(matches!(history, Some(first_release::Response::History { .. })));
        while !matches!(
          hear(&mut socket).await.unwrap(),
          first_release::Response::Snapshot { .. }
        ) {}
      }
    }
  }
}
