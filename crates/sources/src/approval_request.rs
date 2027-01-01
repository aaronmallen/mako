//! Asks one agent to approve this Mako, over a connection that does nothing else.
//!
//! The order of the messages keeps the code safe. Mako first sends a hash that fixes all that it will say, then gets the
//! random number of the agent, and only then says it. Somebody in between who learned Mako's number sooner could look
//! for one of their own that makes both codes the same.

use std::time::Duration;

use futures_util::{SinkExt, Stream, StreamExt};
use mako_model::{
  ApprovalId, Asking, Code, Ending, Introduction, Key, Offer, Purpose, Request, Response, Secret, Target,
};
use tokio::{
  sync::watch,
  time::{Instant, timeout, timeout_at},
};
use tokio_tungstenite::tungstenite::{self, Message, protocol::WebSocketConfig};

use crate::{
  agent::{self, Socket},
  connect,
  tls::{Trust, Verifier},
};

/// The connection broke before the code was there.
const BROKEN: RequestEnd = RequestEnd::Broken {
  may_be_approved: false,
};
/// How long a message of an agent may be. A stranger could send more than this computer has room for.
const LARGEST: usize = 64 * 1024;
/// How long it may take until the code is there.
const PATIENCE: Duration = Duration::from_secs(15);
/// How many characters Mako takes over of a reason that the agent sends.
const REASON_LIMIT: usize = 200;
/// How long an agent may say nothing while the request waits. It sends a sign of life every eight seconds.
const SILENCE: Duration = Duration::from_secs(25);
/// How long Mako waits beyond the time of the request, since the agent may be saving an answer that came just before.
const SPARE: Duration = Duration::from_secs(5);
/// The longest time that a request waits, whatever the agent says.
const WAIT: Duration = Duration::from_secs(10 * 60);

/// A request that waits for a person at the host. Dropping it ends the connection, and the agent then takes the request
/// off its list.
pub struct ApprovalRequest {
  /// The fingerprint of the certificate that this very connection showed.
  pub certificate: String,
  pub code: Code,
  /// When the request runs out.
  pub deadline: Instant,
  /// The ID that the approval will have.
  pub id: ApprovalId,
  socket: Socket,
}

impl ApprovalRequest {
  /// Asks an agent, and works out the code once both sides have said all that goes into it.
  pub async fn start(host: &Target, key: &Key, name: &str, cancel: &Cancel) -> Result<Self, RequestEnd> {
    let mut is_reached = false;
    let asking = timeout(PATIENCE, ask(host, key, name, &mut is_reached));
    let result = tokio::select! {
      biased;
      () = cancel.wait() => return Err(RequestEnd::Cancelled),
      result = asking => result,
    };
    result.unwrap_or_else(|_| {
      Err(if is_reached {
        RequestEnd::NoAnswer
      } else {
        RequestEnd::NotReached("no answer".into())
      })
    })
  }

  /// Waits until the request ends.
  pub async fn end(self, cancel: &Cancel) -> RequestEnd {
    tokio::select! {
      biased;
      () = cancel.wait() => RequestEnd::Cancelled,
      ending = listen(self.socket, self.deadline + SPARE) => ending,
    }
  }
}

/// Leaves out the code, so that no log can hold it.
impl std::fmt::Debug for ApprovalRequest {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    write!(formatter, "ApprovalRequest({})", self.id)
  }
}

/// Ends something that runs for long, from another thread. Clones end the same one.
#[derive(Clone, Debug)]
pub struct Cancel(watch::Sender<bool>);

impl Cancel {
  pub fn cancel(&self) {
    self.0.send_replace(true);
  }

  pub fn is_cancelled(&self) -> bool {
    *self.0.borrow()
  }

  pub async fn wait(&self) {
    // This holds a sender, so the channel stays open.
    let _ = self.0.subscribe().wait_for(|is_cancelled| *is_cancelled).await;
  }
}

impl Default for Cancel {
  fn default() -> Self {
    Self(watch::Sender::new(false))
  }
}

/// How a request for approval ended.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RequestEnd {
  /// The connection broke.
  Broken {
    /// Whether the code was there already, so that somebody may have confirmed it.
    may_be_approved: bool,
  },
  Cancelled,
  /// The agent says that somebody at the host confirmed the code. Somebody in between can say that too, so only the
  /// person who compared the codes can tell whether it is so.
  Confirmed,
  /// The agent said something that makes no sense, or what answers is no agent.
  Malformed,
  /// Mako reached the agent, and it did not answer in time.
  NoAnswer,
  /// Mako could not connect, for this reason.
  NotReached(String),
  /// Somebody confirmed the code, but the agent could not save that, for this reason.
  NotSaved(String),
  /// The agent is too old for approval.
  OldAgent,
  RanOut,
  /// Somebody at the host said no.
  Refused,
  Restarting {
    /// The same as for `Broken`.
    may_be_approved: bool,
  },
  /// The agent cannot offer approval now.
  Unavailable,
}

/// Goes through all the steps up to the code, and notes when somebody answers at the address.
async fn ask(host: &Target, key: &Key, name: &str, is_reached: &mut bool) -> Result<ApprovalRequest, RequestEnd> {
  let no_reach = |error: &dyn std::fmt::Display| RequestEnd::NotReached(reason(&error.to_string()));
  let (address, port) = agent::endpoint(host).map_err(|error| no_reach(&error))?;
  let verifier = Verifier::new(Trust::Any);
  let connector = verifier.connector().map_err(|error| no_reach(&error))?;
  let limits = WebSocketConfig::default()
    .max_frame_size(Some(LARGEST))
    .max_message_size(Some(LARGEST));
  let stream = connect::tcp(&format!("{address}:{port}"))
    .await
    .map_err(|error| no_reach(&error))?;
  *is_reached = true;
  let url = format!("wss://{address}:{port}/");
  let (mut socket, _) = tokio_tungstenite::client_async_tls_with_config(url, stream, Some(limits), Some(connector))
    .await
    .map_err(|error| match error {
      tungstenite::Error::Io(_) => BROKEN,
      _ => RequestEnd::Malformed,
    })?;
  let certificate = verifier.certificate().ok_or(RequestEnd::Malformed)?;

  // It names no secret, so an agent at 26.12.1 refuses it, and one at 26.12.2 says nothing about approval.
  let hello = Request::Hello {
    secret: Secret::default(),
  };
  send(&mut socket, &hello).await?;
  match receive(&mut socket).await? {
    Response::Welcome {
      approval: Some(Offer::Offered),
      ..
    } => {}
    Response::Welcome {
      approval: Some(Offer::Unavailable),
      ..
    } => return Err(RequestEnd::Unavailable),
    Response::Welcome {
      approval: None, ..
    }
    | Response::Refused => return Err(RequestEnd::OldAgent),
    _ => return Err(RequestEnd::Malformed),
  }
  // An agent offers approval only over a TLS that a proof can hold on to.
  let connection = agent::exported(&socket).ok_or(RequestEnd::Malformed)?;

  let introduction = Introduction::new(*key.public(), name).map_err(|_| RequestEnd::Malformed)?;
  let commitment = introduction.commitment();
  send(
    &mut socket,
    &Request::Ask {
      commitment,
    },
  )
  .await?;
  let (id, random) = match receive(&mut socket).await? {
    Response::Asking(Asking::Answered {
      id,
      random,
    }) if random != commitment && random != *introduction.random() => (id, random),
    Response::Asking(Asking::Ended(ending)) => return Err(end(ending, false)),
    _ => return Err(RequestEnd::Malformed),
  };
  let code = introduction.code(&certificate, &random);
  let proof = key
    .prove(Purpose::Ask, &connection)
    .map_err(|_| RequestEnd::Malformed)?;
  send(
    &mut socket,
    &Request::Introduce {
      introduction,
      proof,
    },
  )
  .await?;
  match receive(&mut socket).await? {
    Response::Asking(Asking::Waits {
      seconds,
    }) => Ok(ApprovalRequest {
      certificate,
      code,
      deadline: Instant::now() + Duration::from_secs(seconds).min(WAIT),
      id,
      socket,
    }),
    Response::Asking(Asking::Ended(ending)) => Err(end(ending, false)),
    _ => Err(RequestEnd::Malformed),
  }
}

/// What the agent says about the end. Before the code is there, nobody can have confirmed or refused it.
fn end(ending: Ending, has_code: bool) -> RequestEnd {
  match ending {
    Ending::Confirmed if has_code => RequestEnd::Confirmed,
    Ending::NotSaved {
      reason: text,
    } if has_code => RequestEnd::NotSaved(reason(&text)),
    Ending::Refused if has_code => RequestEnd::Refused,
    Ending::Confirmed
    | Ending::Malformed
    | Ending::NotSaved {
      ..
    }
    | Ending::Refused => RequestEnd::Malformed,
    Ending::RanOut => RequestEnd::RanOut,
    Ending::Restarting => RequestEnd::Restarting {
      may_be_approved: has_code,
    },
    Ending::Unavailable => RequestEnd::Unavailable,
  }
}

/// Waits for the end, which the agent says at most once. Whatever comes from it is a sign of life.
async fn listen(
  mut messages: impl Stream<Item = Result<Message, tungstenite::Error>> + Unpin,
  deadline: Instant,
) -> RequestEnd {
  let mut heard = Instant::now();
  loop {
    match timeout_at(deadline.min(heard + SILENCE), messages.next()).await {
      Err(_) if Instant::now() >= deadline => return RequestEnd::RanOut,
      Ok(Some(Ok(Message::Text(text)))) => {
        return match serde_json::from_str(&text) {
          Ok(Response::Asking(Asking::Ended(ending))) => end(ending, true),
          _ => RequestEnd::Malformed,
        };
      }
      Ok(Some(Ok(message))) if !message.is_close() => heard = Instant::now(),
      _ => {
        return RequestEnd::Broken {
          may_be_approved: true,
        };
      }
    }
  }
}

/// One line that is safe to show.
fn reason(text: &str) -> String {
  mako_model::clean(text, REASON_LIMIT)
}

async fn receive(socket: &mut Socket) -> Result<Response, RequestEnd> {
  loop {
    match socket.next().await {
      Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).map_err(|_| RequestEnd::Malformed),
      Some(Ok(message)) if !message.is_close() => {}
      _ => return Err(BROKEN),
    }
  }
}

async fn send(socket: &mut Socket, request: &Request) -> Result<(), RequestEnd> {
  let text = serde_json::to_string(request).map_err(|_| RequestEnd::Malformed)?;
  socket.send(Message::text(text)).await.map_err(|_| BROKEN)
}

#[cfg(test)]
mod tests {
  use mako_model::{Bytes, SourceType};

  use super::*;
  use crate::{
    agent::stand_in::{Asked, StandIn},
    recorder,
  };

  /// An agent that offers approval, and a Mako with a key.
  struct Lab {
    agent: StandIn,
    cancel: Cancel,
    key: Key,
  }

  impl Lab {
    async fn new() -> Self {
      let agent = StandIn::start("26.12.3", None).await;
      agent.script().offer = Some(Offer::Offered);
      Self {
        agent,
        cancel: Cancel::default(),
        key: Key::random().unwrap(),
      }
    }

    async fn silent() -> Self {
      let lab = Self::new().await;
      lab.agent.script().asked = Asked::Silent;
      lab
    }

    async fn ask(&self) -> Result<ApprovalRequest, RequestEnd> {
      let host = Target::new("box", &self.agent.address, SourceType::Agent);
      ApprovalRequest::start(&host, &self.key, "desk", &self.cancel).await
    }

    /// Asks an agent that says these things one after the other, each once Mako has sent this many messages.
    async fn ask_with(&self, says: &[Say<'_>]) -> RequestEnd {
      let (result, ()) = tokio::join!(self.ask(), async {
        for (count, says) in says {
          self.heard(*count).await;
          let text = says(&self.agent.script().heard);
          self.agent.whisper_text(text);
        }
      });
      match result {
        Ok(request) => request.end(&self.cancel).await,
        Err(ending) => ending,
      }
    }

    /// Waits until the agent got so many messages.
    async fn heard(&self, count: usize) {
      let what = format!("{count} messages");
      self.agent.until(&what, |script| script.heard.len() >= count).await;
    }
  }

  /// What an agent says once it got so many messages.
  type Say<'a> = (usize, Says<'a>);

  type Says<'a> = &'a dyn Fn(&[String]) -> String;

  fn answered(id: &str, random: &str) -> String {
    format!(r#"{{"type":"asking","step":"answered","id":"{id}","random":"{random}"}}"#)
  }

  fn commitment(heard: &[String]) -> String {
    let ask: serde_json::Value = serde_json::from_str(&heard[1]).unwrap();
    ask["commitment"].as_str().unwrap().to_owned()
  }

  fn ended(ending: &str) -> String {
    format!(r#"{{"type":"asking","step":"ended",{ending}}}"#)
  }

  fn number() -> String {
    Bytes::<32>::random().unwrap().to_string()
  }

  fn waits() -> String {
    r#"{"type":"asking","step":"waits","seconds":600}"#.into()
  }

  mod approval_request {
    use super::*;

    mod end {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_ends_the_connection_at_once_when_cancelled_or_dropped() {
        let lab = Lab::new().await;
        let gone = || {
          lab
            .agent
            .until("the end of the request", |script| script.petitions.is_empty())
        };
        let request = lab.ask().await.unwrap();
        assert_eq!(lab.agent.script().petitions.len(), 1);
        drop(request);
        gone().await;
        let request = lab.ask().await.unwrap();
        assert_eq!(lab.agent.script().petitions.len(), 1);
        lab.cancel.cancel();
        assert_eq!(request.end(&lab.cancel).await, RequestEnd::Cancelled);
        gone().await;
        // One that was cancelled before it began sends nothing.
        let heard = lab.agent.script().heard.len();
        assert_eq!(lab.ask().await.unwrap_err(), RequestEnd::Cancelled);
        assert_eq!(lab.agent.script().heard.len(), heard);
      }

      #[tokio::test]
      async fn it_tells_each_ending_apart() {
        let lab = Lab::new().await;
        let long = format!("no space\nleft \u{202e}on device{}", "!".repeat(500));
        let short = format!("no space left on device{}", "!".repeat(177));
        let may_be_approved = true;
        for (says, expected) in [
          (Ending::Confirmed, RequestEnd::Confirmed),
          (Ending::Malformed, RequestEnd::Malformed),
          (
            Ending::NotSaved {
              reason: long,
            },
            RequestEnd::NotSaved(short),
          ),
          (Ending::RanOut, RequestEnd::RanOut),
          (Ending::Refused, RequestEnd::Refused),
          (
            Ending::Restarting,
            RequestEnd::Restarting {
              may_be_approved,
            },
          ),
          (Ending::Unavailable, RequestEnd::Unavailable),
        ] {
          let request = lab.ask().await.unwrap();
          lab.agent.end(request.id, says);
          assert_eq!(request.end(&lab.cancel).await, expected);
        }
        let request = lab.ask().await.unwrap();
        lab.agent.hang_up();
        let broken = RequestEnd::Broken {
          may_be_approved,
        };
        assert_eq!(request.end(&lab.cancel).await, broken);
        let request = lab.ask().await.unwrap();
        lab.agent.whisper_text(waits());
        assert_eq!(request.end(&lab.cancel).await, RequestEnd::Malformed);
      }
    }

    mod start {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_ends_when_the_agent_breaks_the_order_of_the_steps() {
        let good: Says = &|_| answered("0a1b2c3d", &number());
        let confirmed: Says = &|_| ended(r#""ending":"confirmed""#);
        let refused: Says = &|_| ended(r#""ending":"refused""#);
        let own_hash: Says = &|heard| answered("0a1b2c3d", &commitment(heard));
        let own_number: Says = &|heard| {
          let introduce: serde_json::Value = serde_json::from_str(&heard[2]).unwrap();
          answered("0a1b2c3d", introduce["introduction"]["random"].as_str().unwrap())
        };
        for says in [
          vec![(2, own_hash)],
          vec![(2, good), (3, own_number)],
          vec![(2, good), (3, good)],
          vec![(2, &|_| waits() as String)],
          vec![(2, &|_| answered("nothing", &number()))],
          vec![(2, &|_| answered("0a1b2c3d", "12"))],
          vec![(2, &|_| "no JSON".into())],
          vec![(2, confirmed)],
          vec![(2, refused)],
          vec![(2, good), (3, confirmed)],
        ] as [Vec<Say>; 10]
        {
          let lab = Lab::silent().await;
          assert_eq!(lab.ask_with(&says).await, RequestEnd::Malformed);
        }
      }

      #[tokio::test]
      async fn it_ends_when_the_agent_cannot_take_a_request() {
        let may_be_approved = false;
        let lab = Lab::new().await;
        lab.agent.script().offer = Some(Offer::Unavailable);
        assert_eq!(lab.ask().await.unwrap_err(), RequestEnd::Unavailable);
        lab.agent.script().offer = None;
        assert_eq!(lab.ask().await.unwrap_err(), RequestEnd::OldAgent);
        // One at 26.12.1 wants a secret, and gets none.
        lab.agent.script().secret = Some("a secret".into());
        assert_eq!(lab.ask().await.unwrap_err(), RequestEnd::OldAgent);
        let heard = lab.agent.script().heard.clone();
        assert_eq!(heard, [r#"{"type":"hello","secret":""}"#; 3]);

        let lab = Lab::silent().await;
        let restarts = lab.ask_with(&[(2, &|_| ended(r#""ending":"restarting""#))]).await;
        assert_eq!(
          restarts,
          RequestEnd::Restarting {
            may_be_approved
          }
        );
        let lab = Lab::silent().await;
        let (result, ()) = tokio::join!(lab.ask(), async {
          lab.heard(2).await;
          lab.agent.hang_up();
        });
        assert_eq!(
          result.unwrap_err(),
          RequestEnd::Broken {
            may_be_approved
          }
        );
        let lab = Lab::new().await;
        lab.agent.script().is_old_tls = true;
        assert_eq!(lab.ask().await.unwrap_err(), RequestEnd::Malformed);
      }

      #[tokio::test]
      async fn it_gives_up_on_an_address_that_does_not_answer() {
        let lab = Lab::silent().await;
        let (result, ()) = tokio::join!(lab.ask(), async {
          lab.heard(2).await;
          tokio::time::pause();
        });
        assert_eq!(result.unwrap_err(), RequestEnd::NoAnswer);
        tokio::time::resume();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        drop(listener);
        let host = Target::new("box", &address, SourceType::Agent);
        let result = ApprovalRequest::start(&host, &lab.key, "desk", &lab.cancel).await;
        assert!(matches!(result, Err(RequestEnd::NotReached(_))), "{result:?}");
      }

      #[tokio::test]
      async fn it_reaches_an_agent_over_ipv4_while_ipv6_says_nothing() {
        let lab = Lab::new().await;
        let port = lab.agent.address.rsplit(':').next().unwrap();
        let host = Target::new("box", &format!("{}:{port}", connect::DUAL_STACK), SourceType::Agent);
        let request = ApprovalRequest::start(&host, &lab.key, "desk", &lab.cancel).await;
        assert_eq!(request.unwrap().id, lab.agent.script().petitions[0].id);
      }

      #[tokio::test]
      async fn it_says_who_it_is_only_after_the_agent_gave_its_number() {
        let lab = Lab::silent().await;
        let (result, ()) = tokio::join!(lab.ask(), async {
          lab.heard(2).await;
          lab.agent.until_read().await;
          let heard = lab.agent.script().heard.clone();
          assert_eq!(heard.len(), 2);
          let commitment = commitment(&heard);
          assert_eq!(heard[1], format!(r#"{{"type":"ask","commitment":"{commitment}"}}"#));
          lab.agent.whisper_text(answered("0a1b2c3d", &number()));
          lab.heard(3).await;
          assert!(lab.agent.script().heard[2].contains("desk"));
          lab.agent.whisper_text(waits());
        });
        assert_eq!(result.unwrap().id.to_string(), "0a1b2c3d");
      }

      #[tokio::test]
      async fn it_works_out_the_code_that_the_agent_has() {
        recorder::start();
        let lab = Lab::new().await;
        let mut codes = Vec::new();
        for _ in 0..2 {
          let asked = Instant::now();
          let request = lab.ask().await.unwrap();
          let petition = lab.agent.script().petitions[0];
          assert_eq!((request.code, request.id), (petition.code, petition.id));
          assert_eq!(petition.key, *lab.key.public());
          assert_eq!(request.certificate, lab.agent.script().certificate.fingerprint());
          assert!((asked + WAIT..=Instant::now() + WAIT).contains(&request.deadline));
          codes.push(request.code.to_string());
          let shown = format!("{request:?} {}", recorder::text());
          assert!(codes.iter().all(|code| !shown.contains(code)) && !shown.contains(&*lab.key.to_text()));
          lab.agent.confirm(request.id);
          assert_eq!(request.end(&lab.cancel).await, RequestEnd::Confirmed);
        }
        assert!(codes[0] != codes[1]);
        let heard = lab.agent.script().heard.clone();
        assert!(commitment(&heard) != commitment(&heard[3..]));
      }
    }
  }
  mod listen {
    use pretty_assertions::assert_eq;

    use super::*;

    /// An agent that gives so many signs of life, one every eight seconds, and then nothing more.
    async fn listen_to(signs: usize) -> (RequestEnd, u64) {
      let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
      let messages =
        futures_util::stream::unfold(receiver, async |mut receiver| Some((receiver.recv().await?, receiver)));
      let start = Instant::now();
      let live = async {
        for _ in 0..signs {
          for _ in 0..8 {
            tokio::time::advance(Duration::from_secs(1)).await;
          }
          sender.send(Ok(Message::Ping(Default::default()))).unwrap();
        }
        std::future::pending().await
      };
      let ending = tokio::select! {
        biased;
        ending = listen(Box::pin(messages), start + WAIT + SPARE) => ending,
        never = live => never,
      };
      (ending, start.elapsed().as_secs())
    }

    #[tokio::test(start_paused = true)]
    async fn it_waits_as_long_as_the_agent_lives_and_the_time_lasts() {
      let broken = RequestEnd::Broken {
        may_be_approved: true,
      };
      assert_eq!(listen_to(0).await, (broken.clone(), 25));
      assert_eq!(listen_to(10).await, (broken, 105));
      assert_eq!(listen_to(100).await, (RequestEnd::RanOut, 605));
    }
  }
}
