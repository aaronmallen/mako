use std::{
  net::{Ipv4Addr, SocketAddr},
  sync::Arc,
  time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use mako_model::{CONNECTION_LABEL, Ending, Offer, Protected, Reading, Request, Response};
use rustls::{ProtocolVersion, ServerConfig, pki_types::PrivatePkcs8KeyDer};
use serde::Deserialize;
use socket2::{Domain, Socket, Type};
use tokio::{
  net::{TcpListener, TcpStream},
  sync::watch,
  time::{Instant, MissedTickBehavior, interval, sleep_until, timeout},
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};
use tokio_tungstenite::{
  WebSocketStream,
  tungstenite::{self, Message, Utf8Bytes, protocol::WebSocketConfig},
};

use crate::{
  Error,
  approvals::Approvals,
  identity::Identity,
  looks::{Looks, News},
  requests::{Asker, Requests},
  room::{Log, Place, Room, Stage},
  sampler::{INTERVAL, SHORTEST, Samples, Snapshots},
  update::Orders,
  visitor::Visitor,
};

const HISTORY_CHUNK: usize = 2000;
/// How long the connections may take to end before an update starts the new version.
const PARTING: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(10);
/// How often the agent asks for a sign of life from a Mako whose request waits, or that streams faster than once a second.
const PING: Duration = Duration::from_secs(8);
/// How long such a Mako may say nothing.
const SILENCE: Duration = Duration::from_secs(20);

/// The stats that a Mako asked for. Only these leave lines in the log, so that a stranger who asks for approval over and
/// over cannot fill it.
struct Feed {
  /// What is left of the history to send.
  history: std::vec::IntoIter<Reading>,
  /// Whether it asked for less than a second, which costs the host more. Only then does it have to answer pings.
  is_fast: bool,
  live: Snapshots,
  log: Log,
  peer: SocketAddr,
}

impl Feed {
  fn new(peer: SocketAddr, log: &Log, samples: &Samples, since: Option<i64>, interval_ms: Option<u64>) -> Self {
    log.line(&format!("{peer} connected"));
    // It listens first, so that no reading falls between the history and the first snapshot.
    let live = samples.subscribe(interval_ms);
    // A watcher asks from the end of time, and needs no look at a week of readings.
    let history = if since == Some(i64::MAX) {
      Vec::new()
    } else {
      samples.history.since(since)
    };
    Self {
      history: history.into_iter(),
      is_fast: is_fast(interval_ms),
      live,
      log: log.clone(),
      peer,
    }
  }

  /// The next part of the history, and after the last one each snapshot, with whether it is history. It ends when the
  /// agent does.
  async fn next(&mut self) -> Option<(Message, bool)> {
    let readings: Vec<_> = self.history.by_ref().take(HISTORY_CHUNK).collect();
    if !readings.is_empty() {
      if self.history.len() == 0 {
        // The connection can last for months, and would hold the memory of the whole history.
        self.history = Vec::new().into_iter();
      }
      let message = message(&Response::History {
        readings,
      });
      return Some((message, true));
    }
    self.live.next().await.map(|text| (Message::Text(text), false))
  }
}

impl Drop for Feed {
  fn drop(&mut self) {
    self.log.line(&format!("{} left", self.peer));
  }
}

type Stream = WebSocketStream<TlsStream<TcpStream>>;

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
  looks: Option<&Looks>,
  orders: &Orders,
  requests: &Requests,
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
  let log = Log::new(|text| eprintln!("mako-agent: {text}"));
  let mut room = Room::new();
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
        log.line(&error.to_string());
        tokio::time::sleep(Duration::from_secs(1)).await;
        continue;
      }
    };
    // A short message, such as a ping, goes at once. The system could hold it back until the other end has confirmed the
    // one before.
    let _ = stream.set_nodelay(true);
    let Some(place) = room.admit(peer.ip()).await else {
      continue;
    };
    let (acceptor, closing, log) = (acceptor.clone(), closing.clone(), log.clone());
    let (looks, orders, requests, samples) = (looks.cloned(), orders.clone(), requests.clone(), samples.clone());
    tokio::spawn(async move {
      let serve = async {
        let greeting = greet(
          stream,
          &acceptor,
          looks.is_some(),
          &orders,
          requests.approvals(),
          &place,
        );
        if let Ok(Ok(Some(socket))) = timeout(PATIENCE, greeting).await {
          let _ = talk(socket, (peer, &log), &samples, looks, &orders, &requests, closing).await;
        }
      };
      // The other end gets no goodbye when another address needs the place, since it could keep the agent waiting.
      tokio::select! {
        () = place.lost() => {}
        () = serve => {}
      }
    });
  };
  drop((listener, open));
  let _ = timeout(PARTING, room.empty()).await;
  Ok(result)
}

/// The bytes that this connection has and no other. An older TLS than 1.3 has none that a program in between could not
/// share.
fn connection(socket: &Stream) -> Option<[u8; 32]> {
  let (_, session) = socket.get_ref().get_ref();
  if session.protocol_version() != Some(ProtocolVersion::TLSv1_3) {
    return None;
  }
  session.export_keying_material([0; 32], CONNECTION_LABEL, None).ok()
}

/// Lets in anyone who says hello. Whoever can reach an agent may read its stats, and may order the update to a new
/// release unless `Orders` refuses that. What needs an approval goes through `Visitor`, which checks it each time.
async fn greet(
  stream: TcpStream,
  acceptor: &TlsAcceptor,
  looks: bool,
  orders: &Orders,
  approvals: &Approvals,
  place: &Place,
) -> Result<Option<Stream>, tungstenite::Error> {
  let limits = WebSocketConfig::default()
    .max_frame_size(Some(4096))
    .max_message_size(Some(4096));
  let stream = acceptor.accept(stream).await?;
  place.reach(Stage::Secured);
  let mut socket = tokio_tungstenite::accept_async_with_config(stream, Some(limits)).await?;
  let Some(Request::Hello {
    ..
  }) = request(&mut socket).await?
  else {
    return Ok(None);
  };
  place.reach(Stage::Greeted);
  // It does not say who is approved, or how many are.
  let approval = if approvals.refusal().is_none() {
    Offer::Offered
  } else {
    Offer::Unavailable
  };
  let welcome = Response::Welcome {
    approval: Some(approval),
    interval_ms: INTERVAL.as_millis() as u64,
    looks: Some(looks),
    now: mako_model::now(),
    orders: Some(orders.answer()),
    shortest_ms: Some(SHORTEST.as_millis() as u64),
    version: env!("CARGO_PKG_VERSION").into(),
  };
  socket.send(message(&welcome)).await?;
  Ok(Some(socket))
}

fn is_fast(interval_ms: Option<u64>) -> bool {
  interval_ms.is_some_and(|interval| Duration::from_millis(interval) < INTERVAL)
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
  /// What every version puts into a protected request.
  #[derive(Deserialize)]
  #[serde(rename_all = "snake_case", tag = "type")]
  enum Later {
    Protected { ticket: u64 },
  }

  let later = || match serde_json::from_str(text).ok()? {
    Later::Protected {
      ticket,
    } => Some(Request::Protected {
      request: Protected::Unknown,
      ticket,
    }),
  };
  serde_json::from_str(text).ok().or_else(later)
}

/// Ends the connection, and waits until the other side has read all of it. If this side left first with something
/// unread, the system could throw away what is still on its way.
async fn part(mut socket: Stream) -> Result<(), tungstenite::Error> {
  socket.close(None).await?;
  while socket.next().await.transpose()?.is_some() {}
  Ok(())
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

/// Sends the stats once a Mako asks for them, and takes the orders and proofs that arrive meanwhile. An answer goes
/// before the history, and the state of an update before all else, so that no long history and no fast update can hide
/// them. The change log goes last, so that years of it hold no snapshot up. A Mako that asks for neither stats nor
/// approval has to say something every ten seconds.
async fn talk(
  mut socket: Stream,
  (peer, log): (SocketAddr, &Log),
  samples: &Samples,
  looks: Option<Looks>,
  orders: &Orders,
  requests: &Requests,
  mut closing: watch::Receiver<()>,
) -> Result<(), tungstenite::Error> {
  let connection = connection(&socket);
  let mut asker = Asker::new(requests, peer.ip(), connection);
  let mut visitor = Visitor::new(requests.approvals(), connection);
  let mut deadline = Instant::now() + PATIENCE;
  let mut feed: Option<Feed> = None;
  let mut heard = Instant::now();
  let mut hears_updates = false;
  let mut news: Option<News> = None;
  // A Mako cannot see a ping behind a part of its history that is still on its way.
  let mut history_sent = heard;
  let mut ping = interval(PING);
  ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
  // The pings since it last said something. An agent that stood still sent none, and cannot blame a Mako for that time.
  let mut unanswered = 0;
  let mut update = orders.subscribe();
  loop {
    tokio::select! {
      biased;
      Ok(()) = update.changed(), if hears_updates => {
        let latest = Response::Update(update.borrow_and_update().clone());
        send(&mut socket, message(&latest)).await?;
      }
      // Nothing is ever sent here. The other end goes when an update is done.
      _ = closing.changed() => {
        if asker.is_open() {
          let ended = asker.end(Ending::Restarting);
          send(&mut socket, message(&Response::Asking(ended))).await?;
        }
        return part(socket).await;
      }
      asking = asker.news() => {
        deadline = Instant::now() + PATIENCE;
        send(&mut socket, message(&Response::Asking(asking))).await?;
      }
      _ = ping.tick(), if asker.is_open() || feed.as_ref().is_some_and(|feed| feed.is_fast) => {
        let last = if asker.is_open() { heard } else { heard.max(history_sent) };
        if unanswered >= 2 && last.elapsed() > SILENCE {
          return Ok(());
        }
        send(&mut socket, Message::Ping(Default::default())).await?;
        unanswered += 1;
      }
      standing = visitor.news() => send(&mut socket, message(&Response::Approval(standing))).await?,
      incoming = socket.next() => {
        heard = Instant::now();
        unanswered = 0;
        let text = match incoming.transpose()? {
          Some(Message::Text(text)) => text,
          Some(message) if !message.is_close() => continue,
          _ => return Ok(()),
        };
        deadline = Instant::now() + PATIENCE;
        match parse(&text) {
          Some(Request::Ask { commitment }) => {
            let asking = asker.ask(commitment);
            send(&mut socket, message(&Response::Asking(asking))).await?;
          }
          Some(Request::Introduce { introduction, proof }) => {
            let asking = asker.introduce(introduction, &proof);
            send(&mut socket, message(&Response::Asking(asking))).await?;
          }
          Some(Request::Pace { interval_ms }) if feed.is_some() => {
            if let Some(feed) = &mut feed {
              feed.is_fast = is_fast(Some(interval_ms));
              feed.live.change(samples.at_pace(Some(interval_ms)));
            }
          }
          Some(Request::Protected { request, ticket }) => {
            let outcome = visitor.ask(request, ticket).await;
            send(&mut socket, message(&Response::Outcome { outcome, ticket })).await?;
          }
          Some(Request::Prove { key, proof }) => {
            let standing = visitor.prove(key, &proof);
            send(&mut socket, message(&Response::Approval(standing))).await?;
          }
          Some(Request::Changes { after }) if feed.is_some() => {
            if let Some(news) = &mut news {
              news.ask(after);
            }
          }
          Some(Request::Stream { docs, interval_ms, since, updates }) if feed.is_none() => {
            news = looks.clone().filter(|_| docs).map(News::new);
            feed = Some(Feed::new(peer, log, samples, since, interval_ms));
            hears_updates = updates;
            update.mark_changed();
          }
          Some(Request::Update) if feed.is_some() => {
            orders.begin();
          }
          // A Mako that streams may know messages that this agent does not.
          _ if feed.is_some() => {}
          _ => return Ok(()),
        }
      }
      () = sleep_until(deadline), if feed.is_none() && !asker.is_open() => return Ok(()),
      next = async { feed.as_mut()?.next().await }, if feed.is_some() => match next {
        Some((message, is_history)) => {
          send(&mut socket, message).await?;
          if is_history {
            history_sent = Instant::now();
            // Many parts can wait on the way to a slow Mako. It answers after each one that it has read.
            if feed.as_ref().is_some_and(|feed| feed.is_fast) {
              send(&mut socket, Message::Ping(Default::default())).await?;
            }
          }
        }
        None => return Ok(()),
      },
      next = async { news.as_mut()?.next().await }, if news.is_some() => match next {
        Some(next) => send(&mut socket, message(&next)).await?,
        // The agent does not look any more.
        None => news = None,
      },
    }
  }
}

#[cfg(test)]
mod tests {
  use mako_config::SourceType;
  use mako_model::{Inventory, Package, Part, Token, Update, UpdateOrders, UpdateState};
  use mako_sources::{Event, MOST_EVENTS, Source};
  use tokio::sync::mpsc;
  use zeroize::Zeroizing;

  use super::*;
  use crate::{change_log::ChangeLog, folder, looks::Latest, sampler, update};

  mod serve {
    use std::path::{Path, PathBuf};

    use mako_collector::Slower;
    use mako_updater::Updater;
    use pretty_assertions::assert_eq;
    use tokio::sync::oneshot;

    use super::*;

    /// How long a test waits for what the agent has to say. A busy computer can stop a program for many seconds, and only
    /// a test that fails waits this long.
    const LIMIT: Duration = Duration::from_secs(60);
    const ORDER: &str = r#"{"type":"update"}"#;

    struct Agent {
      _running: Running,
      address: SocketAddr,
      approvals: Approvals,
      certificate: Vec<u8>,
      /// Nothing when it was told not to look.
      looks: Option<Host>,
      requests: Requests,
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

      fn start_at(address: SocketAddr, answer: UpdateOrders, updater: Option<Updater>, has_looks: bool) -> Self {
        Self::start_on(address, answer, updater, has_looks, made_up)
      }

      /// Runs an agent on the runtime of the test, so that the test can step its clock.
      fn start_here() -> Self {
        Self::start_here_at("127.0.0.1:0".parse().unwrap())
      }

      fn start_here_at(address: SocketAddr) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let identity = Identity::create(folder.path()).unwrap();
        let listener = bind(address).unwrap();
        let approvals = Approvals::open(folder::hold(folder.path()));
        let requests = Requests::new(&approvals, mako_model::fingerprint(&identity.certificate));
        let samples = made_up(folder.path());
        let (host, looks) = Host::new(folder.path());
        let agent = Self {
          address: listener.local_addr().unwrap(),
          approvals,
          certificate: identity.certificate.clone(),
          looks: Some(host),
          requests: requests.clone(),
          samples: samples.clone(),
          _running: Running(None),
          serving: oneshot::channel().1,
          token: identity.token(),
        };
        tokio::spawn(async move {
          let _folder = folder;
          let orders = Orders::new(UpdateOrders::Off);
          let end = std::future::pending::<()>();
          serve(listener, &identity, &samples, Some(&looks), &orders, &requests, end).await
        });
        agent
      }

      fn start_on(
        address: SocketAddr,
        answer: UpdateOrders,
        updater: Option<Updater>,
        has_looks: bool,
        read: impl FnOnce(&Path) -> Samples + Send + 'static,
      ) -> Self {
        let (tell, told) = std::sync::mpsc::channel();
        let (end, serving) = oneshot::channel();
        let (stop, stopped) = oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
          let runtime = tokio::runtime::Runtime::new().unwrap();
          let program = runtime.block_on(async {
            let folder = tempfile::tempdir().unwrap();
            let identity = Identity::create(folder.path()).unwrap();
            let listener = bind(address).unwrap();
            let samples = read(folder.path());
            let address = listener.local_addr().unwrap();
            let approvals = Approvals::open(folder::hold(folder.path()));
            let requests = Requests::new(&approvals, mako_model::fingerprint(&identity.certificate));
            let (host, looks) = has_looks.then(|| Host::new(folder.path())).unzip();
            tell
              .send((
                address,
                approvals.clone(),
                requests.clone(),
                identity.certificate.clone(),
                samples.clone(),
                identity.token(),
                host,
              ))
              .unwrap();
            let orders = Orders::new(answer);
            let end = update::watch(updater, &orders);
            tokio::select! {
              program = serve(listener, &identity, &samples, looks.as_ref(), &orders, &requests, end) => {
                Some(program.unwrap())
              }
              _ = stopped => None,
            }
          });
          runtime.shutdown_background();
          if let Some(program) = program {
            let _ = end.send(program);
          }
        });
        let (address, approvals, requests, certificate, samples, token, looks) = told.recv().unwrap();
        Self {
          address,
          approvals,
          certificate,
          looks,
          requests,
          samples,
          _running: Running(Some((stop, thread))),
          serving,
          token,
        }
      }

      /// Reads the host with these.
      fn start_reading<R: FnMut() -> mako_model::Snapshot>(
        slower: Slower,
        make: impl FnOnce() -> Result<R, String> + Send + 'static,
      ) -> Self {
        let address = "127.0.0.1:0".parse().unwrap();
        Self::start_on(address, UpdateOrders::Off, None, false, |folder| {
          sampler::start_with(folder, slower, make).0
        })
      }

      /// Runs an agent as `main` does. Whatever it still has to say when it ends is lost.
      fn start_with(answer: UpdateOrders, updater: Option<Updater>) -> Self {
        Self::start_at("127.0.0.1:0".parse().unwrap(), answer, updater, true)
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

      /// Connects as a Mako that keeps docs, and returns whether the agent says that it looks.
      async fn connect_for_docs(&self) -> (Client, Option<bool>) {
        let mut socket = self.dial().await;
        say(&mut socket, r#"{"type":"hello"}"#).await;
        let Some(Response::Welcome {
          looks, ..
        }) = hear(&mut socket).await
        else {
          panic!("no welcome");
        };
        say(&mut socket, r#"{"type":"stream","docs":true,"since":null}"#).await;
        (socket, looks)
      }

      /// Opens a connection with none of Mako's own code.
      async fn dial(&self) -> Client {
        dial_at(self.address, &self.certificate, rustls::DEFAULT_VERSIONS).await
      }

      async fn events(&self, token: Option<String>, count: usize) -> Vec<Event> {
        let host = mako_config::Host::new("box", &self.address.to_string(), SourceType::Agent).unwrap();
        let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
        let source = Source::new(host.target())
          .with_token(token.map(Zeroizing::new))
          .with_latest(Some(20_000));
        let task = tokio::spawn(source.run(sender));
        let mut events = Vec::new();
        while events.len() < count {
          events.push(timeout(LIMIT, receiver.recv()).await.unwrap().unwrap());
        }
        task.abort();
        events
      }

      /// Puts a reading at each of these times in the history. The lock keeps the new ones of the host from coming between.
      fn remember(&self, times: impl Iterator<Item = i64>) {
        let reading = |at| Reading::default().with_at(at).with_cpu(Some(1.0));
        self.samples.history.push_all(times.map(reading));
      }

      /// Asks for a reading this often, in milliseconds.
      async fn stream_at(&self, interval: u64) -> Client {
        let mut socket = self.dial().await;
        say(&mut socket, r#"{"type":"hello"}"#).await;
        let welcome = hear(&mut socket).await;
        assert!(matches!(
          welcome,
          Some(Response::Welcome {
            shortest_ms: Some(100),
            ..
          })
        ));
        let stream = format!(r#"{{"type":"stream","since":null,"interval_ms":{interval}}}"#);
        say(&mut socket, &stream).await;
        socket
      }

      /// Waits until somebody reads the host at these times alone, in milliseconds.
      async fn wait_for_paces(&self, paces: &[u128]) {
        let so = timeout(LIMIT, self.samples.until_paces(paces)).await;
        assert!(so.is_ok(), "{:?}", self.samples.paces());
      }
    }

    type Client = WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;

    /// A clock that only a test moves. After each step the agent answers a slow stream of its own, so by then it has done
    /// what the step asks of it.
    struct Clock {
      _still: std::sync::mpsc::Sender<()>,
      stream: Client,
    }

    impl Clock {
      async fn stop(agent: &Agent) -> Self {
        let mut stream = agent.dial().await;
        say(&mut stream, r#"{"type":"hello"}"#).await;
        assert!(matches!(hear(&mut stream).await, Some(Response::Welcome { .. })));
        // It wants no history.
        let wish = format!(r#"{{"type":"stream","since":{}}}"#, i64::MAX);
        say(&mut stream, &wish).await;
        let mut clock = Self {
          _still: stop_clock(),
          stream,
        };
        // The agent ends a connection that has asked for nothing in time, so it has to read the wish before a step.
        clock.settle(&[]).await;
        clock
      }

      /// Lets this many seconds pass.
      async fn pass(&mut self, seconds: u32) {
        for step in 0..seconds * 4 {
          tokio::time::advance(Duration::from_millis(250)).await;
          // The answer of another Mako to a ping takes one way more than that of the agent, so this asks twice.
          for turn in 0..2 {
            self.settle(&[seconds, step, turn]).await;
          }
        }
      }

      /// Lets this many seconds pass, in which the agent has to end a connection. The system can take a moment to tell the
      /// other end, so this then waits for that by the real clock.
      async fn run_out(&mut self, seconds: u32) {
        self.pass(seconds).await;
        let (_waits, left) = std::sync::mpsc::channel::<()>();
        let _ = tokio::task::spawn_blocking(move || left.recv_timeout(LIMIT)).await;
      }

      async fn settle(&mut self, words: &[u32]) {
        let payload: Vec<u8> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
        check_open(&mut self.stream, &payload).await;
      }
    }

    /// The change log of an agent, and the way to tell its connections about a look.
    struct Host {
      folder: PathBuf,
      latest: watch::Sender<Latest>,
      log: ChangeLog,
    }

    impl Host {
      fn new(folder: &Path) -> (Self, Looks) {
        let (sender, latest) = watch::channel(Latest::default());
        let host = Self {
          folder: folder.into(),
          latest: sender,
          log: ChangeLog::open(folder).unwrap(),
        };
        let looks = Looks {
          folder: folder.into(),
          latest,
        };
        (host, looks)
      }

      fn look(&mut self, at: i64, version: &str) {
        self.log.push(at, host(version)).unwrap();
        self.latest.send_replace(Latest::of(&self.log));
      }
    }

    /// The thread of an agent that has one of its own. The agent ends when the test drops this.
    struct Running(Option<(oneshot::Sender<()>, std::thread::JoinHandle<()>)>);

    impl Drop for Running {
      fn drop(&mut self) {
        if let Some((stop, thread)) = self.0.take() {
          drop(stop);
          let _ = thread.join();
        }
      }
    }

    /// Makes sure that the agent still answers this connection, and skips all that it sent before.
    async fn check_open(socket: &mut Client, payload: &[u8]) {
      socket.send(Message::Ping(payload.to_vec().into())).await.unwrap();
      let answered = async {
        loop {
          match socket.next().await.unwrap().unwrap() {
            Message::Pong(answer) if answer[..] == *payload => return,
            _ => {}
          }
        }
      };
      timeout(LIMIT, answered).await.unwrap();
    }

    /// Opens a connection to what shows this certificate.
    async fn dial_at(
      address: SocketAddr,
      certificate: &[u8],
      versions: &[&'static rustls::SupportedProtocolVersion],
    ) -> Client {
      let stream = secure(address, certificate, versions).await;
      let (socket, _) = tokio_tungstenite::client_async("wss://mako-agent/", stream)
        .await
        .unwrap();
      socket
    }

    /// The next message, or nothing once the agent has ended the connection the right way.
    async fn hear<T: serde::de::DeserializeOwned>(socket: &mut Client) -> Option<T> {
      let heard = async {
        loop {
          match socket.next().await?.unwrap() {
            Message::Close(_) => return None,
            Message::Ping(_) => {}
            message => return Some(serde_json::from_str(message.to_text().unwrap()).unwrap()),
          }
        }
      };
      // Pings come again and again, so the limit is for all of them together.
      timeout(LIMIT, heard).await.unwrap()
    }

    /// The next message about a look or the change log.
    async fn hear_docs(socket: &mut Client) -> Response {
      loop {
        let response = hear(socket).await.unwrap();
        if !matches!(response, Response::History { .. } | Response::Snapshot { .. }) {
          return response;
        }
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

    /// Waits for an event while a client takes all that comes and answers no ping. It returns whether the agent kept the
    /// connection until then. Snapshots come by the real clock, so on a slow computer they would fill the connection of a
    /// client that takes nothing, and the agent would give up on that.
    async fn hold(socket: &mut Client, event: impl Future<Output = ()>) -> bool {
      let mut nowhere = tokio::io::sink();
      tokio::select! {
        () = event => true,
        _ = tokio::io::copy(socket.get_mut(), &mut nowhere) => false,
      }
    }

    /// A host with this version of one program.
    fn host(version: &str) -> Inventory {
      let package = Package::new("nginx", Some(version.into()), Some(true));
      Inventory::default().with_software(vec![mako_model::Source::new("apt", Part::Read(vec![package]))])
    }

    /// The samples of a made-up host. On a busy computer a real reading can take longer than a test waits.
    fn made_up(folder: &Path) -> Samples {
      sampler::start_with(folder, Slower::new(true), || Ok(read_made_up)).0
    }

    /// Runs a test while the clock stands still, so that no computer is too slow for the times of the agent.
    async fn on_a_still_clock<T>(test: impl Future<Output = T>) -> T {
      let _still = stop_clock();
      test.await
    }

    fn read_made_up() -> mako_model::Snapshot {
      mako_model::Snapshot::default().with_at(mako_model::now())
    }

    async fn say(socket: &mut Client, text: &str) {
      socket.send(Message::text(text)).await.unwrap();
    }

    async fn secure(
      address: SocketAddr,
      certificate: &[u8],
      versions: &[&'static rustls::SupportedProtocolVersion],
    ) -> tokio_rustls::client::TlsStream<TcpStream> {
      let mut roots = rustls::RootCertStore::empty();
      roots.add(certificate.to_vec().into()).unwrap();
      #[expect(deprecated, reason = "the same provider as the agent")]
      let provider = rustls::crypto::ring::default_provider();
      let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(versions)
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
      let stream = TcpStream::connect(address).await.unwrap();
      // As Mako does.
      stream.set_nodelay(true).unwrap();
      tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect("mako-agent".try_into().unwrap(), stream)
        .await
        .unwrap()
    }

    /// Stops the clock until the test drops what this returns. A paused clock would run on by itself whenever all tasks
    /// wait, if no blocking task ran. A test that hangs gets the clock back in the end, and then the limits in it count.
    fn stop_clock() -> std::sync::mpsc::Sender<()> {
      tokio::time::pause();
      let (still, ended) = std::sync::mpsc::channel();
      tokio::task::spawn_blocking(move || ended.recv_timeout(10 * LIMIT));
      still
    }

    mod approval {
      use mako_model::{ApprovalId, Asking, Code, GaveUp, Introduction, Key, Outcome, Purpose, Refused, Standing};
      use mako_sources::{ApprovalRequest, Cancel, RequestEnd};
      use pretty_assertions::assert_eq;
      use tokio::io::copy_bidirectional;

      use super::*;
      use crate::visitor::tests::HARMLESS;

      /// A request that waits, as the Mako that asked sees it.
      pub struct Petition {
        code: Code,
        pub id: ApprovalId,
        key: Key,
        pub socket: Client,
      }

      impl Petition {
        /// Asks an agent with nothing in between.
        pub async fn to(agent: &Agent, name: &str) -> Self {
          let mut petition = Self::new(agent.dial().await, &agent.certificate, name).await;
          let waits = Asking::Waits {
            seconds: 600,
          };
          assert_eq!(hear_asking(&mut petition.socket).await, waits);
          petition
        }

        /// Asks for approval over a connection that shows this certificate.
        async fn new(socket: Client, certificate: &[u8], name: &str) -> Self {
          let (mut socket, _) = greet(socket).await;
          let key = Key::random().unwrap();
          let introduction = Introduction::new(*key.public(), name).unwrap();
          let commitment = introduction.commitment();
          tell(
            &mut socket,
            &Request::Ask {
              commitment,
            },
          )
          .await;
          let Asking::Answered {
            id,
            random,
          } = hear_asking(&mut socket).await
          else {
            panic!("no number");
          };
          let code = introduction.code(&mako_model::fingerprint(certificate), &random);
          let proof = key.prove(Purpose::Ask, &exported(&socket)).unwrap();
          tell(
            &mut socket,
            &Request::Introduce {
              introduction,
              proof,
            },
          )
          .await;
          Self {
            code,
            id,
            key,
            socket,
          }
        }
      }

      /// A program in between, with a certificate of its own.
      struct Proxy {
        address: SocketAddr,
        certificate: Vec<u8>,
        listener: TcpListener,
        tls: TlsAcceptor,
      }

      impl Proxy {
        async fn new() -> Self {
          let certified = rcgen::generate_simple_self_signed(vec!["mako-agent".into()]).unwrap();
          let certificate = certified.cert.der().to_vec();
          #[expect(deprecated, reason = "the same provider as the agent")]
          let provider = rustls::crypto::ring::default_provider();
          let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
              vec![certificate.clone().into()],
              PrivatePkcs8KeyDer::from(certified.signing_key.serialize_der()).into(),
            )
            .unwrap();
          let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
          Self {
            address: listener.local_addr().unwrap(),
            certificate,
            listener,
            tls: TlsAcceptor::from(Arc::new(config)),
          }
        }

        async fn accept(&self) -> TlsStream<TcpStream> {
          let (stream, _) = self.listener.accept().await.unwrap();
          self.tls.accept(stream).await.unwrap()
        }

        /// Passes on all that the two sides of one connection say, and gives the connection of the Mako.
        async fn between(self, agent: &Agent) -> Client {
          let (address, own) = (agent.address, agent.certificate.clone());
          let (near, certificate) = (self.address, self.certificate.clone());
          tokio::spawn(async move {
            let mut near = self.accept().await;
            let mut far = secure(address, &own, rustls::DEFAULT_VERSIONS).await;
            let _ = copy_bidirectional(&mut near, &mut far).await;
          });
          dial_at(near, &certificate, rustls::DEFAULT_VERSIONS).await
        }
      }

      /// Approves a Mako at the host, and gives its key and the ID.
      fn approve(agent: &Agent) -> (Key, ApprovalId) {
        let (id, key) = (ApprovalId::random().unwrap(), Key::random().unwrap());
        agent.approvals.approve(id, *key.public(), "desk").unwrap();
        (key, id)
      }

      async fn ask(socket: &mut Client, request: Protected, ticket: u64) -> Outcome {
        tell(
          socket,
          &Request::Protected {
            request,
            ticket,
          },
        )
        .await;
        loop {
          if let Response::Outcome {
            outcome,
            ticket: answered,
          } = hear(socket).await.unwrap()
          {
            assert_eq!(answered, ticket);
            return outcome;
          }
        }
      }

      fn exported(socket: &Client) -> [u8; 32] {
        let (_, session) = socket.get_ref().get_ref();
        session.export_keying_material([0; 32], CONNECTION_LABEL, None).unwrap()
      }

      /// Greets the agent and asks for no stats.
      async fn greet(mut socket: Client) -> (Client, Option<Offer>) {
        say(&mut socket, r#"{"type":"hello"}"#).await;
        let Some(Response::Welcome {
          approval, ..
        }) = hear(&mut socket).await
        else {
          panic!("no welcome");
        };
        (socket, approval)
      }

      async fn hear_asking(socket: &mut Client) -> Asking {
        loop {
          if let Response::Asking(asking) = hear(socket).await.unwrap() {
            return asking;
          }
        }
      }

      async fn hear_standing(socket: &mut Client) -> Standing {
        loop {
          if let Response::Approval(standing) = hear(socket).await.unwrap() {
            return standing;
          }
        }
      }

      async fn prove(socket: &mut Client, key: &Key, purpose: Purpose, connection: &[u8; 32]) -> Standing {
        tell(
          socket,
          &Request::Prove {
            key: *key.public(),
            proof: key.prove(purpose, connection).unwrap(),
          },
        )
        .await;
        hear_standing(socket).await
      }

      /// Connects as this Mako does, for the stats or without them.
      async fn prove_to(agent: &Agent, key: &Key, has_stats: bool) -> (Client, Standing) {
        let mut socket = if has_stats {
          agent.connect().await.0
        } else {
          greet(agent.dial().await).await.0
        };
        let connection = exported(&socket);
        let standing = prove(&mut socket, key, Purpose::Connect, &connection).await;
        (socket, standing)
      }

      /// Passes one connection on to the agent, and ends once the agent has ended it. By then the agent has forgotten what
      /// that Mako asked.
      async fn relay(agent: SocketAddr) -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let passing = tokio::spawn(async move {
          let (mut near, _) = listener.accept().await.unwrap();
          let mut far = TcpStream::connect(agent).await.unwrap();
          let _ = copy_bidirectional(&mut near, &mut far).await;
          // A Mako that leaves can break that off before the agent is done.
          let _ = tokio::io::AsyncWriteExt::shutdown(&mut far).await;
          let _ = tokio::io::copy(&mut far, &mut tokio::io::sink()).await;
        });
        (address, passing)
      }

      fn target(address: SocketAddr) -> mako_model::Target {
        mako_model::Target::new("box", &address.to_string(), mako_model::SourceType::Agent)
      }

      async fn tell(socket: &mut Client, request: &Request) {
        say(socket, &serde_json::to_string(request).unwrap()).await;
      }

      #[tokio::test]
      async fn it_answers_a_proof_before_the_history() {
        let agent = Agent::start();
        let (key, id) = approve(&agent);
        agent.remember((0..60).map(|second| second * 1000));
        let (mut socket, _) = greet(agent.dial().await).await;
        let prove = Request::Prove {
          key: *key.public(),
          proof: key.prove(Purpose::Connect, &exported(&socket)).unwrap(),
        };
        // Both arrive at once, so the history waits when the agent reads the proof.
        let stream = Message::text(r#"{"type":"stream","since":null}"#);
        socket.feed(stream).await.unwrap();
        tell(&mut socket, &prove).await;
        let answer = hear(&mut socket).await.unwrap();
        assert!(matches!(answer, Response::Approval(Standing::Approved { id: heard }) if heard == id));
        assert!(matches!(hear(&mut socket).await.unwrap(), Response::History { .. }));
      }

      /// The code of Mako itself is at the other end here.
      #[tokio::test]
      async fn it_approves_a_mako_and_tells_it_how_the_request_ended() {
        let agent = Agent::start();
        let (cancel, key) = (Cancel::default(), Key::random().unwrap());
        let ask = async |address| {
          let request = ApprovalRequest::start(&target(address), &key, "desk", &cancel).await;
          let request = request.unwrap();
          let waiting = agent.requests.list().remove(0);
          assert_eq!((request.code, request.id), (waiting.code, waiting.id));
          assert_eq!(waiting.name, "desk");
          assert_eq!(request.certificate, mako_model::fingerprint(&agent.certificate));
          request
        };
        let request = ask(agent.address).await;
        agent.requests.refuse(request.id).unwrap();
        assert_eq!(request.end(&cancel).await, RequestEnd::Refused);
        let request = ask(agent.address).await;
        agent.requests.confirm(request.id).unwrap();
        assert_eq!(agent.approvals.approved(key.public()), Some(request.id));
        assert_eq!(request.end(&cancel).await, RequestEnd::Confirmed);
        let (address, ended) = relay(agent.address).await;
        let request = ask(address).await;
        cancel.cancel();
        assert_eq!(request.end(&cancel).await, RequestEnd::Cancelled);
        timeout(LIMIT, ended).await.unwrap().unwrap();
        assert!(agent.requests.list().is_empty());
      }

      #[tokio::test]
      async fn it_approves_a_mako_that_a_person_confirms() {
        // A Mako waits here and answers no ping meanwhile. The agent ends it only by this clock.
        on_a_still_clock(async {
          let agent = Agent::start_here();
          let mut mako = Petition::to(&agent, "desk").await;
          let mut other = Petition::to(&agent, "desk").await;
          let list = agent.requests.list();
          assert_eq!(list.len(), 2);
          let listed = list.iter().find(|waiting| waiting.id == mako.id).unwrap();
          assert_eq!((listed.code, listed.name.as_str()), (mako.code, "desk"));
          assert!(listed.address.is_loopback());
          assert_eq!(agent.requests.confirm(mako.id), Ok(None));
          let confirmed = Asking::Ended(Ending::Confirmed);
          assert_eq!(hear_asking(&mut mako.socket).await, confirmed);
          agent.requests.refuse(other.id).unwrap();
          let refused = Asking::Ended(Ending::Refused);
          assert_eq!(hear_asking(&mut other.socket).await, refused);
          let (_, standing) = prove_to(&agent, &mako.key, true).await;
          assert_eq!(
            standing,
            Standing::Approved {
              id: mako.id
            }
          );
          let (_, standing) = prove_to(&agent, &other.key, true).await;
          assert_eq!(standing, Standing::NotApproved);
        })
        .await;
      }

      /// The code of Mako itself is at the other end here.
      #[tokio::test]
      async fn it_does_what_mako_asks_once_it_approved_it() {
        use mako_sources::{Approval, AskKey, NotSent, ProtectedError};

        let agent = Agent::start();
        let (key, id) = approve(&agent);
        let known = mako_model::KnownAgent {
          certificate: mako_model::fingerprint(&agent.certificate).try_into().unwrap(),
          id,
          key: key.public().id(),
        };
        let seed = key.to_text();
        let (sender, mut events) = mpsc::channel(MOST_EVENTS);
        let source = Source::new(target(agent.address))
          .with_approval(Some(known))
          .with_key(AskKey::new(move || Ok(seed.parse().unwrap())));
        tokio::spawn(source.run(sender));
        let mut protected = None;
        let mut hear = async || loop {
          match timeout(LIMIT, events.recv()).await.unwrap().unwrap() {
            Event::Agent {
              protected: requests, ..
            } => protected = Some(requests),
            Event::Approval(approval) => return (approval, protected.clone().unwrap()),
            _ => {}
          }
        };
        let (approval, requests) = hear().await;
        assert_eq!(approval, Approval::Approved(id));
        let gone = Outcome::GaveUp(GaveUp::Gone {
          not_saved: None,
        });
        let request = Protected::GiveUp {
          id,
        };
        assert_eq!(requests.ask(request.clone(), PATIENCE).await, Ok(gone));
        assert_eq!(hear().await.0, Approval::NotApproved);
        // Mako can ask again whether it is off the saved list too, and nothing else.
        let not_listed = Outcome::GaveUp(GaveUp::NotListed {
          is_saved: true,
        });
        assert_eq!(requests.ask(request, PATIENCE).await, Ok(not_listed));
        let not_sent = ProtectedError::NotSent(NotSent::NotApproved);
        assert_eq!(requests.ask(Protected::Unknown, PATIENCE).await, Err(not_sent));
      }

      #[tokio::test]
      async fn it_ends_a_connection_that_wants_nothing() {
        let agent = Agent::start_here();
        let (mut socket, offer) = greet(agent.dial().await).await;
        assert_eq!(offer, Some(Offer::Offered));
        let mut clock = Clock::stop(&agent).await;
        tokio::select! {
          ended = socket.next() => assert!(!matches!(ended, Some(Ok(Message::Text(_))))),
          () = clock.run_out(11) => panic!("it goes on"),
        }
      }

      #[tokio::test]
      async fn it_forgets_a_mako_that_leaves_or_vanishes() {
        let agent = Agent::start_here();
        let (address, ended) = relay(agent.address).await;
        let socket = dial_at(address, &agent.certificate, rustls::DEFAULT_VERSIONS).await;
        let mut left = Petition::new(socket, &agent.certificate, "left").await;
        assert!(matches!(hear_asking(&mut left.socket).await, Asking::Waits { .. }));
        let mut silent = Petition::to(&agent, "silent").await;
        let mut clock = Clock::stop(&agent).await;
        assert_eq!(agent.requests.list().len(), 2);
        drop(left);
        timeout(LIMIT, ended).await.unwrap().unwrap();
        assert_eq!(agent.requests.list().len(), 1);
        assert_eq!(agent.requests.list()[0].name, "silent");
        assert!(hold(&mut silent.socket, clock.pass(19)).await);
        assert_eq!(agent.requests.list().len(), 1);
        assert!(!hold(&mut silent.socket, clock.run_out(10)).await);
        assert!(agent.requests.list().is_empty());
      }

      /// A stranger at one address of this computer does all it can to hold every place, and a Mako comes from another.
      #[tokio::test]
      async fn it_has_room_for_a_mako_while_a_stranger_holds_every_connection() {
        on_a_still_clock(async {
          let agent = Agent::start_here_at("[::]:0".parse().unwrap());
          if agent.address.is_ipv4() {
            // Without IPv6 this computer has no second address that the agent tells from the first.
            return;
          }
          let port = agent.address.port();
          let stranger = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
          let own = SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port));
          let certificate = agent.certificate.clone();
          let streams = async |address, interval: u64| {
            let mut socket = dial_at(address, &certificate, rustls::DEFAULT_VERSIONS).await;
            say(&mut socket, r#"{"type":"hello"}"#).await;
            let stream = format!(r#"{{"type":"stream","since":null,"interval_ms":{interval}}}"#);
            say(&mut socket, &stream).await;
            socket
          };
          let mut held = Vec::new();
          for _ in 0..crate::room::LIMIT {
            held.push(streams(stranger, 1000).await);
          }
          for socket in &mut held {
            hear_snapshot(socket).await;
          }
          let attacks = tokio::spawn({
            let certificate = certificate.clone();
            async move {
              let mut open = std::collections::VecDeque::new();
              let mut index = 0_u64;
              loop {
                index += 1;
                let mut stream = TcpStream::connect(stranger).await.unwrap();
                match index % 4 {
                  0 => {}
                  // The start of a greeting in TLS that never goes on.
                  1 => drop(tokio::io::AsyncWriteExt::write_all(&mut stream, &[22, 3, 1]).await),
                  2 => continue,
                  _ => {
                    let (greeted, done) = oneshot::channel();
                    tokio::spawn({
                      let certificate = certificate.clone();
                      async move {
                        let mut socket = dial_at(stranger, &certificate, rustls::DEFAULT_VERSIONS).await;
                        say(&mut socket, r#"{"type":"hello"}"#).await;
                        say(&mut socket, r#"{"type":"stream","since":null}"#).await;
                        let _ = greeted.send(());
                        std::future::pending::<()>().await;
                      }
                    });
                    // The agent lets it in or drops it, and then that task ends with an error. Without this wait the
                    // stranger would use up the ports of this computer.
                    let _ = done.await;
                  }
                }
                open.push_back(stream);
                if open.len() > 100 {
                  open.pop_front();
                }
              }
            }
          });
          let mut stats = streams(own, 100).await;
          hear_snapshot(&mut stats).await;
          let socket = dial_at(own, &certificate, rustls::DEFAULT_VERSIONS).await;
          let mut mako = Petition::new(socket, &certificate, "desk").await;
          assert!(matches!(hear_asking(&mut mako.socket).await, Asking::Waits { .. }));
          // A third one has room too.
          let mut next = streams(own, 100).await;
          for _ in 0..5 {
            hear_snapshot(&mut stats).await;
          }
          hear_snapshot(&mut next).await;
          assert!(!attacks.is_finished());
          assert_eq!(agent.requests.list().len(), 1);
          assert_eq!(agent.requests.confirm(mako.id), Ok(None));
          let confirmed = Asking::Ended(Ending::Confirmed);
          assert_eq!(hear_asking(&mut mako.socket).await, confirmed);
          attacks.abort();
        })
        .await;
      }

      #[tokio::test]
      async fn it_keeps_a_request_that_waits_among_a_thousand_others() {
        on_a_still_clock(async {
          let agent = Agent::start_here();
          let mut mako = Petition::to(&agent, "desk").await;
          // It must hear nothing before its end.
          let (stop, mut stopped) = watch::channel(());
          let hears = tokio::spawn(async move {
            loop {
              tokio::select! {
                _ = stopped.changed() => return mako,
                message = mako.socket.next() => assert!(!message.unwrap().unwrap().is_text()),
              }
            }
          });
          for _ in 0..1000 {
            let mut stranger = Petition::to(&agent, "desk").await;
            let _ = stranger.socket.close(None).await;
          }
          stop.send(()).unwrap();
          let mut mako = hears.await.unwrap();
          let list = agent.requests.list();
          let listed = list.iter().find(|waiting| waiting.id == mako.id).unwrap();
          assert_eq!(listed.code, mako.code);
          assert_eq!(agent.requests.confirm(mako.id), Ok(None));
          let confirmed = Asking::Ended(Ending::Confirmed);
          assert_eq!(hear_asking(&mut mako.socket).await, confirmed);
          assert_eq!(agent.approvals.list().len(), 1);
        })
        .await;
      }

      #[tokio::test]
      async fn it_refuses_a_protected_request_and_says_why() {
        let agent = Agent::start();
        let (key, _) = approve(&agent);
        // Another Mako is approved and connected all the time.
        let (_other, _) = prove_to(&agent, &key, true).await;
        for has_stats in [true, false] {
          let mut socket = if has_stats {
            agent.connect().await.0
          } else {
            greet(agent.dial().await).await.0
          };
          let refused = |why| Outcome::Refused(why);
          assert_eq!(
            ask(&mut socket, Protected::Unknown, HARMLESS).await,
            refused(Refused::NoProof)
          );
          let stranger = Key::random().unwrap();
          let connection = exported(&socket);
          for (purpose, connection) in [(Purpose::Connect, [0; 32]), (Purpose::Ask, connection)] {
            let standing = prove(&mut socket, &stranger, purpose, &connection).await;
            assert_eq!(standing, Standing::WrongProof);
          }
          assert_eq!(
            ask(&mut socket, Protected::Unknown, HARMLESS).await,
            refused(Refused::NoProof)
          );
          let standing = prove(&mut socket, &stranger, Purpose::Connect, &connection).await;
          assert_eq!(standing, Standing::NotApproved);
          assert_eq!(
            ask(&mut socket, Protected::Unknown, HARMLESS).await,
            refused(Refused::NotApproved)
          );
          // The key of the other Mako, which is approved, comes too late here.
          let standing = prove(&mut socket, &key, Purpose::Connect, &connection).await;
          assert_eq!(standing, Standing::SecondProof);
          assert_eq!(
            ask(&mut socket, Protected::Unknown, HARMLESS).await,
            refused(Refused::NotApproved)
          );
        }
      }

      #[tokio::test]
      async fn it_refuses_what_only_a_later_version_knows() {
        let agent = Agent::start();
        let (key, _) = approve(&agent);
        let (mut socket, _) = prove_to(&agent, &key, true).await;
        for request in [
          r#"{"type":"protected","request":{"type":"dance","to":1},"ticket":7,"new":1}"#,
          r#"{"type":"protected","request":{"type":"give_up","id":7},"ticket":7}"#,
          r#"{"type":"protected","ticket":7}"#,
        ] {
          say(&mut socket, request).await;
          loop {
            if let Response::Outcome {
              outcome,
              ticket,
            } = hear(&mut socket).await.unwrap()
            {
              assert_eq!((outcome, ticket), (Outcome::Refused(Refused::UnknownRequest), 7));
              break;
            }
          }
        }
      }

      /// It makes a request of its own on each side, since it cannot pass on the one of the Mako.
      #[tokio::test]
      async fn it_shows_another_code_when_a_program_in_between_asks_for_itself() {
        let agent = Agent::start();
        let proxy = Proxy::new().await;
        let (near, certificate) = (proxy.address, mako_model::fingerprint(&proxy.certificate));
        // The code of Mako itself is at the other end here.
        let mako = tokio::spawn(async move {
          let key = Key::random().unwrap();
          ApprovalRequest::start(&target(near), &key, "desk", &Cancel::default()).await
        });
        let mut victim = tokio_tungstenite::accept_async(proxy.accept().await).await.unwrap();
        let mut hear = async || {
          let message = victim.next().await.unwrap().unwrap();
          serde_json::from_str::<Request>(message.to_text().unwrap()).unwrap()
        };
        assert!(matches!(hear().await, Request::Hello { .. }));
        let Petition {
          code,
          id,
          mut socket,
          ..
        } = Petition::to(&agent, "desk").await;
        // It answers the pings of the agent.
        tokio::spawn(async move { while let Some(Ok(_)) = socket.next().await {} });
        let answer = async |socket: &mut Stream, response: Response| socket.send(message(&response)).await.unwrap();
        drop(hear);
        let welcome = Response::Welcome {
          approval: Some(Offer::Offered),
          interval_ms: 1000,
          looks: None,
          now: 0,
          orders: None,
          shortest_ms: None,
          version: String::new(),
        };
        answer(&mut victim, welcome).await;
        victim.next().await.unwrap().unwrap();
        let random = mako_model::Bytes::random().unwrap();
        let number = Asking::Answered {
          id,
          random,
        };
        answer(&mut victim, Response::Asking(number)).await;
        let introduce = victim.next().await.unwrap().unwrap();
        let Ok(Request::Introduce {
          introduction, ..
        }) = serde_json::from_str(introduce.to_text().unwrap())
        else {
          panic!("no introduction");
        };
        let waits = Asking::Waits {
          seconds: 600,
        };
        answer(&mut victim, Response::Asking(waits)).await;
        let mako = mako.await.unwrap().unwrap();
        // The program can work out the code that the Mako shows, and the host shows another.
        assert_eq!(introduction.code(&certificate, &random), mako.code);
        assert_eq!(mako.certificate, certificate);
        let list = agent.requests.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].code, code);
        assert_ne!(list[0].code, mako.code);
      }

      #[tokio::test]
      async fn it_takes_a_mako_off_the_list_when_that_asks() {
        let agent = Agent::start();
        let (key, old) = approve(&agent);
        let (other_key, other_id) = approve(&agent);
        let (mut stats, _) = prove_to(&agent, &key, true).await;
        let (mut other, _) = prove_to(&agent, &other_key, true).await;
        // The same Mako was approved again, so the first ID is an old one.
        let new = ApprovalId::random().unwrap();
        agent.approvals.approve(new, *key.public(), "desk").unwrap();
        let approved = Standing::Approved {
          id: new,
        };
        assert_eq!(hear_standing(&mut stats).await, approved);
        let (mut socket, standing) = prove_to(&agent, &key, false).await;
        assert_eq!(standing, approved);
        for id in [old, other_id] {
          let request = Protected::GiveUp {
            id,
          };
          let not_listed = Outcome::GaveUp(GaveUp::NotListed {
            is_saved: true,
          });
          assert_eq!(ask(&mut socket, request, 1).await, not_listed);
        }
        assert_eq!(agent.approvals.approved(key.public()), Some(new));
        let request = Protected::GiveUp {
          id: new,
        };
        let gone = Outcome::GaveUp(GaveUp::Gone {
          not_saved: None,
        });
        assert_eq!(ask(&mut socket, request, 2).await, gone);
        assert_eq!(hear_standing(&mut stats).await, Standing::NotApproved);
        assert_eq!(agent.approvals.approved(other_key.public()), Some(other_id));
        // The other one hears nothing of this but its stats.
        for _ in 0..3 {
          let message = hear(&mut other).await.unwrap();
          assert!(!matches!(message, Response::Approval(_)), "{message:?}");
        }
      }

      #[tokio::test]
      async fn it_takes_a_proof_for_its_own_connection_alone() {
        let agent = Agent::start();
        let (key, id) = approve(&agent);
        let (mut one, _) = greet(agent.dial().await).await;
        let (mut two, _) = greet(agent.dial().await).await;
        let (first, second) = (exported(&one), exported(&two));
        assert_eq!(
          prove(&mut one, &key, Purpose::Connect, &second).await,
          Standing::WrongProof
        );
        assert_eq!(
          prove(&mut two, &key, Purpose::Connect, &first).await,
          Standing::WrongProof
        );
        // They still take their own.
        for (socket, connection) in [(&mut one, first), (&mut two, second)] {
          let standing = prove(socket, &key, Purpose::Connect, &connection).await;
          assert_eq!(
            standing,
            Standing::Approved {
              id
            }
          );
        }
      }

      /// A program in between has a certificate of its own and passes on all that each side says.
      #[tokio::test]
      async fn it_takes_no_proof_from_a_program_in_between() {
        let agent = Agent::start();
        let (key, _) = approve(&agent);
        let (mut socket, _) = greet(Proxy::new().await.between(&agent).await).await;
        let connection = exported(&socket);
        let standing = prove(&mut socket, &key, Purpose::Connect, &connection).await;
        assert_eq!(standing, Standing::WrongProof);
      }

      #[tokio::test]
      async fn it_takes_no_proof_over_an_older_tls_and_still_sends_stats() {
        let agent = Agent::start();
        let (key, _) = approve(&agent);
        let socket = dial_at(agent.address, &agent.certificate, &[&rustls::version::TLS12]).await;
        let (mut socket, _) = greet(socket).await;
        let connection = exported(&socket);
        let standing = prove(&mut socket, &key, Purpose::Connect, &connection).await;
        assert_eq!(standing, Standing::OldTls);
        say(&mut socket, r#"{"type":"stream","since":null}"#).await;
        hear_snapshot(&mut socket).await;
      }

      #[tokio::test]
      async fn it_takes_no_request_that_a_program_in_between_passes_on() {
        let agent = Agent::start();
        let socket = Proxy::new().await.between(&agent).await;
        let mut mako = Petition::new(socket, &agent.certificate, "desk").await;
        let malformed = Asking::Ended(Ending::Malformed);
        assert_eq!(hear_asking(&mut mako.socket).await, malformed);
        assert!(agent.requests.list().is_empty());
        assert!(agent.requests.confirm(mako.id).is_err());
      }

      #[tokio::test]
      async fn it_tells_an_open_connection_of_each_change() {
        let agent = Agent::start();
        let (key, id) = approve(&agent);
        for has_stats in [true, false] {
          let (mut socket, standing) = prove_to(&agent, &key, has_stats).await;
          let id = agent.approvals.approved(key.public()).unwrap_or(id);
          assert_eq!(
            standing,
            Standing::Approved {
              id
            }
          );
          assert_eq!(ask(&mut socket, Protected::Unknown, HARMLESS).await, Outcome::Done);
          agent.approvals.take_back(id).unwrap();
          assert_eq!(
            ask(&mut socket, Protected::Unknown, HARMLESS).await,
            Outcome::Refused(Refused::NotApproved)
          );
          let id = ApprovalId::random().unwrap();
          agent.approvals.approve(id, *key.public(), "desk").unwrap();
          let approved = timeout(LIMIT, async {
            while hear_standing(&mut socket).await
              != (Standing::Approved {
                id,
              })
            {}
          });
          approved.await.unwrap();
          assert_eq!(ask(&mut socket, Protected::Unknown, HARMLESS).await, Outcome::Done);
        }
      }
    }

    /// The answers as Mako 26.12.1 reads them. These stay as they are when the types in `mako-model` change.
    #[expect(dead_code, reason = "the tests read their shape alone")]
    mod first_release {
      use super::*;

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

    mod looks {
      use mako_model::{Entry, EntryKind};
      use mako_sources::Looks as Schedule;
      use pretty_assertions::assert_eq;

      use super::*;

      const ALL: &str = r#"{"type":"changes","after":null}"#;

      async fn hear_changes(socket: &mut Client) -> (Vec<Entry>, bool) {
        loop {
          if let Response::Changes {
            entries,
            is_last,
            ..
          } = hear_docs(socket).await
          {
            return (entries, is_last);
          }
        }
      }

      #[tokio::test]
      async fn it_gives_nothing_when_looks_are_off() {
        let agent = Agent::start_at("127.0.0.1:0".parse().unwrap(), UpdateOrders::Off, None, false);
        let (mut socket, looks) = agent.connect_for_docs().await;
        assert_eq!(looks, Some(false));
        say(&mut socket, ALL).await;
        for _ in 0..4 {
          let response = hear(&mut socket).await.unwrap();
          assert!(
            matches!(response, Response::History { .. } | Response::Snapshot { .. }),
            "{response:?}"
          );
        }
      }

      #[tokio::test]
      async fn it_gives_two_makos_the_look_the_log_and_what_comes_later() {
        let mut agent = Agent::start();
        agent.looks.as_mut().unwrap().look(1000, "1");
        let (mut one, looks) = agent.connect_for_docs().await;
        let (mut two, _) = agent.connect_for_docs().await;
        assert_eq!(looks, Some(true));
        let mut last = String::new();
        for socket in [&mut one, &mut two] {
          let Response::Look {
            look,
            newest,
          } = hear_docs(socket).await
          else {
            panic!("no look");
          };
          assert_eq!((look.at(), look.inventory()), (1000, &host("1")));
          say(socket, ALL).await;
          let (entries, _) = hear_changes(socket).await;
          assert_eq!(entries[0].kind(), &EntryKind::Started);
          assert_eq!(Some(entries[0].id()), newest.as_ref());
          assert!(hear_changes(socket).await.1);
          last = entries[0].id().clone();
        }
        let looks = agent.looks.as_mut().unwrap();
        looks.look(2000, "1");
        for socket in [&mut one, &mut two] {
          let news = hear_docs(socket).await;
          assert!(
            matches!(
              news,
              Response::Looked {
                at: 2000,
                ..
              }
            ),
            "{news:?}"
          );
        }
        looks.look(3000, "2");
        for socket in [&mut one, &mut two] {
          let news = hear_docs(socket).await;
          assert!(matches!(news, Response::Look { .. }), "{news:?}");
          say(socket, &format!(r#"{{"type":"changes","after":"{last}"}}"#)).await;
          let (entries, _) = hear_changes(socket).await;
          assert_eq!(entries.len(), 1);
          assert_eq!((entries[0].from(), entries[0].to()), (2000, 3000));
        }
      }

      #[tokio::test]
      async fn it_goes_on_with_years_of_changes_where_the_connection_broke() {
        let mut agent = Agent::start();
        let looks = agent.looks.as_mut().unwrap();
        for number in 1..=6 {
          let packages = (0..2000).map(|at| Package::new(format!("package-{at}"), Some(format!("{number}")), None));
          let source = mako_model::Source::new("apt", Part::Read(packages.collect()));
          let inventory = Inventory::default().with_software(vec![source]);
          looks.log.push(number * 1000, inventory).unwrap();
        }
        let (mut socket, _) = agent.connect_for_docs().await;
        say(&mut socket, ALL).await;
        let (mut entries, _) = hear_changes(&mut socket).await;
        // A snapshot comes before the rest of a long log.
        assert!(entries.len() < 6);
        drop(socket);
        let (mut socket, _) = agent.connect_for_docs().await;
        let last = entries.last().unwrap().id().clone();
        say(&mut socket, &format!(r#"{{"type":"changes","after":"{last}"}}"#)).await;
        loop {
          let (part, is_last) = hear_changes(&mut socket).await;
          entries.extend(part);
          if is_last {
            break;
          }
        }
        assert_eq!(
          entries.iter().map(Entry::to).collect::<Vec<_>>(),
          [1000, 2000, 3000, 4000, 5000, 6000]
        );
        hear_snapshot(&mut socket).await;
      }

      #[tokio::test]
      async fn it_keeps_the_second_release_connected() {
        let mut agent = Agent::start();
        agent.looks.as_mut().unwrap().look(1000, "1");
        let mut socket = agent.dial().await;
        say(&mut socket, r#"{"type":"hello","secret":""}"#).await;
        hear::<second_release::Response>(&mut socket).await.unwrap();
        say(&mut socket, r#"{"type":"stream","since":null,"updates":true}"#).await;
        let mut snapshots = 0;
        while snapshots < 3 {
          if matches!(
            hear(&mut socket).await.unwrap(),
            second_release::Response::Snapshot { .. }
          ) {
            snapshots += 1;
          }
          agent
            .looks
            .as_mut()
            .unwrap()
            .look(2000 + snapshots, &format!("1.{snapshots}"));
        }
      }

      #[tokio::test]
      async fn it_lets_no_reading_wait_behind_a_long_log() {
        const PARTS: usize = 40;

        // The agent ends a connection that takes nothing for ten seconds.
        on_a_still_clock(async {
          let agent = Agent::start_here();
          // Each entry fills a part of its own, and all of them are more than the connection can hold.
          let lines: String = (0..PARTS)
            .map(|number| {
              let line = mako_model::Line::new(mako_model::Sign::Changed, "x".repeat(1_000_000));
              let entry = Entry::new(EntryKind::Changes, 1, 2).with_id(format!("a1-{number}"));
              serde_json::to_string(&entry.with_lines(vec![line])).unwrap() + "\n"
            })
            .collect();
          std::fs::write(agent.looks.as_ref().unwrap().folder.join("changes.jsonl"), lines).unwrap();
          let mut socket = agent.dial().await;
          say(&mut socket, r#"{"type":"hello"}"#).await;
          say(
            &mut socket,
            r#"{"type":"stream","docs":true,"interval_ms":100,"since":null}"#,
          )
          .await;
          say(&mut socket, ALL).await;
          hear_changes(&mut socket).await;
          // It takes nothing until the agent has a newer reading for it.
          let mut readings = agent.samples.at_pace(Some(100));
          let mut at = 0;
          for _ in 0..2 {
            let text = timeout(LIMIT, readings.next()).await.unwrap().unwrap();
            let Response::Snapshot {
              snapshot,
            } = serde_json::from_str(&text).unwrap()
            else {
              panic!("{text}");
            };
            at = snapshot.at();
          }
          loop {
            match hear(&mut socket).await.unwrap() {
              Response::Snapshot {
                snapshot,
              } if snapshot.at() >= at => break,
              Response::Changes {
                is_last, ..
              } => assert!(!is_last, "the reading waited behind the whole log"),
              _ => {}
            }
          }
        })
        .await;
      }

      #[tokio::test]
      async fn it_reaches_a_source_that_wants_looks() {
        let mut agent = Agent::start();
        agent.looks.as_mut().unwrap().look(1000, "1");
        let target = mako_model::Target::new("box", &agent.address.to_string(), SourceType::Agent);
        let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
        let task = tokio::spawn(Source::new(target).with_looks(Schedule::after(None)).run(sender));
        let mut ask = None;
        let entries = loop {
          match timeout(LIMIT, receiver.recv()).await.unwrap().unwrap() {
            Event::Agent {
              changes,
              looks: Some(true),
              ..
            } => ask = Some(changes),
            Event::Look(look) => assert_eq!(look.unwrap().inventory(), &host("1")),
            Event::Newest(_) => ask.as_ref().unwrap().send(None).unwrap(),
            Event::Changes {
              entries, ..
            } => break entries,
            _ => {}
          }
        };
        assert_eq!(entries[0].kind(), &EntryKind::Started);
        task.abort();
      }

      #[tokio::test]
      async fn it_says_that_it_cannot_read_its_log_and_gives_all_once_it_can() {
        let mut agent = Agent::start();
        let looks = agent.looks.as_mut().unwrap();
        looks.look(1000, "1");
        let folder = looks.folder.clone();
        let (log, aside) = (folder.join("changes.jsonl"), folder.join("aside"));
        std::fs::rename(&log, &aside).unwrap();
        // Nobody can read a folder as a file, whatever the user may do.
        std::fs::create_dir(&log).unwrap();
        let (mut socket, _) = agent.connect_for_docs().await;
        say(&mut socket, ALL).await;
        let said = loop {
          if let Response::Changes {
            entries,
            failure,
            is_last,
          } = hear_docs(&mut socket).await
          {
            assert!(entries.is_empty() && is_last);
            break failure;
          }
        };
        assert!(said.is_some_and(|reason| !reason.contains("os error")));
        std::fs::remove_dir(&log).unwrap();
        std::fs::rename(&aside, &log).unwrap();
        say(&mut socket, ALL).await;
        assert_eq!(hear_changes(&mut socket).await.0.len(), 1);
        assert!(hear_changes(&mut socket).await.1);
      }

      #[tokio::test]
      async fn it_says_why_a_look_failed_after_the_last_good_one() {
        let mut agent = Agent::start();
        let looks = agent.looks.as_mut().unwrap();
        looks.look(1000, "1");
        looks.latest.send_modify(|latest| latest.failure = Some("no".into()));
        let (mut socket, _) = agent.connect_for_docs().await;
        assert!(matches!(hear_docs(&mut socket).await, Response::Look { .. }));
        assert!(matches!(hear_docs(&mut socket).await, Response::LookFailed { reason } if reason == "no"));
      }
    }

    /// The whole of Mako but its window, against this agent.
    mod makos {
      use mako_config::Host;
      use mako_model::{ApprovalId, Key, KnownAgent};
      use mako_monitor::{
        Approval, GiveUpEnd, HostState, LostApproval, Monitor, Offering, PetitionEnd, PetitionStep, SeenApproval,
      };
      use pretty_assertions::assert_eq;

      use super::*;

      struct Mako {
        folder: tempfile::TempDir,
        key: Key,
        monitor: Monitor,
      }

      impl Mako {
        /// Approves this Mako at the host and adds that host.
        fn approved_on(agent: &Agent) -> (Self, ApprovalId) {
          let (mako, id) = (Self::new(), ApprovalId::random().unwrap());
          agent.approvals.approve(id, *mako.key.public(), "desk").unwrap();
          let known = KnownAgent {
            certificate: mako_model::fingerprint(&agent.certificate).try_into().unwrap(),
            id,
            key: mako.key.public().id(),
          };
          mako.add(agent, Some(known));
          (mako, id)
        }

        fn new() -> Self {
          let (folder, key) = (tempfile::tempdir().unwrap(), Key::random().unwrap());
          Self {
            monitor: open(&folder, &key),
            folder,
            key,
          }
        }

        fn add(&self, agent: &Agent, known: Option<KnownAgent>) {
          let host = Host::new("box", &agent.address.to_string(), SourceType::Agent).unwrap();
          self.monitor.add_host(host.with_approval(known), "").unwrap();
        }

        fn state(&self) -> HostState {
          self.monitor.hosts().remove(0)
        }

        fn step(&self) -> PetitionStep {
          self.monitor.petitions().remove(0).step
        }

        fn until(&self, approval: &Approval) {
          self.until_so(&format!("{approval:?}"), |state| {
            state.approval().as_ref() == Some(approval)
          });
        }

        fn until_so(&self, what: &str, is_so: impl Fn(&HostState) -> bool) {
          self.monitor.wait_until(what, || is_so(&self.state()));
        }
      }

      /// A keyring that has the key of this Mako alone.
      struct OwnKey(Zeroizing<String>);

      impl mako_config::Keyring for OwnKey {
        fn delete(&self, _: &Host) -> Result<(), mako_config::Error> {
          Ok(())
        }

        fn load(&self, _: &Host) -> Result<Option<Zeroizing<String>>, mako_config::Error> {
          Ok(None)
        }

        fn load_key(&self) -> Result<Option<Zeroizing<String>>, mako_config::Error> {
          Ok(Some(self.0.clone()))
        }

        fn lock_path(&self) -> Option<PathBuf> {
          None
        }

        fn save(&self, _: &Host, _: &str) -> Result<(), mako_config::Error> {
          Ok(())
        }

        fn save_key(&self, _: &str) -> Result<(), mako_config::Error> {
          Ok(())
        }
      }

      fn open(folder: &tempfile::TempDir, key: &Key) -> Monitor {
        let file = |name| Some(folder.path().join(name));
        Monitor::open_with(file("config.toml"), file("history.db"), Arc::new(OwnKey(key.to_text()))).unwrap()
      }

      #[test]
      fn it_approves_two_that_ask_at_once() {
        let agent = Agent::start();
        let makos = [Mako::new(), Mako::new()];
        for mako in &makos {
          mako.add(&agent, None);
          // The offer comes a moment before the host counts as online.
          mako.until_so("an offer", |state| {
            state.is_online() && state.offering() == Offering::Offered
          });
          assert!(mako.monitor.ask_approval("box", false));
        }
        let ids = makos.each_ref().map(|mako| {
          mako.until_so("a code", |_| matches!(mako.step(), PetitionStep::Code { .. }));
          let PetitionStep::Code {
            code,
            id,
            ..
          } = mako.step()
          else {
            panic!("no code");
          };
          let list = agent.requests.list();
          assert_eq!(list.iter().find(|waiting| waiting.code == code).unwrap().id, id);
          id
        });
        assert_eq!(agent.requests.list().len(), 2);
        for (mako, id) in makos.iter().zip(ids) {
          agent.requests.confirm(id).unwrap();
          mako.until_so("a confirmed request", |_| {
            matches!(mako.step(), PetitionStep::Confirmed { .. })
          });
          assert_eq!(mako.state().approval(), Some(Approval::Never));
        }
        for (mako, id) in makos.iter().zip(ids) {
          mako.monitor.settle_petition("box", true);
          let approved = PetitionEnd::Approved {
            id,
            old: None,
          };
          assert!(matches!(mako.step(), PetitionStep::Ended(end) if end == approved));
          mako.until(&Approval::Approved);
          assert_eq!(agent.approvals.approved(mako.key.public()), Some(id));
        }
        makos[0].until(&Approval::Approved);
        assert_eq!(agent.approvals.list().len(), 2);
      }

      #[test]
      fn it_gives_up_the_approval_of_one_and_leaves_the_other() {
        let agent = Agent::start();
        let (first, id) = Mako::approved_on(&agent);
        let (second, second_id) = Mako::approved_on(&agent);
        first.until(&Approval::Approved);
        second.until(&Approval::Approved);
        assert_eq!(first.monitor.give_up_approval("box", id), GiveUpEnd::Gone);
        assert_eq!(first.state().approval(), Some(Approval::Never));
        assert_eq!(agent.approvals.list().len(), 1);
        first.until_so("stats", HostState::is_online);
        assert_eq!(second.state().approval(), Some(Approval::Approved));
        assert!(second.state().is_online());

        let seen = SeenApproval::of(&second.state());
        second.monitor.remove_approved_host("box", &seen, true).unwrap();
        assert_eq!(second.monitor.telling()[0].id, second_id);
        let is_told = || second.monitor.telling().is_empty();
        second.monitor.wait_until("an agent that was told", is_told);
        assert!(agent.approvals.list().is_empty());
        assert!(second.monitor.left_approvals().is_empty());
      }

      #[test]
      fn it_knows_which_of_two_the_agent_approved() {
        let agent = Agent::start();
        let (approved, id) = Mako::approved_on(&agent);
        let other = Mako::new();
        other.add(&agent, None);
        approved.until(&Approval::Approved);
        other.until_so("stats", |state| state.snapshot().is_some());
        assert_eq!(other.state().approval(), Some(Approval::Never));
        assert!(other.state().protected().is_none());

        let Mako {
          folder,
          key,
          monitor,
        } = approved;
        drop(monitor);
        let approved = Mako {
          monitor: open(&folder, &key),
          folder,
          key,
        };
        approved.until(&Approval::Approved);
        assert_eq!(approved.state().host().approval().unwrap().id, id);
        agent.approvals.revoke(id).unwrap();
        approved.until(&Approval::Lost(LostApproval::NotListed));
        assert!(approved.state().is_online());
        approved.monitor.forget_approval("box").unwrap();
        assert_eq!(approved.state().approval(), Some(Approval::Never));
      }
    }

    /// The programs in these releases are shell scripts.
    #[cfg(unix)]
    mod orders {
      use mako_config::Host;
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
          let program = timeout(LIMIT, self.agent.serving).await.unwrap().unwrap();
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

        fn load_key(&self) -> Result<Option<Zeroizing<String>>, mako_config::Error> {
          Ok(None)
        }

        fn lock_path(&self) -> Option<PathBuf> {
          None
        }

        fn save(&self, _: &Host, _: &str) -> Result<(), mako_config::Error> {
          Ok(())
        }

        fn save_key(&self, _: &str) -> Result<(), mako_config::Error> {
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
      async fn it_ends_a_request_for_approval_before_it_restarts() {
        let lab = Lab::start("99.9.9", Fault::None, true);
        let mut mako = approval::Petition::to(&lab.agent, "desk").await;
        let id = mako.id;
        // It answers the pings of the agent meanwhile.
        let hears = tokio::spawn(async move {
          let ended = hear::<Response>(&mut mako.socket).await;
          (ended, hear::<Response>(&mut mako.socket).await)
        });
        let mut socket = lab.connect(0, UpdateState::Idle).await;
        say(&mut socket, ORDER).await;
        lab.releases.let_go();
        let (ended, after) = hears.await.unwrap();
        assert!(matches!(
          ended,
          Some(Response::Asking(mako_model::Asking::Ended(Ending::Restarting)))
        ));
        assert!(after.is_none());
        assert!(lab.agent.requests.confirm(id).is_err());
        assert!(lab.agent.approvals.list().is_empty());
        lab.finish().await;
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
        timeout(LIMIT, async { while hear_old().await.is_some() {} })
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

      #[tokio::test]
      async fn it_sends_nothing_that_the_new_version_printed() {
        let lab = Lab::current().await;
        let program = b"#!/bin/sh\necho cannot open /home/one/secret >&2\nexit 1\n";
        lab.releases.offer("99.9.9", program, Fault::None);
        let mut socket = lab.connect(0, UpdateState::Idle).await;
        say(&mut socket, ORDER).await;
        assert_eq!(hear_update(&mut socket).await, Some((1, UpdateState::Installing)));
        let reason = "The new version does not start on this host.";
        let failed = UpdateState::Failed(reason.into());
        assert_eq!(hear_update(&mut socket).await, Some((1, failed)));
      }

      #[test]
      fn it_shows_two_makos_a_failure_and_then_an_update() {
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
          makos[0].wait_until(&format!("{update:?}"), || {
            makos.iter().all(|mako| {
              let hosts = mako.hosts();
              hosts[0].agent().as_ref().is_some_and(|agent| agent.update() == update)
            })
          });
        };
        let are_online = || makos.iter().all(|mako| mako.hosts()[0].snapshot().is_some());
        makos[0].wait_until("both online", are_online);
        let agent = makos[0].hosts()[0].agent().clone().unwrap();
        assert_eq!(agent.version(), Updater::VERSION);
        assert_eq!(agent.orders(), Some(UpdateOrders::Accepted));

        lab.releases.offer("99.9.9", NEW, Fault::None);
        std::fs::remove_file(lab.folder.path().join("mako-agent")).unwrap();
        assert!(makos[0].update_agent("box"));
        all(&AgentUpdate::Failed(
          "The agent cannot put the new version in its place.".into(),
        ));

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
        let _next = Agent::start_at(address, UpdateOrders::Accepted, None, true);
        makos[0].wait_until("both online again", are_online);
        all(&AgentUpdate::None);
      }
    }

    /// The answers as Mako 26.12.2 reads them. Its snapshots and readings are those of 26.12.1.
    #[expect(dead_code, reason = "the tests read their shape alone")]
    mod second_release {
      use super::{
        first_release::{Reading, Snapshot},
        *,
      };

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
        Update(Update),
        Welcome {
          interval_ms: u64,
          now: i64,
          #[serde(default)]
          orders: Option<UpdateOrders>,
          version: String,
        },
      }

      #[derive(Debug, Deserialize)]
      pub struct Update {
        attempt: u64,
        state: UpdateState,
      }

      #[derive(Debug, Deserialize)]
      #[serde(rename_all = "snake_case")]
      pub enum UpdateOrders {
        Accepted,
        Impossible,
        Off,
      }

      #[derive(Debug, Deserialize)]
      #[serde(rename_all = "snake_case")]
      pub enum UpdateState {
        Failed(String),
        Idle,
        Installing,
        Newest,
      }
    }

    #[tokio::test]
    async fn it_answers_a_ping_with_its_payload_while_streaming() {
      let agent = Agent::start();
      let mut socket = agent.stream_at(1000).await;
      hear_snapshot(&mut socket).await;
      socket.send(Message::Ping(vec![1, 2, 3].into())).await.unwrap();
      timeout(LIMIT, async {
        loop {
          if let Message::Pong(payload) = socket.next().await.unwrap().unwrap() {
            assert_eq!(&payload[..], &[1, 2, 3]);
            break;
          }
        }
        hear_snapshot(&mut socket).await;
      })
      .await
      .unwrap();
    }

    #[tokio::test]
    async fn it_changes_the_pace_of_a_stream_and_sends_no_history_again() {
      let agent = Agent::start_reading(Slower::that_hangs(true, true), || Ok(read_made_up));
      agent.remember((0..60).map(|second| second * 1000));
      let mut socket = agent.stream_at(100).await;
      let history = hear::<Response>(&mut socket).await;
      assert!(matches!(history, Some(Response::History { .. })));
      let mut next = async |text: Option<&str>| {
        if let Some(text) = text {
          say(&mut socket, text).await;
        }
        match hear(&mut socket).await.unwrap() {
          Response::Snapshot {
            snapshot,
          } => snapshot,
          other => panic!("{other:?}"),
        }
      };
      // Only a full reading has the processes here, since the slow group hangs.
      let mut snapshot = next(Some(r#"{"type":"pace","interval_ms":1000}"#)).await;
      while snapshot.tasks_pending() {
        snapshot = next(None).await;
      }
      agent.wait_for_paces(&[]).await;
      assert!(!next(None).await.tasks_pending());
      next(Some(r#"{"type":"pace","interval_ms":100}"#)).await;
      agent.wait_for_paces(&[100]).await;
      for _ in 0..5 {
        next(None).await;
      }
      // A pace that nobody reads any more ends at its next reading.
      assert_eq!(agent.samples.paces(), [100]);
    }

    #[tokio::test]
    async fn it_checks_a_stream_only_while_that_is_fast() {
      let agent = Agent::start_here();
      let mut socket = agent.stream_at(1000).await;
      let mut clock = Clock::stop(&agent).await;
      assert!(hold(&mut socket, clock.pass(30)).await);
      say(&mut socket, r#"{"type":"pace","interval_ms":200}"#).await;
      assert!(hold(&mut socket, agent.wait_for_paces(&[200])).await);
      assert!(hold(&mut socket, clock.pass(19)).await);
      say(&mut socket, r#"{"type":"pace","interval_ms":1000}"#).await;
      assert!(hold(&mut socket, agent.wait_for_paces(&[])).await);
      assert!(hold(&mut socket, clock.pass(40)).await);
      say(&mut socket, r#"{"type":"pace","interval_ms":200}"#).await;
      assert!(hold(&mut socket, agent.wait_for_paces(&[200])).await);
      assert!(!hold(&mut socket, clock.run_out(29)).await);
      agent.wait_for_paces(&[]).await;
    }

    #[tokio::test]
    async fn it_ends_a_connection_that_changes_the_pace_of_no_stream() {
      let agent = Agent::start();
      let mut socket = agent.dial().await;
      say(&mut socket, r#"{"type":"hello"}"#).await;
      hear::<Response>(&mut socket).await.unwrap();
      say(&mut socket, r#"{"type":"pace","interval_ms":100}"#).await;
      assert!(!matches!(
        timeout(LIMIT, socket.next()).await.unwrap(),
        Some(Ok(Message::Text(_)))
      ));
    }

    #[tokio::test]
    async fn it_ends_a_fast_stream_that_says_nothing_and_no_other() {
      /// Reads a stream and answers its pings, and counts the snapshots and the pings.
      fn listen(mut socket: Client) -> (tokio::task::JoinHandle<()>, watch::Receiver<(u32, u32)>) {
        let (tell, told) = watch::channel((0, 0));
        let listening = tokio::spawn(async move {
          while let Some(Ok(message)) = socket.next().await {
            tell.send_modify(|(snapshots, pings)| {
              *snapshots += u32::from(message.is_text());
              *pings += u32::from(message.is_ping());
            });
          }
        });
        (listening, told)
      }

      let agent = Agent::start_here();
      let mut mute = agent.stream_at(200).await;
      let (slow, mut of_slow) = listen(agent.stream_at(1000).await);
      let (fast, mut of_fast) = listen(agent.stream_at(100).await);
      let mut clock = Clock::stop(&agent).await;
      assert!(hold(&mut mute, agent.wait_for_paces(&[100, 200])).await);
      assert!(hold(&mut mute, clock.pass(19)).await);
      assert!(!hold(&mut mute, clock.run_out(10)).await);
      agent.wait_for_paces(&[100]).await;
      clock.pass(40).await;
      tokio::time::resume();
      for told in [&mut of_slow, &mut of_fast] {
        let (snapshots, _) = *told.borrow_and_update();
        let goes_on = told.wait_for(|(now, _)| *now > snapshots);
        drop(timeout(LIMIT, goes_on).await.unwrap().unwrap());
      }
      assert!(!slow.is_finished() && !fast.is_finished());
      assert_eq!(of_slow.borrow().1, 0);
      assert!(of_fast.borrow().1 > 0);
    }

    #[test]
    fn it_ends_with_its_test() {
      let agent = Agent::start();
      let address = agent.address;
      assert!(std::net::TcpStream::connect(address).is_ok());
      drop(agent);
      assert!(std::net::TcpStream::connect(address).is_err());
    }

    #[tokio::test]
    async fn it_fills_the_gap_and_then_pushes_snapshots() {
      let agent = Agent::start();
      agent.remember((0..60).map(|second| second * 1000));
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
      assert!(first.at() >= 100_000 && second.at() > first.at());
    }

    #[tokio::test]
    async fn it_keeps_a_fast_stream_after_it_stood_still_itself() {
      let agent = Agent::start_here();
      let mut socket = agent.stream_at(200).await;
      let mut clock = Clock::stop(&agent).await;
      assert!(hold(&mut socket, agent.wait_for_paces(&[200])).await);
      tokio::time::advance(Duration::from_secs(60)).await;
      assert!(hold(&mut socket, clock.pass(1)).await);
      assert!(!hold(&mut socket, clock.run_out(29)).await);
    }

    #[tokio::test]
    async fn it_keeps_older_makos_connected_while_an_approval_changes() {
      let agent = Agent::start();
      let mut first = agent.dial().await;
      say(&mut first, r#"{"type":"hello","secret":""}"#).await;
      say(&mut first, r#"{"type":"stream","since":null}"#).await;
      let mut second = agent.dial().await;
      say(&mut second, r#"{"type":"hello","secret":""}"#).await;
      say(&mut second, r#"{"type":"stream","since":null,"updates":true}"#).await;
      let key = *mako_model::Key::random().unwrap().public();
      let _waiting = approval::Petition::to(&agent, "desk").await;
      for _ in 0..3 {
        let id = mako_model::ApprovalId::random().unwrap();
        agent.approvals.approve(id, key, "desk").unwrap();
        while !matches!(
          hear(&mut first).await.unwrap(),
          first_release::Response::Snapshot { .. }
        ) {}
        while !matches!(
          hear(&mut second).await.unwrap(),
          second_release::Response::Snapshot { .. }
        ) {}
        agent.approvals.take_back(id).unwrap();
      }
    }

    #[tokio::test]
    async fn it_sends_a_long_history_in_parts_and_none_from_the_end_of_time() {
      let agent = Agent::start();
      agent.remember((0..=4500).map(|step| step * 10_000));
      let histories = async |since: &str| {
        let mut socket = agent.dial().await;
        say(&mut socket, r#"{"type":"hello"}"#).await;
        hear::<Response>(&mut socket).await.unwrap();
        say(&mut socket, &format!(r#"{{"type":"stream","since":{since}}}"#)).await;
        let mut parts = Vec::new();
        while let Response::History {
          readings,
        } = hear(&mut socket).await.unwrap()
        {
          parts.push(readings);
        }
        parts
      };
      let parts = histories("null").await;
      assert_eq!(parts[..2].iter().map(Vec::len).collect::<Vec<_>>(), [2000, 2000]);
      let times: Vec<_> = parts.concat().iter().map(Reading::at).collect();
      let seeded: Vec<_> = (0..4500).map(|step| step * 10_000).collect();
      let start = times.iter().position(|at| *at == 0).unwrap();
      assert_eq!(times[start..start + 4500], seeded);
      assert!(histories(&i64::MAX.to_string()).await.is_empty());
    }

    #[tokio::test]
    async fn it_sends_a_slow_client_the_first_snapshot_at_once() {
      let address = "127.0.0.1:0".parse().unwrap();
      let agent = Agent::start_on(address, UpdateOrders::Off, None, false, Samples::still);
      // Nobody reads the host after this.
      let snapshot = mako_model::Snapshot::default().with_at(10_000);
      agent.samples.sample(10, || snapshot);
      let mut slow = agent.dial().await;
      say(&mut slow, r#"{"type":"hello"}"#).await;
      hear::<Response>(&mut slow).await.unwrap();
      say(&mut slow, r#"{"type":"stream","since":null,"interval_ms":10000}"#).await;
      assert_eq!(hear_snapshot(&mut slow).await.at(), 10_000);
    }

    #[tokio::test]
    async fn it_sends_the_quick_numbers_while_the_others_hang() {
      let (_hold, held) = std::sync::mpsc::channel::<()>();
      let agents = [
        Agent::start_reading(Slower::new(true), move || {
          let _ = held.recv();
          Err::<fn() -> mako_model::Snapshot, _>(String::new())
        }),
        Agent::start_reading(Slower::that_hangs(false, true), || Ok(read_made_up)),
        Agent::start_reading(Slower::that_hangs(true, false), || Ok(read_made_up)),
      ];
      for agent in agents {
        let mut socket = agent.stream_at(100).await;
        let mut last = 0;
        for _ in 0..10 {
          let snapshot = hear_snapshot(&mut socket).await;
          assert!(snapshot.memory().total() > 0 && snapshot.at() > last);
          last = snapshot.at();
        }
      }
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
    async fn it_takes_no_long_history_for_silence() {
      let agent = Agent::start_here();
      // Few enough parts for the system to hold, so the agent sends them all at once.
      agent.remember((0..4 * HISTORY_CHUNK as i64).map(|step| step * 10_000));
      let mut socket = agent.stream_at(200).await;
      let mut clock = Clock::stop(&agent).await;
      // It takes them all in more than the time for silence, and each one in less.
      for _ in 0..4 {
        clock.pass(9).await;
        assert!(matches!(hear(&mut socket).await, Some(Response::History { .. })));
      }
      // What it took could have come before the agent ended the connection.
      check_open(&mut socket, b"still here").await;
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

    #[test]
    fn it_tells_an_older_mako_of_the_cores_without_harm() {
      let snapshot = mako_model::Snapshot::default().with_temperatures(Some(50.0), vec![Some(60.0), None]);
      let text = serde_json::to_string(&Response::Snapshot {
        snapshot: Box::new(snapshot),
      })
      .unwrap();
      assert!(text.contains("core_temperatures"), "{text}");
      let first = serde_json::from_str(&text).unwrap();
      assert!(matches!(first, first_release::Response::Snapshot { .. }));
      let second = serde_json::from_str(&text).unwrap();
      assert!(matches!(second, second_release::Response::Snapshot { .. }));
    }

    #[tokio::test]
    async fn it_understands_the_words_of_the_first_release() {
      let agent = Agent::start();
      agent.remember((0..60).map(|second| second * 1000));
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
