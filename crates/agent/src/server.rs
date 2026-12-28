use std::{
  net::{Ipv4Addr, SocketAddr},
  sync::Arc,
  time::Duration,
};

use futures_util::{SinkExt, StreamExt, stream::FuturesUnordered};
use mako_model::{CONNECTION_LABEL, Ending, Offer, Protected, Reading, Request, Response, WATCHER_PROTOCOL};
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
  sampler::{INTERVAL, Samples},
  update::Orders,
  viewer::Viewer,
  visitor::{Answer, Visitor},
  watch::Job,
};

/// How long a message of an approved Mako may be, such as a change with a long list. The library takes one limit for a
/// whole connection, so `SHORT` counts by hand.
const LONG: usize = 64 * 1024 + 1024;
/// How long a message of any other Mako may be.
const SHORT: usize = 4096;
const HISTORY_CHUNK: usize = 2000;
/// How long the connections may take to end before an update starts the new version.
const PARTING: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(10);
/// How often the agent asks for a sign of life from a Mako whose request waits.
const PING: Duration = Duration::from_secs(8);
/// How long such a Mako may say nothing.
const SILENCE: Duration = Duration::from_secs(20);

type Stream = WebSocketStream<TlsStream<TcpStream>>;

/// The stats that a Mako asked for. Only these leave lines in the log, so that a stranger who asks for approval over and
/// over cannot fill it.
struct Feed {
  /// The next part of the history to send.
  chunk: Option<Vec<Reading>>,
  history: std::vec::IntoIter<Vec<Reading>>,
  live: watch::Receiver<Option<Utf8Bytes>>,
  log: Log,
  peer: SocketAddr,
}

impl Drop for Feed {
  fn drop(&mut self) {
    self.log.line(&format!("{} left", self.peer));
  }
}

impl Feed {
  fn new(peer: SocketAddr, log: &Log, samples: &Samples, since: Option<i64>, interval_ms: Option<u64>) -> Self {
    log.line(&format!("{peer} connected"));
    // It listens first, so that no reading falls between the history and the first snapshot.
    let live = samples.subscribe(interval_ms);
    let readings = samples.history.lock().unwrap().since(since);
    let mut history = readings
      .chunks(HISTORY_CHUNK)
      .map(<[Reading]>::to_vec)
      .collect::<Vec<_>>()
      .into_iter();
    Self {
      chunk: history.next(),
      history,
      live,
      log: log.clone(),
      peer,
    }
  }

  /// The next part of the history, and after the last one each snapshot. It ends when the agent does.
  async fn next(&mut self) -> Option<Message> {
    if let Some(readings) = self.chunk.take() {
      self.chunk = self.history.next();
      return Some(message(&Response::History {
        readings,
      }));
    }
    loop {
      self.live.changed().await.ok()?;
      if let Some(text) = self.live.borrow_and_update().clone() {
        return Some(Message::Text(text));
      }
    }
  }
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
  (samples, looks): (&Samples, Option<&Looks>),
  orders: &Orders,
  requests: &Requests,
  job: &Job,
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
    let Some(place) = room.admit(peer.ip()).await else {
      continue;
    };
    let (acceptor, closing, log) = (acceptor.clone(), closing.clone(), log.clone());
    let (job, looks, samples) = (job.clone(), looks.cloned(), samples.clone());
    let (orders, requests) = (orders.clone(), requests.clone());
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
          let shown = (&samples, looks);
          let _ = talk(socket, (peer, &log), shown, &orders, &requests, &job, closing).await;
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

/// Lets in anyone who says hello. An agent only sends stats, so whoever can reach it may read them.
async fn greet(
  stream: TcpStream,
  acceptor: &TlsAcceptor,
  looks: bool,
  orders: &Orders,
  approvals: &Approvals,
  place: &Place,
) -> Result<Option<Stream>, tungstenite::Error> {
  let limits = WebSocketConfig::default()
    .max_frame_size(Some(LONG))
    .max_message_size(Some(LONG));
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
    version: env!("CARGO_PKG_VERSION").into(),
  };
  socket.send(message(&welcome)).await?;
  Ok(Some(socket))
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
    Protected {
      #[serde(default)]
      request: serde_json::Value,
      ticket: u64,
    },
  }

  let later = || match serde_json::from_str(text).ok()? {
    Later::Protected {
      request,
      ticket,
    } => Some(Request::Protected {
      request: match request["protocol"]
        .as_u64()
        .and_then(|protocol| protocol.try_into().ok())
      {
        // Every request about the watcher has this number. With another one than ours they all get the same answer, so
        // this one can stand for each of them.
        Some(protocol) if protocol != WATCHER_PROTOCOL => Protected::Watcher {
          follows: false,
          protocol,
        },
        _ => Protected::Unknown,
      },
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
    Some(Message::Text(text)) if text.len() <= SHORT => Ok(parse(&text)),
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
/// approval, and does not look at the watcher, has to say something every ten seconds.
async fn talk(
  mut socket: Stream,
  (peer, log): (SocketAddr, &Log),
  (samples, looks): (&Samples, Option<Looks>),
  orders: &Orders,
  requests: &Requests,
  job: &Job,
  mut closing: watch::Receiver<()>,
) -> Result<(), tungstenite::Error> {
  let mut asker = Asker::new(requests, peer.ip(), connection(&socket));
  let mut visitor = Visitor::new(requests.approvals(), job, connection(&socket));
  let mut viewer: Option<Viewer> = None;
  let mut deadline = Instant::now() + PATIENCE;
  let mut later = FuturesUnordered::new();
  let mut feed: Option<Feed> = None;
  let mut heard = Instant::now();
  let mut hears_updates = false;
  let mut news: Option<News> = None;
  let mut ping = interval(PING);
  ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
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
      _ = ping.tick(), if asker.is_open() || viewer.is_some() => {
        if heard.elapsed() > SILENCE {
          return Ok(());
        }
        send(&mut socket, Message::Ping(Default::default())).await?;
      }
      standing = visitor.news() => send(&mut socket, message(&Response::Approval(standing))).await?,
      // Without its approval, a Mako does not even hear what came of its own request.
      Some((outcome, ticket)) = later.next() => if visitor.is_approved() {
        send(&mut socket, message(&Response::Outcome { outcome, ticket })).await?;
      },
      incoming = socket.next() => {
        heard = Instant::now();
        let text = match incoming.transpose()? {
          Some(Message::Text(text)) if text.len() <= SHORT || visitor.is_approved() => text,
          Some(message) if !message.is_text() && !message.is_close() => continue,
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
          Some(Request::Protected { request, ticket }) => {
            match visitor.ask(request, ticket).await {
              Answer::Later(outcome) => later.push(async move { (outcome.await, ticket) }),
              Answer::Now(outcome) => send(&mut socket, message(&Response::Outcome { outcome, ticket })).await?,
            }
            viewer = visitor.viewer().or(viewer);
          }
          Some(Request::Prove { key, proof }) => {
            let standing = visitor.prove(key, &proof);
            send(&mut socket, message(&Response::Approval(standing))).await?;
          }
          Some(Request::Changes { after }) if feed.is_some() => {
            if let Some(news) = &mut news {
              news.ask(after.as_deref());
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
      () = sleep_until(deadline), if feed.is_none() && viewer.is_none() && later.is_empty() && !asker.is_open() => return Ok(()),
      next = async { feed.as_mut()?.next().await }, if feed.is_some() => match next {
        Some(message) => send(&mut socket, message).await?,
        None => return Ok(()),
      },
      // This comes after the stats, so that a long report on a slow network does not hold them up.
      next = async { viewer.as_mut()?.next().await }, if viewer.is_some() => match next {
        Some(piece) => send(&mut socket, message(&Response::Watcher { piece })).await?,
        None => {
          deadline = Instant::now() + PATIENCE;
          viewer = None;
        }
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
  use mako_sources::{Event, Source};
  use tokio::sync::mpsc;
  use zeroize::Zeroizing;

  use super::*;
  use crate::{change_log::ChangeLog, folder, looks::Latest, sampler, update};

  mod serve {
    use std::path::PathBuf;

    use mako_updater::Updater;
    use pretty_assertions::assert_eq;
    use tokio::sync::oneshot;

    use super::*;

    const ORDER: &str = r#"{"type":"update"}"#;

    struct Agent {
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

    /// The change log of an agent, and the way to tell its connections about a look.
    struct Host {
      latest: watch::Sender<Latest>,
      log: ChangeLog,
    }

    impl Host {
      fn look(&mut self, at: i64, version: &str) {
        self.log.push(at, host(version)).unwrap();
        self.latest.send_replace(Latest::of(&self.log));
      }
    }

    impl Agent {
      fn start() -> Self {
        Self::start_with(UpdateOrders::Off, None)
      }

      fn start_as(
        address: SocketAddr,
        answer: UpdateOrders,
        updater: Option<Updater>,
        job: Job,
        has_looks: bool,
      ) -> Self {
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
            let approvals = Approvals::open(folder::hold(folder.path()));
            let requests = Requests::new(&approvals, mako_model::fingerprint(&identity.certificate));
            let (host, looks) = has_looks
              .then(|| {
                let log = ChangeLog::open(folder.path()).unwrap();
                let (sender, latest) = watch::channel(Latest::default());
                let folder = folder.path().into();
                (
                  Host {
                    latest: sender,
                    log,
                  },
                  Looks {
                    folder,
                    latest,
                  },
                )
              })
              .unzip();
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
            serve(
              listener,
              &identity,
              (&samples, looks.as_ref()),
              &orders,
              &requests,
              &job,
              end,
            )
            .await
            .unwrap()
          });
          runtime.shutdown_background();
          let _ = end.send(program);
        });
        let (address, approvals, requests, certificate, samples, token, looks) = told.recv().unwrap();
        Self {
          address,
          approvals,
          certificate,
          looks,
          requests,
          samples,
          serving,
          token,
        }
      }

      fn start_at(address: SocketAddr, answer: UpdateOrders, updater: Option<Updater>, has_looks: bool) -> Self {
        Self::start_as(address, answer, updater, Job::NoFolder, has_looks)
      }

      /// Runs an agent as `main` does. Whatever it still has to say when it ends is lost.
      fn start_with(answer: UpdateOrders, updater: Option<Updater>) -> Self {
        Self::start_at("127.0.0.1:0".parse().unwrap(), answer, updater, true)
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

      /// Runs an agent that does this about the job of watcher.
      fn start_with_job(job: Job) -> Self {
        Self::start_as("127.0.0.1:0".parse().unwrap(), UpdateOrders::Off, None, job, false)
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
        dial_at(self.address, &self.certificate, rustls::DEFAULT_VERSIONS).await
      }

      async fn events(&self, token: Option<String>, count: usize) -> Vec<Event> {
        let host = mako_config::Host::new("box", &self.address.to_string(), SourceType::Agent).unwrap();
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
      loop {
        match timeout(PATIENCE, socket.next()).await.unwrap()?.unwrap() {
          Message::Close(_) => return None,
          Message::Ping(_) => {}
          message => return Some(serde_json::from_str(message.to_text().unwrap()).unwrap()),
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

    /// The next message about a look or the change log.
    async fn hear_docs(socket: &mut Client) -> Response {
      loop {
        let response = hear(socket).await.unwrap();
        if !matches!(response, Response::History { .. } | Response::Snapshot { .. }) {
          return response;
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
      tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect("mako-agent".try_into().unwrap(), stream)
        .await
        .unwrap()
    }

    async fn say(socket: &mut Client, text: &str) {
      socket.send(Message::text(text)).await.unwrap();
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

        /// Asks an agent with nothing in between.
        pub async fn to(agent: &Agent, name: &str) -> Self {
          let mut petition = Self::new(agent.dial().await, &agent.certificate, name).await;
          let waits = Asking::Waits {
            seconds: 600,
          };
          assert_eq!(hear_asking(&mut petition.socket).await, waits);
          petition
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

      fn target(address: SocketAddr) -> mako_model::Target {
        mako_model::Target::new("box", &address.to_string(), mako_model::SourceType::Agent)
      }

      async fn tell(socket: &mut Client, request: &Request) {
        say(socket, &serde_json::to_string(request).unwrap()).await;
      }

      mod watcher {
        use std::collections::BTreeSet;

        use mako_model::{
          Alert, ChangeResult, Condition, Contact, Destination, Edit, EditRefusal, Fate, HostSource, Instruction, Item,
          ItemEdit, ItemId, Joiner, Outside, Piece, Rule, RuleHosts, Saved, Secret, Service, Setup, ShownItem, Trouble,
          Unusable, WatchedHost, WatcherReport, Watching,
        };
        use mako_stand_in::leaks::{self, Place};
        use mako_updater::Updater;
        use mako_watcher::{Now, Running, StateFile, Storage, Watcher};
        use pretty_assertions::assert_eq;
        use serde_json::json;

        use super::*;

        const LOOK: Protected = Protected::Watcher {
          follows: false,
          protocol: WATCHER_PROTOCOL,
        };
        const FOLLOW: Protected = Protected::Watcher {
          follows: true,
          protocol: WATCHER_PROTOCOL,
        };

        /// How the first host is.
        fn contact(report: &WatcherReport) -> Contact {
          let WatcherReport::Watching(watching) = report else {
            panic!("{report:?}");
          };
          watching.hosts[0].health.contact
        }

        /// A folder with this in its `watcher.json`.
        fn file(setup: &Setup, alerts: &[Alert]) -> tempfile::TempDir {
          let folder = tempfile::tempdir().unwrap();
          let contents = json!({ "alerts": alerts, "format": 1, "id": "0".repeat(32), "setup": setup });
          StateFile::new(folder.path())
            .write(contents.to_string().as_bytes())
            .unwrap();
          folder
        }

        /// The next whole report, and how many readings came before it.
        async fn hear_report(socket: &mut Client, joiner: &mut Joiner) -> (WatcherReport, usize) {
          let mut readings = 0;
          loop {
            match hear(socket).await.unwrap() {
              Response::Watcher {
                piece,
              } => {
                if let Some(report) = joiner.add(piece) {
                  return (report.unwrap(), readings);
                }
              }
              Response::Snapshot {
                ..
              } => readings += 1,
              _ => {}
            }
          }
        }

        fn id(number: usize) -> ItemId {
          format!("{number:016x}").try_into().unwrap()
        }

        /// What a watcher with this file says. It calls nobody.
        fn report(setup: &Setup, alerts: &[Alert]) -> WatcherReport {
          let folder = file(setup, alerts);
          let watcher = Watcher::open(StateFile::new(folder.path()), Now::default()).unwrap();
          watcher.report_on(Now::default(), Default::default())
        }

        fn told(report: WatcherReport) -> (watch::Sender<Arc<WatcherReport>>, Agent) {
          let reports = watch::Sender::new(Arc::new(report));
          let agent = Agent::start_with_job(Job::Told(reports.clone()));
          (reports, agent)
        }

        fn updater() -> Updater {
          Updater::custom("http://127.0.0.1:9", "", "nowhere")
        }

        /// One change with an ID of its own.
        fn change(instruction: Instruction) -> Protected {
          Protected::Change {
            change: mako_model::Bytes::random().unwrap(),
            instruction,
            protocol: WATCHER_PROTOCOL,
          }
        }

        fn rule(name: &str) -> Rule {
          Rule::new(name, Condition::AppTrouble, RuleHosts::Every, Vec::new(), None)
        }

        /// The setup in the file, as the next start of the agent finds it. It opens a copy, since `Watcher::open` deletes
        /// what a watcher that runs is about to save.
        fn saved(folder: &tempfile::TempDir) -> Setup {
          let copy = tempfile::tempdir().unwrap();
          let name = "watcher.json";
          std::fs::copy(folder.path().join(name), copy.path().join(name)).unwrap();
          let watcher = Watcher::open(StateFile::new(copy.path()), Now::default()).unwrap();
          watcher.setup().clone()
        }

        /// One change of each kind to a setup with an item 1 in each list, and what is left of it afterwards.
        fn each_change() -> Vec<Instruction> {
          let host = |name| WatchedHost::new(name, "127.0.0.1:9", HostSource::Agent);
          let place = |name| {
            let service = Service::Webhook {
              address: Some(Secret::new("http://127.0.0.1:9/")),
              header: None,
            };
            Destination::new(name, service)
          };
          let outside = |port| Outside {
            address: Secret::new(format!("http://127.0.0.1:{port}/")),
          };
          fn edits<T>(id: ItemId, value: T, wrap: fn(ItemEdit<T>) -> Edit) -> [Instruction; 2] {
            let replace = ItemEdit::Replace {
              id,
              value,
              version: 1,
            };
            let remove = ItemEdit::Remove {
              id,
              rules: Vec::new(),
              version: 2,
            };
            [replace, remove].map(|edit| Instruction::Edit(wrap(edit)))
          }
          let mut all = vec![
            Instruction::Edit(Edit::Host(ItemEdit::Add(host("new")))),
            Instruction::Edit(Edit::Destination(ItemEdit::Add(place("new")))),
            Instruction::Edit(Edit::Rule(ItemEdit::Add(rule("new")))),
          ];
          all.extend(edits(id(1), host("other"), Edit::Host));
          all.extend(edits(id(2), place("other"), Edit::Destination));
          all.extend(edits(id(3), rule("other"), Edit::Rule));
          all.extend(edits(id(4), outside(8), Edit::Outside));
          all.extend([
            Instruction::Edit(Edit::Outside(ItemEdit::Add(outside(9)))),
            Instruction::DismissLost(id(2)),
            Instruction::DismissOldPlace(id(9)),
          ]);
          all
        }

        fn small_setup() -> Setup {
          let service = Service::Webhook {
            address: Some(Secret::new("http://127.0.0.1:9/")),
            header: None,
          };
          let host = WatchedHost::new("one", "127.0.0.1:9", HostSource::Agent);
          let outside = Outside {
            address: Secret::new("http://127.0.0.1:9/"),
          };
          Setup {
            destinations: vec![Item::new(id(2), Destination::new("one", service))],
            hosts: vec![Item::new(id(1), host)],
            outside: Some(Item::new(id(4), outside)),
            rules: vec![Item::new(id(3), rule("one"))],
          }
        }

        #[tokio::test]
        async fn it_takes_each_change_from_an_approved_mako_only() {
          let folder = file(&small_setup(), &[]);
          let running = Running::start(StateFile::new(folder.path()), updater()).unwrap();
          let agent = Agent::start_with_job(Job::On(running.handle()));
          let (mut stranger, _) = prove_to(&agent, &Key::random().unwrap(), false).await;
          for instruction in each_change() {
            let outcome = ask(&mut stranger, change(instruction), 1).await;
            assert_eq!(outcome, Outcome::Refused(Refused::NotApproved));
          }
          assert_eq!(saved(&folder), small_setup());
          let (mut other, _) = prove_to(&agent, &approve(&agent).0, false).await;
          assert_eq!(ask(&mut other, FOLLOW, 1).await, Outcome::Done);
          let (mut mako, _) = prove_to(&agent, &approve(&agent).0, false).await;
          for instruction in each_change() {
            let is_edit = matches!(instruction, Instruction::Edit(_));
            let before = saved(&folder);
            let outcome = ask(&mut mako, change(instruction), 1).await;
            assert!(
              matches!(
                outcome,
                Outcome::Changed {
                  result: ChangeResult::Saved(_)
                }
              ),
              "{outcome:?}"
            );
            // It is on the disk when the answer comes.
            assert_eq!(saved(&folder) != before, is_edit);
          }
          let after = saved(&folder);
          assert_eq!(
            (after.hosts.len(), after.destinations.len(), after.rules.len()),
            (1, 1, 1)
          );
          assert_eq!(after.rules[0].value().name(), "new");
          let mut joiner = Joiner::default();
          loop {
            let (report, _) = hear_report(&mut other, &mut joiner).await;
            if matches!(report, WatcherReport::Watching(watching) if watching.setup == after.shown()) {
              break;
            }
          }
          running.stop().await;
        }

        #[tokio::test]
        async fn it_takes_no_change_when_the_watcher_does_not_run() {
          let folder = file(&small_setup(), &[]);
          let damaged = tempfile::tempdir().unwrap();
          StateFile::new(damaged.path()).write(b"{").unwrap();
          let running = Running::start(StateFile::new(damaged.path()), updater()).unwrap();
          for job in [
            Job::NoFolder,
            Job::Off(StateFile::new(folder.path())),
            Job::On(running.handle()),
          ] {
            let agent = Agent::start_with_job(job);
            let (mut socket, _) = prove_to(&agent, &approve(&agent).0, false).await;
            for instruction in each_change() {
              let outcome = ask(&mut socket, change(instruction), 1).await;
              let expected = Outcome::Changed {
                result: ChangeResult::NotRunning,
              };
              assert_eq!(outcome, expected);
            }
          }
          assert_eq!(saved(&folder), small_setup());
        }

        #[tokio::test]
        async fn it_takes_a_long_message_from_an_approved_mako_only() {
          let folder = file(&small_setup(), &[]);
          let running = Running::start(StateFile::new(folder.path()), updater()).unwrap();
          let agent = Agent::start_with_job(Job::On(running.handle()));
          let long = |length: usize| change(Instruction::Edit(Edit::Rule(ItemEdit::Add(rule(&"x".repeat(length))))));
          let (mut mako, _) = prove_to(&agent, &approve(&agent).0, true).await;
          // The watcher reads it, and finds the name too long.
          let outcome = ask(&mut mako, long(64 * 1024 - 200), 1).await;
          assert!(
            matches!(
              outcome,
              Outcome::Changed {
                result: ChangeResult::Refused(EditRefusal::Check(_))
              }
            ),
            "{outcome:?}"
          );
          let (stranger, _) = prove_to(&agent, &Key::random().unwrap(), false).await;
          let (second, _) = prove_to(&agent, &approve(&agent).0, false).await;
          for (mut socket, length) in [(stranger, 5000), (second, 70 * 1024)] {
            let request = Request::Protected {
              request: long(length),
              ticket: 1,
            };
            // The agent may end the connection before all of it is out.
            let _ = socket
              .send(Message::text(serde_json::to_string(&request).unwrap()))
              .await;
            // The connection ends, with a goodbye or without one.
            while let Ok(Some(Ok(message))) = timeout(PATIENCE, socket.next()).await {
              assert!(!message.is_text(), "{message}");
            }
          }
          hear_snapshot(&mut mako).await;
          running.stop().await;
        }

        #[tokio::test]
        async fn it_repeats_no_secret_of_a_change() {
          // This one calls nobody, since the watcher refuses each change.
          let folder = file(&small_setup(), &[]);
          let running = Running::start(StateFile::new(folder.path()), updater()).unwrap();
          let agent = Agent::start_with_job(Job::On(running.handle()));
          let (mut mako, _) = prove_to(&agent, &approve(&agent).0, false).await;
          let marked = leaks::setup();
          let mut requests = Vec::new();
          let protected = |instruction: serde_json::Value| {
            json!({
              "type": "protected",
              "request": {
                "type": "change",
                "change": "0".repeat(32),
                "instruction": { "edit": instruction },
                "protocol": 1,
              },
              "ticket": 1,
            })
          };
          for destination in &marked.destinations {
            // The name is taken, the item is gone, somebody changed it, and it cannot be read at all.
            let taken = Destination::new("one", destination.value().service().clone());
            requests.push(json!({ "destination": { "add": taken } }));
            for (id, version) in [(id(99), 1), (id(2), 7)] {
              let edit = json!({ "id": id, "value": taken, "version": version });
              requests.push(json!({ "destination": { "replace": edit } }));
            }
            requests.push(json!({ "destination": { "replace": { "value": taken } } }));
          }
          let outside = marked.outside.as_ref().unwrap().value();
          requests.push(json!({ "outside": { "add": outside } }));
          requests.push(json!({ "outside": outside }));
          for host in &marked.hosts {
            let host = WatchedHost::new("one", host.value().address(), host.value().source().clone());
            requests.push(json!({ "host": { "add": host } }));
            requests.push(json!({ "host": { "add": [host] } }));
          }
          for request in requests {
            say(&mut mako, &protected(request).to_string()).await;
            let answer: serde_json::Value = hear(&mut mako).await.unwrap();
            let kind = answer["outcome"]["type"].as_str().unwrap();
            assert!(["changed", "refused"].contains(&kind), "{answer}");
            assert!(answer["outcome"]["result"]["saved"].is_null(), "{answer}");
            assert_eq!(leaks::find(answer.to_string().as_bytes()), BTreeSet::new());
          }
          assert_eq!(saved(&folder), small_setup());
          running.stop().await;
        }

        #[tokio::test]
        async fn it_knows_what_became_of_a_change_whose_answer_got_lost() {
          for restarts in [false, true] {
            let folder = file(&small_setup(), &[]);
            let start = || Running::start(StateFile::new(folder.path()), updater()).unwrap();
            let mut running = start();
            let mut agent = Agent::start_with_job(Job::On(running.handle()));
            let mut key = approve(&agent).0;
            let instruction = Instruction::Edit(Edit::Rule(ItemEdit::Add(rule("new"))));
            let request = change(instruction);
            let Protected::Change {
              change, ..
            } = &request
            else {
              unreachable!("it is a change");
            };
            let question = Protected::AskChange {
              change: *change,
              protocol: WATCHER_PROTOCOL,
            };
            // The connection breaks before the change arrives, and then between the save and the answer.
            for arrives in [false, true] {
              let (mut socket, _) = prove_to(&agent, &key, false).await;
              if arrives {
                let request = Request::Protected {
                  request: request.clone(),
                  ticket: 1,
                };
                tell(&mut socket, &request).await;
                while saved(&folder).rules.len() < 2 {
                  tokio::time::sleep(Duration::from_millis(5)).await;
                }
              }
              drop(socket);
              if restarts {
                running.stop().await;
                running = start();
                agent = Agent::start_with_job(Job::On(running.handle()));
                key = approve(&agent).0;
              }
              let (mut stranger, _) = prove_to(&agent, &Key::random().unwrap(), false).await;
              let refused = Outcome::Refused(Refused::NotApproved);
              assert_eq!(ask(&mut stranger, question.clone(), 1).await, refused);
              let (mut socket, _) = prove_to(&agent, &key, false).await;
              let fate = ask(&mut socket, question.clone(), 1).await;
              if arrives {
                let Outcome::Fate {
                  fate:
                    Fate::Saved {
                      has_moved_on: false,
                      saved: known,
                    },
                } = fate
                else {
                  panic!("{fate:?}");
                };
                let expected = Outcome::Changed {
                  result: ChangeResult::Saved(known),
                };
                assert_eq!(ask(&mut socket, request.clone(), 2).await, expected);
                assert_eq!(saved(&folder).rules.len(), 2);
              } else {
                let expected = Outcome::Fate {
                  fate: Fate::NotKnown {
                    changes: 0,
                  },
                };
                assert_eq!(fate, expected);
              }
            }
            running.stop().await;
          }
        }

        #[tokio::test]
        async fn it_loses_no_change_of_two_makos() {
          let mut setup = small_setup();
          setup.rules.push(Item::new(id(5), rule("two")));
          let folder = file(&setup, &[]);
          let running = Running::start(StateFile::new(folder.path()), updater()).unwrap();
          let agent = Agent::start_with_job(Job::On(running.handle()));
          let (mut one, _) = prove_to(&agent, &approve(&agent).0, false).await;
          let (mut two, _) = prove_to(&agent, &approve(&agent).0, false).await;
          let replace = |number, name: &str, version| {
            change(Instruction::Edit(Edit::Rule(ItemEdit::Replace {
              id: id(number),
              value: rule(name),
              version,
            })))
          };
          // Both change the same rule.
          let (first, second) = tokio::join!(
            ask(&mut one, replace(3, "by one", 1), 1),
            ask(&mut two, replace(3, "by two", 1), 2)
          );
          let now = saved(&folder).rules[0].clone();
          let refused = Outcome::Changed {
            result: ChangeResult::Refused(EditRefusal::Moved(Some(ShownItem::Rule(now.clone())))),
          };
          let done = Outcome::Changed {
            result: ChangeResult::Saved(Saved {
              item: id(3),
              version: Some(2),
            }),
          };
          let (winner, loser) = if now.value().name() == "by one" {
            (first, second)
          } else {
            (second, first)
          };
          assert_eq!((winner, loser), (done, refused));
          // Both change a rule of their own.
          tokio::join!(
            ask(&mut one, replace(3, "three", 2), 3),
            ask(&mut two, replace(5, "five", 1), 4)
          );
          running.stop().await;
          let names: Vec<_> = saved(&folder)
            .rules
            .iter()
            .map(|rule| rule.value().name().clone())
            .collect();
          assert_eq!(names, ["three", "five"]);
        }

        #[tokio::test]
        async fn it_answers_each_other_version_with_its_own() {
          let (_, agent) = told(report(&leaks::setup(), &[]));
          let (key, _) = approve(&agent);
          let (mut socket, _) = prove_to(&agent, &key, false).await;
          let newer = json!({ "type": "watcher", "follows": false, "protocol": 2, "moon": "full" });
          let older = json!({ "type": "watcher", "follows": false, "protocol": 0 });
          let condition = json!({ "tide": { "limit": 3 } });
          let rule = json!({ "name": "Tide", "condition": condition, "hosts": "every", "destinations": [] });
          let instruction = json!({ "edit": { "rule": { "add": rule } } });
          let change = |protocol: u32| {
            json!({
              "type": "change",
              "change": "0".repeat(32),
              "instruction": instruction,
              "protocol": protocol,
            })
          };
          let other = Outcome::OtherWatcherProtocol {
            protocol: 1,
          };
          let unknown = Outcome::Refused(Refused::UnknownRequest);
          for (request, expected) in [
            (newer, &other),
            (older, &other),
            (change(2), &other),
            // It says that both speak the same, and they do not.
            (change(1), &unknown),
            (json!({ "type": "tide" }), &unknown),
          ] {
            let request = json!({ "type": "protected", "request": request, "ticket": 5 });
            say(&mut socket, &request.to_string()).await;
            let answer: Response = hear(&mut socket).await.unwrap();
            assert!(
              matches!(&answer, Response::Outcome { outcome, ticket: 5 } if outcome == expected),
              "{request}: {answer:?}"
            );
          }
        }

        #[tokio::test]
        async fn it_lets_a_second_request_take_the_place_of_the_first() {
          let (reports, agent) = told(WatcherReport::NoFolder);
          let (key, _) = approve(&agent);
          let (mut socket, _) = prove_to(&agent, &key, true).await;
          let mut joiner = Joiner::default();
          for (request, ticket) in [(FOLLOW, 1), (FOLLOW, 2), (LOOK, 3)] {
            assert_eq!(ask(&mut socket, request, ticket).await, Outcome::Done);
            assert_eq!(hear_report(&mut socket, &mut joiner).await.0, WatcherReport::NoFolder);
            if ticket == 2 {
              // One report comes for each change, and not one for each request.
              for report in [WatcherReport::Stopped, WatcherReport::NoFolder] {
                reports.send_replace(Arc::new(report.clone()));
                assert_eq!(hear_report(&mut socket, &mut joiner).await.0, report);
              }
            }
          }
          reports.send_replace(Arc::new(WatcherReport::Stopped));
          // A report would come within a second, and so does each reading.
          let mut readings = 0;
          while readings < 4 {
            match hear(&mut socket).await.unwrap() {
              Response::Snapshot {
                ..
              } => readings += 1,
              Response::Watcher {
                piece,
              } => panic!("{piece:?}"),
              _ => {}
            }
          }
        }

        #[tokio::test]
        async fn it_says_nothing_to_others_whether_the_job_is_on() {
          let folder = file(&leaks::setup(), &[]);
          let empty = tempfile::tempdir().unwrap();
          let (_, on) = told(report(&leaks::setup(), &[]));
          let mut said = Vec::new();
          for agent in [
            on,
            Agent::start_with_job(Job::NoFolder),
            Agent::start_with_job(Job::Off(StateFile::new(folder.path()))),
            Agent::start_with_job(Job::Off(StateFile::new(empty.path()))),
          ] {
            // Nothing in the greeting or in the stats tells it either.
            let mut socket = agent.dial().await;
            say(&mut socket, r#"{"type":"hello"}"#).await;
            let mut welcome: serde_json::Value = hear(&mut socket).await.unwrap();
            welcome["now"] = json!(0);
            say(&mut socket, r#"{"type":"stream","since":null,"updates":true}"#).await;
            let mut kinds = BTreeSet::new();
            let reading = loop {
              let message: serde_json::Value = hear(&mut socket).await.unwrap();
              kinds.insert(message["type"].to_string());
              if message["type"] == "snapshot" {
                break message;
              }
            };
            let fields: Vec<_> = reading["snapshot"].as_object().unwrap().keys().cloned().collect();
            let before = ask(&mut socket, LOOK, 1).await;
            let (mut stranger, _) = prove_to(&agent, &Key::random().unwrap(), false).await;
            let after = ask(&mut stranger, FOLLOW, 1).await;
            assert_eq!(before, Outcome::Refused(Refused::NoProof));
            assert_eq!(after, Outcome::Refused(Refused::NotApproved));
            said.push((welcome, kinds, fields));
          }
          assert!(said.iter().all(|one| *one == said[0]), "{said:#?}");
        }

        #[tokio::test]
        async fn it_says_why_there_is_nothing_to_show() {
          let folder = file(&leaks::setup(), &[]);
          let empty = tempfile::tempdir().unwrap();
          let damaged = tempfile::tempdir().unwrap();
          StateFile::new(damaged.path()).write(b"{").unwrap();
          let running = Running::start(StateFile::new(damaged.path()), updater()).unwrap();
          let off = |folder: &tempfile::TempDir| Job::Off(StateFile::new(folder.path()));
          for (job, expected) in [
            (Job::NoFolder, WatcherReport::NoFolder),
            (
              off(&folder),
              WatcherReport::Off {
                has_setup: true,
              },
            ),
            (
              off(&empty),
              WatcherReport::Off {
                has_setup: false,
              },
            ),
            (Job::On(running.handle()), WatcherReport::CannotRead(Unusable::Damaged)),
          ] {
            let agent = Agent::start_with_job(job);
            let (key, _) = approve(&agent);
            let (mut socket, _) = prove_to(&agent, &key, false).await;
            for protected in [LOOK, FOLLOW] {
              assert_eq!(ask(&mut socket, protected, 1).await, Outcome::Done);
              assert_eq!(hear_report(&mut socket, &mut Joiner::default()).await.0, expected);
            }
          }
        }

        #[tokio::test]
        async fn it_shows_an_approved_mako_the_setup_without_its_secrets() {
          let (_, agent) = told(report(&leaks::setup(), &[]));
          let (key, _) = approve(&agent);
          let (mut socket, _) = prove_to(&agent, &key, false).await;
          assert_eq!(ask(&mut socket, LOOK, 1).await, Outcome::Done);
          let (report, _) = hear_report(&mut socket, &mut Joiner::default()).await;
          let WatcherReport::Watching(watching) = &report else {
            panic!("{report:?}");
          };
          assert_eq!(watching.setup, leaks::setup().shown());
          assert_eq!((watching.hosts.len(), watching.destinations.len()), (3, 4));
          let shown = leaks::find(&serde_json::to_vec(&report).unwrap());
          // The address of a host as it is, and of the others the host alone.
          let may_show = BTreeSet::from([
            Place::AgentAddress,
            Place::KeyOwner,
            Place::OutsideAddress,
            Place::SentryAddress,
            Place::SshAddress,
            Place::SshUser,
            Place::TrueNasAddress,
            Place::WebhookAddress,
          ]);
          assert!(shown.is_subset(&may_show), "{shown:?}");
        }

        #[tokio::test]
        async fn it_gives_the_newest_state_and_goes_on_with_the_stats() {
          let watching = |now| {
            let WatcherReport::Watching(mut watching) = report(&leaks::setup(), &[]) else {
              unreachable!("it runs");
            };
            watching.now = now;
            WatcherReport::Watching(watching)
          };
          let (last, (reports, agent)) = (watching(300), told(watching(0)));
          let (key, _) = approve(&agent);
          let (mut socket, _) = prove_to(&agent, &key, true).await;
          assert_eq!(ask(&mut socket, FOLLOW, 1).await, Outcome::Done);
          let changes = tokio::spawn(async move {
            for now in 1..=300 {
              reports.send_replace(Arc::new(watching(now)));
              tokio::time::sleep(Duration::from_millis(10)).await;
            }
          });
          let (mut count, mut readings) = (0, 0);
          let mut joiner = Joiner::default();
          loop {
            let (report, before) = hear_report(&mut socket, &mut joiner).await;
            count += 1;
            readings += before;
            if report == last {
              break;
            }
          }
          changes.await.unwrap();
          assert!((3..=12).contains(&count), "{count} reports");
          assert!(readings >= 2, "{readings} readings");
        }

        #[tokio::test]
        async fn it_sends_a_large_setup_whole() {
          let mut setup = leaks::setup();
          let service = setup.destinations[0].value().service().clone();
          setup.hosts = (1000..1200)
            .map(|number| {
              let host = WatchedHost::new(&format!("host-{number}"), "192.0.2.1", HostSource::Agent);
              Item::new(id(number), host)
            })
            .collect();
          setup.rules = (2000..2100)
            .map(|number| {
              let name = format!("rule-{number}");
              let rule = Rule::new(&name, Condition::AppTrouble, RuleHosts::Every, Vec::new(), None);
              Item::new(id(number), rule)
            })
            .collect();
          setup.destinations = (3000..3020)
            .map(|number| {
              let destination = Destination::new(&format!("place-{number}"), service.clone());
              Item::new(id(number), destination)
            })
            .collect();
          let alerts: Vec<_> = (0..5000)
            .map(|number| Alert {
              host: id(1000 + number % 200),
              host_name: "häuschen".into(),
              id: format!("{number:032x}").try_into().unwrap(),
              rule: id(2000 + number / 200),
              rule_name: "rule".into(),
              started: number as i64,
              trouble: Trouble::AppCrashed {
                app: "größe".into(),
              },
            })
            .collect();
          let (_, agent) = told(report(&setup, &alerts));
          let (key, _) = approve(&agent);
          let (mut socket, _) = prove_to(&agent, &key, true).await;
          assert_eq!(ask(&mut socket, FOLLOW, 1).await, Outcome::Done);
          let (report, _) = hear_report(&mut socket, &mut Joiner::default()).await;
          let WatcherReport::Watching(watching) = report else {
            panic!("{report:?}");
          };
          assert_eq!(watching.setup, setup.shown());
          assert_eq!((watching.hosts.len(), watching.all_alerts), (200, 5000));
          let started: Vec<_> = watching.alerts.iter().map(|alert| alert.started).collect();
          assert_eq!(started, (4000..5000).rev().collect::<Vec<_>>());
        }

        #[tokio::test]
        async fn it_stops_in_the_middle_of_a_report_when_the_approval_goes() {
          let WatcherReport::Watching(mut watching) = report(&leaks::setup(), &[]) else {
            unreachable!("it runs");
          };
          // Far more than the system keeps for a reader that does not read.
          watching.alerts = (0..Watching::ALERTS as i64)
            .map(|number| Alert {
              host: id(1),
              host_name: "x".repeat(14_000),
              id: "0".repeat(32).try_into().unwrap(),
              rule: id(1),
              rule_name: String::new(),
              started: number,
              trouble: Trouble::AppCrashed {
                app: String::new(),
              },
            })
            .collect();
          let whole = Piece::cut(1, &WatcherReport::Watching(watching.clone())).count();
          let (reports, agent) = told(WatcherReport::Watching(watching));
          let (key, approval) = approve(&agent);
          let (mut slow, _) = prove_to(&agent, &key, false).await;
          let (mut other, _) = prove_to(&agent, &approve(&agent).0, false).await;
          let request = Request::Protected {
            request: FOLLOW,
            ticket: 1,
          };
          tell(&mut slow, &request).await;
          // It reads nothing, and the agent cannot send more. That holds up no other Mako.
          assert_eq!(ask(&mut other, FOLLOW, 1).await, Outcome::Done);
          hear_report(&mut other, &mut Joiner::default()).await;
          agent.approvals.take_back(approval).unwrap();
          reports.send_replace(Arc::new(WatcherReport::Stopped));
          assert_eq!(
            hear_report(&mut other, &mut Joiner::default()).await.0,
            WatcherReport::Stopped
          );
          let mut pieces = 0;
          loop {
            match hear(&mut slow).await.unwrap() {
              Response::Approval(standing) => {
                assert_eq!(standing, Standing::NotApproved);
                break;
              }
              Response::Watcher {
                ..
              } => pieces += 1,
              _ => {}
            }
          }
          assert!(pieces < whole, "all {whole} pieces came");
          assert_eq!(ask(&mut slow, LOOK, 2).await, Outcome::Refused(Refused::NotApproved));
        }

        #[tokio::test]
        async fn it_tells_two_makos_of_what_happens_at_a_host() {
          let mut setup = Setup::default();
          let gone = TcpListener::bind("127.0.0.1:0").await.unwrap();
          let host = WatchedHost::new("box", &gone.local_addr().unwrap().to_string(), HostSource::Agent);
          setup.hosts = vec![Item::new(id(1), host)];
          let folder = file(&setup, &[]);
          let running = Running::start(StateFile::new(folder.path()), updater()).unwrap();
          let agent = Agent::start_with_job(Job::On(running.handle()));
          let mut makos = Vec::new();
          for _ in 0..2 {
            let (mut socket, _) = prove_to(&agent, &approve(&agent).0, false).await;
            assert_eq!(ask(&mut socket, FOLLOW, 1).await, Outcome::Done);
            let mut joiner = Joiner::default();
            let (first, _) = hear_report(&mut socket, &mut joiner).await;
            assert_eq!(contact(&first), Contact::Waiting);
            makos.push((socket, joiner));
          }
          // The host takes a connection and says nothing. Now it is gone.
          drop(gone);
          for (socket, joiner) in &mut makos {
            while contact(&hear_report(socket, joiner).await.0) != Contact::NoAnswer {}
          }
          running.stop().await;
        }
      }

      #[tokio::test]
      async fn it_answers_a_proof_before_the_history() {
        let agent = Agent::start();
        let (key, id) = approve(&agent);
        for second in 0..60 {
          let reading = Reading::default().with_at(second * 1000).with_cpu(Some(1.0));
          agent.samples.history.lock().unwrap().push(reading);
        }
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

      #[tokio::test]
      async fn it_approves_a_mako_that_a_person_confirms() {
        let agent = Agent::start();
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
      }

      /// The code of Mako itself is at the other end here.
      #[tokio::test]
      async fn it_approves_a_mako_and_tells_it_how_the_request_ended() {
        let agent = Agent::start();
        let (cancel, key) = (Cancel::default(), Key::random().unwrap());
        let ask = async || {
          let request = ApprovalRequest::start(&target(agent.address), &key, "desk", &cancel).await;
          let request = request.unwrap();
          let waiting = agent.requests.list().remove(0);
          assert_eq!((request.code, request.id), (waiting.code, waiting.id));
          assert_eq!(waiting.name, "desk");
          assert_eq!(request.certificate, mako_model::fingerprint(&agent.certificate));
          request
        };
        let request = ask().await;
        agent.requests.refuse(request.id).unwrap();
        assert_eq!(request.end(&cancel).await, RequestEnd::Refused);
        let request = ask().await;
        agent.requests.confirm(request.id).unwrap();
        assert_eq!(agent.approvals.approved(key.public()), Some(request.id));
        assert_eq!(request.end(&cancel).await, RequestEnd::Confirmed);
        let request = ask().await;
        cancel.cancel();
        assert_eq!(request.end(&cancel).await, RequestEnd::Cancelled);
        let gone = async {
          while !agent.requests.list().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
          }
        };
        timeout(PATIENCE, gone).await.unwrap();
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
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let source = Source::new(target(agent.address))
          .with_approval(Some(known))
          .with_key(AskKey::new(move || Ok(seed.parse().unwrap())));
        tokio::spawn(source.run(sender));
        let mut protected = None;
        let mut hear = async || loop {
          match timeout(PATIENCE, events.recv()).await.unwrap().unwrap() {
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
        let agent = Agent::start();
        let (mut socket, offer) = greet(agent.dial().await).await;
        assert_eq!(offer, Some(Offer::Offered));
        let ended = timeout(2 * PATIENCE, socket.next()).await.unwrap();
        assert!(!matches!(ended, Some(Ok(Message::Text(_)))));
      }

      #[tokio::test]
      async fn it_forgets_a_mako_that_leaves_or_vanishes() {
        let agent = Agent::start();
        let left = Petition::to(&agent, "left").await;
        // This one reads nothing any more, so it answers no sign of life.
        let _silent = Petition::to(&agent, "silent").await;
        drop(left);
        let forget = async |count: usize| {
          while agent.requests.list().len() > count {
            tokio::time::sleep(Duration::from_millis(20)).await;
          }
        };
        timeout(PATIENCE, forget(1)).await.unwrap();
        assert_eq!(agent.requests.list()[0].name, "silent");
        timeout(Duration::from_secs(30), forget(0)).await.unwrap();
      }

      /// A stranger at one address of this computer does all it can to hold every place, and a Mako comes from another.
      #[tokio::test(flavor = "multi_thread")]
      async fn it_has_room_for_a_mako_while_a_stranger_holds_every_connection() {
        let agent = Agent::start_at("[::]:0".parse().unwrap(), UpdateOrders::Off, None, true);
        let port = agent.address.port();
        let stranger = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let own = SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port));
        let certificate = agent.certificate.clone();
        let streams = async |address| {
          let mut socket = dial_at(address, &certificate, rustls::DEFAULT_VERSIONS).await;
          say(&mut socket, r#"{"type":"hello"}"#).await;
          say(&mut socket, r#"{"type":"stream","since":null}"#).await;
          socket
        };
        let mut held = Vec::new();
        for _ in 0..crate::room::LIMIT {
          held.push(streams(stranger).await);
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
                  let greets = tokio::spawn({
                    let certificate = certificate.clone();
                    async move {
                      let mut socket = dial_at(stranger, &certificate, rustls::DEFAULT_VERSIONS).await;
                      say(&mut socket, r#"{"type":"hello"}"#).await;
                      say(&mut socket, r#"{"type":"stream","since":null}"#).await;
                      std::future::pending::<()>().await;
                    }
                  });
                  // The agent drops it, and then this task ends with an error.
                  drop(greets);
                }
              }
              open.push_back(stream);
              if open.len() > 100 {
                open.pop_front();
              }
              tokio::time::sleep(Duration::from_millis(2)).await;
            }
          }
        });
        let mut stats = streams(own).await;
        hear_snapshot(&mut stats).await;
        let socket = dial_at(own, &certificate, rustls::DEFAULT_VERSIONS).await;
        let mut mako = Petition::new(socket, &certificate, "desk").await;
        assert!(matches!(hear_asking(&mut mako.socket).await, Asking::Waits { .. }));
        // A third one has room too.
        let mut next = streams(own).await;
        for _ in 0..5 {
          let snapshot = timeout(Duration::from_secs(5), hear_snapshot(&mut stats));
          snapshot.await.unwrap();
        }
        hear_snapshot(&mut next).await;
        assert!(!attacks.is_finished());
        assert_eq!(agent.requests.list().len(), 1);
        assert_eq!(agent.requests.confirm(mako.id), Ok(None));
        let confirmed = Asking::Ended(Ending::Confirmed);
        assert_eq!(hear_asking(&mut mako.socket).await, confirmed);
        attacks.abort();
      }

      #[tokio::test]
      async fn it_keeps_a_request_that_waits_among_a_thousand_others() {
        let agent = Agent::start();
        let mut mako = Petition::to(&agent, "desk").await;
        // It answers each sign of life for as long as this takes.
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
        let between = Petition::to(&agent, "desk").await;
        let answer = async |socket: &mut Stream, response: Response| socket.send(message(&response)).await.unwrap();
        drop(hear);
        let welcome = Response::Welcome {
          approval: Some(Offer::Offered),
          interval_ms: 1000,
          looks: None,
          now: 0,
          orders: None,
          version: String::new(),
        };
        answer(&mut victim, welcome).await;
        victim.next().await.unwrap().unwrap();
        let random = mako_model::Bytes::random().unwrap();
        let number = Asking::Answered {
          id: between.id,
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
        assert_eq!(list[0].code, between.code);
        assert_ne!(list[0].code, mako.code);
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
          let approved = timeout(PATIENCE, async {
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

    /// A host with this version of one program.
    fn host(version: &str) -> Inventory {
      let package = Package::new("nginx", Some(version.into()), Some(true));
      Inventory::default().with_software(vec![mako_model::Source::new("apt", Part::Read(vec![package]))])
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
          } = hear_docs(socket).await
          {
            return (entries, is_last);
          }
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
      async fn it_says_why_a_look_failed_after_the_last_good_one() {
        let mut agent = Agent::start();
        let looks = agent.looks.as_mut().unwrap();
        looks.look(1000, "1");
        looks.latest.send_modify(|latest| latest.failure = Some("no".into()));
        let (mut socket, _) = agent.connect_for_docs().await;
        assert!(matches!(hear_docs(&mut socket).await, Response::Look { .. }));
        assert!(matches!(hear_docs(&mut socket).await, Response::LookFailed { reason } if reason == "no"));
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
      async fn it_reaches_a_source_that_wants_looks() {
        let mut agent = Agent::start();
        agent.looks.as_mut().unwrap().look(1000, "1");
        let target = mako_model::Target::new("box", &agent.address.to_string(), SourceType::Agent);
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let task = tokio::spawn(Source::new(target).with_looks(Schedule::after(None)).run(sender));
        let mut ask = None;
        let entries = loop {
          match timeout(PATIENCE, receiver.recv()).await.unwrap().unwrap() {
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
        fn new() -> Self {
          let (folder, key) = (tempfile::tempdir().unwrap(), Key::random().unwrap());
          Self {
            monitor: open(&folder, &key),
            folder,
            key,
          }
        }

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
          self.until_so(&format!("never {approval:?}"), |state| {
            state.approval().as_ref() == Some(approval)
          });
        }

        fn until_so(&self, what: &str, is_so: impl Fn(&HostState) -> bool) {
          let end = std::time::Instant::now() + PATIENCE;
          while !is_so(&self.state()) {
            assert!(std::time::Instant::now() < end, "{what}: {:?}", self.state().status());
            std::thread::sleep(Duration::from_millis(10));
          }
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
          mako.until_so("no offer", |state| state.offering() == Offering::Offered);
          assert!(mako.monitor.ask_approval("box", false));
        }
        let ids = makos.each_ref().map(|mako| {
          mako.until_so("no code", |_| matches!(mako.step(), PetitionStep::Code { .. }));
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
          mako.until_so("not confirmed", |_| {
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
        first.until_so("no stats", HostState::is_online);
        assert_eq!(second.state().approval(), Some(Approval::Approved));
        assert!(second.state().is_online());

        let seen = SeenApproval::of(&second.state());
        second.monitor.remove_approved_host("box", &seen, true).unwrap();
        assert_eq!(second.monitor.telling()[0].id, second_id);
        let end = std::time::Instant::now() + PATIENCE;
        while !second.monitor.telling().is_empty() {
          assert!(std::time::Instant::now() < end);
          std::thread::sleep(Duration::from_millis(10));
        }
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
        other.until_so("no stats", |state| state.snapshot().is_some());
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
      async fn it_ends_a_request_for_approval_before_it_restarts() {
        let lab = Lab::start("99.9.9", Fault::None, true);
        let mut mako = approval::Petition::to(&lab.agent, "desk").await;
        let mut socket = lab.connect(0, UpdateState::Idle).await;
        say(&mut socket, ORDER).await;
        lab.releases.let_go();
        let ended = hear(&mut mako.socket).await.unwrap();
        assert!(matches!(
          ended,
          Response::Asking(mako_model::Asking::Ended(Ending::Restarting))
        ));
        assert!(hear::<Response>(&mut mako.socket).await.is_none());
        assert!(lab.agent.requests.confirm(mako.id).is_err());
        assert!(lab.agent.approvals.list().is_empty());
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
        let _next = Agent::start_at(address, UpdateOrders::Accepted, None, true);
        wait("not online again", &are_online);
        all(&AgentUpdate::None);
      }
    }

    /// The answers as Mako 26.12.2 reads them. Its snapshots and readings are those of 26.12.1.
    #[expect(dead_code, reason = "the tests read their shape alone")]
    mod second_release {
      use serde::Deserialize;

      use super::first_release::{Reading, Snapshot};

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
