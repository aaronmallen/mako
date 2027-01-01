//! The way from a command on this host to the agent that runs here.
//!
//! The agent listens on a port that only this computer reaches, and writes the port and a new secret to a file in its
//! state folder. Only the user of the agent can read that file, so whoever knows the secret is that user. Each side
//! proves that it knows it, and the agent goes first: another program at the port learns nothing and cannot answer.

use std::{collections::VecDeque, io::ErrorKind, net::Ipv4Addr, path::Path, time::Duration};

use mako_model::{ApprovalId, Bytes};
use mako_updater::Updater;
use ring::hmac;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
  io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
  net::{TcpListener, TcpStream},
  sync::oneshot,
  time::{Instant, timeout, timeout_at},
};

use crate::{
  approvals::{self, Approval, TakenBack},
  folder::{self, Refusal},
  requests::{Ended, Opens, Requests, Waiting},
};

/// More than the longest list that a command can get.
const ANSWER_LIMIT: u64 = 32 * 1024 * 1024;
const FILE: &str = "control.json";
/// How long a command waits for the agent, and the agent for a command.
const PATIENCE: Duration = Duration::from_secs(5);
const QUESTION_LIMIT: u64 = 4096;
/// How long a command waits while the agent saves something, since a disk can be slow.
const SAVE_PATIENCE: Duration = Duration::from_secs(30);
const STEP: Duration = Duration::from_millis(50);
/// How many connections may be open that have not shown yet that they know the secret. A command needs a moment for that.
const STRANGERS: usize = 64;

/// What the agent says to a question.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Answer {
  /// The request got the answer that the command gave.
  Answered {
    /// The ID of the approval that this Mako had before.
    before: Option<ApprovalId>,
    /// An agent at 26.12.4 or older does not say this, and then the command names less than the approval opens.
    #[serde(default)]
    opens: Opens,
  },
  Approvals {
    approvals: Vec<Listed>,
  },
  /// The list is damaged, so nobody counts as approved.
  Damaged,
  /// The request had ended before the command answered it, or no answer can end it.
  Ended {
    how: Ended,
  },
  /// No approval has this ID.
  NotListed,
  /// The Makos that wait for an answer.
  Requests {
    requests: Vec<Waiting>,
  },
  /// The approval counts no more.
  Revoked {
    is_connected: bool,
    name: String,
    /// Why the agent could not save that, if it could not.
    not_saved: Option<String>,
  },
  /// It does not know this question, so a newer version asked it.
  Unknown,
  /// The agent could not read the list at its start, so nobody counts as approved. The list can be sound.
  Unread {
    reason: String,
  },
}

/// The end of the way that the agent holds.
pub struct Control {
  listener: TcpListener,
  secret: Bytes<32>,
}

impl Control {
  /// Opens the way into the folder that this agent holds. What an earlier agent left there counts no more.
  pub async fn open(folder: &Path) -> Result<Self, Refusal> {
    let open = async {
      let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
      let secret = Bytes::random().map_err(std::io::Error::other)?;
      let place = Place {
        port: listener.local_addr()?.port(),
        secret,
        version: Updater::VERSION.into(),
      };
      mako_files::save(&folder.join(FILE), &serde_json::to_vec(&place)?)?;
      Ok(Self {
        listener,
        secret,
      })
    };
    open.await.map_err(Refusal::Way)
  }

  /// Answers commands for as long as the agent runs. Every program on this computer can connect, so when too many say
  /// nothing of use, the oldest of them goes.
  pub async fn serve(self, requests: Requests) {
    let mut strangers = VecDeque::new();
    loop {
      let Ok((stream, _)) = self.listener.accept().await else {
        tokio::time::sleep(Duration::from_secs(1)).await;
        continue;
      };
      let (requests, secret) = (requests.clone(), self.secret);
      strangers.retain(|stranger: &oneshot::Sender<()>| !stranger.is_closed());
      if strangers.len() >= STRANGERS {
        strangers.pop_front();
      }
      let (stay, leave) = oneshot::channel();
      strangers.push_back(stay);
      // A command that hangs holds up nothing but its own task, and that ends soon.
      tokio::spawn(async move {
        let line = Line::new(stream, secret);
        let _ = answer(line, requests, leave).await;
      });
    }
  }
}

/// One connection on either side, once each side knows the random number of the other.
struct Line {
  secret: Bytes<32>,
  stream: BufReader<TcpStream>,
}

impl Line {
  fn new(stream: TcpStream, secret: Bytes<32>) -> Self {
    Self {
      secret,
      stream: BufReader::new(stream),
    }
  }

  /// Reads one line of at most so many bytes.
  async fn hear<T: DeserializeOwned>(&mut self, limit: u64) -> std::io::Result<T> {
    let mut text = Vec::new();
    (&mut self.stream).take(limit).read_until(b'\n', &mut text).await?;
    Ok(serde_json::from_slice(&text)?)
  }

  /// Gives the text of a signed message, or nothing when somebody without the secret sent it.
  async fn hear_signed(&mut self, step: Step, randoms: &Randoms, limit: u64) -> std::io::Result<String> {
    let Signed {
      proof,
      text,
    } = self.hear(limit).await?;
    if randoms.is_proven(&self.secret, step, &text, &proof) {
      Ok(text)
    } else {
      Err(ErrorKind::PermissionDenied.into())
    }
  }

  async fn say<T: Serialize + Sync>(&mut self, message: &T) -> std::io::Result<()> {
    let mut text = serde_json::to_vec(message)?;
    text.push(b'\n');
    self.stream.write_all(&text).await?;
    self.stream.flush().await
  }

  async fn say_signed(&mut self, step: Step, randoms: &Randoms, text: String) -> std::io::Result<()> {
    let proof = randoms.prove(&self.secret, step, &text);
    self
      .say(&Signed {
        proof,
        text,
      })
      .await
  }
}

/// One approval as a command shows it.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Listed {
  pub at: i64,
  pub id: ApprovalId,
  pub is_connected: bool,
  pub is_taken_back: bool,
  pub name: String,
}

impl Listed {
  pub fn new(approval: Approval, is_connected: bool) -> Self {
    Self {
      at: approval.at,
      id: approval.id,
      is_connected,
      is_taken_back: approval.is_taken_back,
      name: approval.name,
    }
  }
}

/// What the file in the state folder holds.
#[derive(Deserialize, Serialize)]
struct Place {
  port: u16,
  secret: Bytes<32>,
  version: String,
}

/// What a command asks. An agent has to answer each question that it knows for as long as people can run a newer
/// command beside it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Question {
  Approvals,
  Confirm { id: ApprovalId },
  Refuse { id: ApprovalId },
  Requests,
  Revoke { id: ApprovalId },
}

impl Question {
  /// Whether something can be different once the agent has read this.
  const fn is_change(self) -> bool {
    matches!(self, Self::Confirm { .. } | Self::Refuse { .. } | Self::Revoke { .. })
  }
}

/// A random number from each side, which ties every proof to one connection.
struct Randoms {
  agent: Bytes<32>,
  command: Bytes<32>,
}

impl Randoms {
  fn is_proven(&self, secret: &Bytes<32>, step: Step, text: &str, proof: &Bytes<32>) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_ref());
    hmac::verify(&key, &self.message(step, text), proof.as_ref()).is_ok()
  }

  /// All parts before the text have a fixed length, so no other parts give the same bytes.
  fn message(&self, step: Step, text: &str) -> Vec<u8> {
    [
      &[step as u8],
      self.command.as_ref(),
      self.agent.as_ref(),
      text.as_bytes(),
    ]
    .concat()
  }

  fn prove(&self, secret: &Bytes<32>, step: Step, text: &str) -> Bytes<32> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_ref());
    let tag = hmac::sign(&key, &self.message(step, text));
    let mut proof = [0; 32];
    proof.copy_from_slice(tag.as_ref());
    proof.into()
  }
}

#[derive(Deserialize, Serialize)]
struct Signed {
  proof: Bytes<32>,
  text: String,
}

/// Which message a proof is for, so that none can pass for another.
#[derive(Clone, Copy)]
enum Step {
  Answer = 3,
  Greeting = 1,
  Question = 2,
}

/// Why a command got no answer that it can use.
#[derive(Debug)]
pub enum Trouble {
  /// No agent that knows approval holds the folder.
  NoAgent,
  /// An agent holds the folder and does not answer.
  NoAnswer,
  /// This user may not look into the folder.
  NoEntry,
  /// The agent and this command do not understand each other. This is the version of the agent.
  OtherVersion(String),
  /// The folder is not one that an agent offers approval from.
  Refused(Refusal),
  /// The agent got a question that changes something, and did not say how that went.
  Unsure,
}

impl From<Refusal> for Trouble {
  fn from(refusal: Refusal) -> Self {
    match refusal {
      Refusal::Unknown(_, error) if error.kind() == ErrorKind::NotFound => Self::NoAgent,
      Refusal::Unknown(_, error) if error.kind() == ErrorKind::PermissionDenied => Self::NoEntry,
      refusal => Self::Refused(refusal),
    }
  }
}

/// The version of the agent, and what it said if this version can read it.
#[derive(Deserialize, Serialize)]
struct Versioned<T> {
  said: T,
  version: String,
}

/// Asks the agent that holds this folder. It gives up after five seconds, or after thirty when the agent has to save
/// something. It makes and changes nothing there, and asks once.
pub async fn ask(folder: &Path, question: Question) -> Result<Answer, Trouble> {
  folder::check_private(folder)?;
  let deadline = Instant::now() + PATIENCE;
  loop {
    // This comes before the file, which a killed agent leaves there.
    if !folder::is_held(folder)? {
      return Err(Trouble::NoAgent);
    }
    // An agent that just started has the folder a moment before it opens the way.
    if let Ok(Ok(line)) = timeout_at(deadline, meet(folder)).await {
      let (deadline, trouble) = if question.is_change() {
        (Instant::now() + SAVE_PATIENCE, Trouble::Unsure)
      } else {
        (deadline, Trouble::NoAnswer)
      };
      let answer = timeout_at(deadline, exchange(line, question)).await;
      return answer.ok().and_then(Result::ok).unwrap_or(Err(trouble));
    }
    if Instant::now() + STEP > deadline {
      return Err(Trouble::NoAnswer);
    }
    tokio::time::sleep(STEP).await;
  }
}

/// Lets a command that knows the secret ask one question. Until it has asked, it may have to leave.
async fn answer(mut line: Line, requests: Requests, leave: oneshot::Receiver<()>) -> std::io::Result<()> {
  let (question, randoms) = tokio::select! {
    heard = timeout(PATIENCE, hear_question(&mut line)) => heard??,
    _ = leave => return Ok(()),
  };
  let said = match serde_json::from_str(&question) {
    // A disk can block, and the change goes on even when the command has gone.
    Ok(question) => tokio::task::spawn_blocking(move || carry_out(question, &requests)).await?,
    Err(_) => Answer::Unknown,
  };
  let answer = Versioned {
    said,
    version: Updater::VERSION.into(),
  };
  let text = serde_json::to_string(&answer)?;
  timeout(PATIENCE, line.say_signed(Step::Answer, &randoms, text)).await?
}

fn carry_out(question: Question, requests: &Requests) -> Answer {
  let approvals = requests.approvals();
  let ended = |how| Answer::Ended {
    how,
  };
  match approvals.refusal() {
    None => {}
    Some(Refusal::Unread(_, error)) => {
      return Answer::Unread {
        reason: approvals::reason(error),
      };
    }
    Some(_) => return Answer::Damaged,
  }
  match question {
    Question::Approvals => {
      let listed = |approval: Approval| {
        let is_connected = approvals.is_connected(&approval.key);
        Listed::new(approval, is_connected)
      };
      Answer::Approvals {
        approvals: approvals.list().into_iter().map(listed).collect(),
      }
    }
    Question::Confirm {
      id,
    } => requests.confirm(id).map_or_else(ended, |before| Answer::Answered {
      before,
      opens: requests.opens(),
    }),
    Question::Refuse {
      id,
    } => requests.refuse(id).map_or_else(ended, |()| Answer::Answered {
      before: None,
      opens: requests.opens(),
    }),
    Question::Requests => Answer::Requests {
      requests: requests.list(),
    },
    Question::Revoke {
      id,
    } => match approvals.revoke(id) {
      None => Answer::NotListed,
      Some(TakenBack {
        approval,
        saved,
      }) => Answer::Revoked {
        is_connected: approvals.is_connected(&approval.key),
        name: approval.name,
        not_saved: saved.err().map(|unsaved| unsaved.to_string()),
      },
    },
  }
}

/// Asks one question on a line where the agent has shown that it knows the secret.
async fn exchange(
  (mut line, randoms): (Line, Randoms),
  question: Question,
) -> std::io::Result<Result<Answer, Trouble>> {
  let question = serde_json::to_string(&question)?;
  line.say_signed(Step::Question, &randoms, question).await?;
  let text = line.hear_signed(Step::Answer, &randoms, ANSWER_LIMIT).await?;
  let Versioned::<serde_json::Value> {
    said,
    version,
  } = serde_json::from_str(&text)?;
  Ok(match serde_json::from_value(said) {
    Err(_) | Ok(Answer::Unknown) => Err(Trouble::OtherVersion(version)),
    Ok(answer) => Ok(answer),
  })
}

/// Greets a command and gives what it asks.
async fn hear_question(line: &mut Line) -> std::io::Result<(String, Randoms)> {
  let randoms = Randoms {
    command: line.hear(QUESTION_LIMIT).await?,
    agent: Bytes::random().map_err(std::io::Error::other)?,
  };
  let greeting = serde_json::to_string(&randoms.agent)?;
  line.say_signed(Step::Greeting, &randoms, greeting).await?;
  let question = line.hear_signed(Step::Question, &randoms, QUESTION_LIMIT).await?;
  Ok((question, randoms))
}

/// Connects to the port in the file, and makes sure that the agent which wrote the file is there.
async fn meet(folder: &Path) -> std::io::Result<(Line, Randoms)> {
  let Place {
    port,
    secret,
    ..
  } = serde_json::from_slice(&std::fs::read(folder.join(FILE))?)?;
  let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
  let mut line = Line::new(stream, secret);
  let command = Bytes::random().map_err(std::io::Error::other)?;
  line.say(&command).await?;
  let Signed {
    proof,
    text,
  } = line.hear(QUESTION_LIMIT).await?;
  let randoms = Randoms {
    agent: serde_json::from_str(&text)?,
    command,
  };
  if randoms.is_proven(&secret, Step::Greeting, &text, &proof) {
    Ok((line, randoms))
  } else {
    Err(ErrorKind::PermissionDenied.into())
  }
}

#[cfg(test)]
mod tests {
  use std::path::PathBuf;

  use mako_files::rights::share;
  use mako_model::UpdateOrders;

  use super::*;
  use crate::{approvals::Approvals, identity::Identity, sampler, server, update::Orders};

  /// A state folder with a long path, a space and letters outside ASCII.
  struct Lab {
    _folder: tempfile::TempDir,
    state: PathBuf,
  }

  impl Lab {
    fn new() -> Self {
      let folder = tempfile::tempdir().unwrap();
      let state = folder.path().join("ein langer Weg é/".repeat(20));
      Identity::load(&state).unwrap();
      Self {
        _folder: folder,
        state,
      }
    }

    async fn list(&self) -> Result<Answer, Trouble> {
      timeout(Duration::from_secs(60), ask(&self.state, Question::Approvals))
        .await
        .unwrap()
    }

    /// Runs an agent until the returned task ends. It holds the folder from the start.
    async fn start(&self) -> tokio::task::JoinHandle<()> {
      let approvals = Approvals::open(folder::hold(&self.state));
      let control = Control::open(&self.state).await.unwrap();
      tokio::spawn(control.serve(Requests::new(&approvals, String::new())))
    }
  }

  async fn stop(agent: tokio::task::JoinHandle<()>) {
    agent.abort();
    agent.await.unwrap_err();
  }

  /// Stops the clock until the test drops what this returns, or for ten minutes if the test hangs.
  fn stop_clock() -> std::sync::mpsc::Sender<()> {
    tokio::time::pause();
    let (still, ended) = std::sync::mpsc::channel();
    tokio::task::spawn_blocking(move || ended.recv_timeout(Duration::from_secs(600)));
    still
  }

  mod ask {
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test]
    async fn it_finds_no_agent_and_makes_nothing() {
      let folder = tempfile::tempdir().unwrap();
      let state = folder.path().join("state");
      assert!(matches!(ask(&state, Question::Approvals).await, Err(Trouble::NoAgent)));
      assert!(!state.exists());
      let lab = Lab::new();
      assert!(matches!(lab.list().await, Err(Trouble::NoAgent)));
      assert!(!lab.state.join("agent.lock").exists());
    }

    #[tokio::test]
    async fn it_hears_from_the_agent_that_holds_the_folder_now() {
      // No limit ends an answer while this runs, however slow the computer is.
      let _still = stop_clock();
      let lab = Lab::new();
      for _ in 0..2 {
        let agent = lab.start().await;
        let answers = futures_util::future::join_all((0..20).map(|_| lab.list())).await;
        for answer in answers {
          assert!(matches!(answer, Ok(Answer::Approvals { .. })));
        }
        stop(agent).await;
        // Its file is still there, as after a kill.
        assert!(lab.state.join(FILE).exists());
        let started = Instant::now();
        assert!(matches!(lab.list().await, Err(Trouble::NoAgent)));
        assert_eq!(started.elapsed(), Duration::ZERO);
      }
    }

    #[tokio::test]
    async fn it_says_that_an_agent_is_there_which_does_not_answer() {
      let lab = Lab::new();
      let _hold = folder::hold(&lab.state).unwrap();
      assert!(matches!(lab.list().await, Err(Trouble::NoAnswer)));
      // One that opened the way and then hangs.
      let _control = Control::open(&lab.state).await.unwrap();
      assert!(matches!(lab.list().await, Err(Trouble::NoAnswer)));
    }

    #[tokio::test]
    async fn it_says_that_the_agent_is_another_version() {
      let lab = Lab::new();
      let _hold = folder::hold(&lab.state).unwrap();
      let control = Control::open(&lab.state).await.unwrap();
      tokio::spawn(async move {
        for said in [r#"{"type":"unknown"}"#, r#"{"type":"new"}"#] {
          let (stream, _) = control.listener.accept().await.unwrap();
          let mut line = Line::new(stream, control.secret);
          let randoms = Randoms {
            agent: Bytes::random().unwrap(),
            command: line.hear(QUESTION_LIMIT).await.unwrap(),
          };
          let greeting = serde_json::to_string(&randoms.agent).unwrap();
          line.say_signed(Step::Greeting, &randoms, greeting).await.unwrap();
          line
            .hear_signed(Step::Question, &randoms, QUESTION_LIMIT)
            .await
            .unwrap();
          let text = format!(r#"{{"said":{said},"version":"99.1.1"}}"#);
          line.say_signed(Step::Answer, &randoms, text).await.unwrap();
        }
      });
      for _ in 0..2 {
        let answer = lab.list().await;
        assert!(matches!(answer, Err(Trouble::OtherVersion(version)) if version == "99.1.1"));
      }
    }

    #[tokio::test]
    async fn it_says_when_it_cannot_tell_how_a_change_went() {
      let lab = Lab::new();
      let _hold = folder::hold(&lab.state).unwrap();
      let control = Control::open(&lab.state).await.unwrap();
      let (tell, mut heard) = tokio::sync::mpsc::unbounded_channel();
      // An agent that ends each time between a question and its answer.
      tokio::spawn(async move {
        loop {
          let (stream, _) = control.listener.accept().await.unwrap();
          let mut line = Line::new(stream, control.secret);
          tell.send(hear_question(&mut line).await.unwrap().0).unwrap();
        }
      });
      let revoke = Question::Revoke {
        id: ApprovalId::random().unwrap(),
      };
      assert!(matches!(ask(&lab.state, revoke).await, Err(Trouble::Unsure)));
      assert!(matches!(lab.list().await, Err(Trouble::NoAnswer)));
      // It asks each of them once.
      assert_eq!(heard.recv().await, Some(serde_json::to_string(&revoke).unwrap()));
      let list = serde_json::to_string(&Question::Approvals).unwrap();
      assert_eq!(heard.recv().await, Some(list));
      assert!(heard.try_recv().is_err());
    }

    #[tokio::test]
    async fn it_says_when_the_folder_is_not_private() {
      let lab = Lab::new();
      share(&lab.state, "w");
      let answer = lab.list().await;
      assert!(matches!(answer, Err(Trouble::Refused(Refusal::Open(_)))));
      let lab = Lab::new();
      share(&lab.state.join(crate::identity::FILE), "r");
      let answer = lab.list().await;
      assert!(matches!(answer, Err(Trouble::Refused(Refusal::Key(_)))));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn it_says_when_this_user_may_not_look_into_the_folder() {
      use std::os::unix::fs::PermissionsExt;

      if rustix::process::geteuid().is_root() {
        return;
      }
      let lab = Lab::new();
      let parent = lab.state.parent().unwrap();
      std::fs::set_permissions(parent, PermissionsExt::from_mode(0o000)).unwrap();
      let answer = lab.list().await;
      std::fs::set_permissions(parent, PermissionsExt::from_mode(0o700)).unwrap();
      assert!(matches!(answer, Err(Trouble::NoEntry)));
    }

    /// The program of another user got the port of an agent that was killed.
    #[tokio::test]
    async fn it_tells_nothing_to_another_program_at_the_port() {
      let lab = Lab::new();
      let _hold = folder::hold(&lab.state).unwrap();
      let Control {
        listener, ..
      } = Control::open(&lab.state).await.unwrap();
      let heard = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        // It knows how the agent greets, but not the secret.
        let mut line = Line::new(stream, Bytes::random().unwrap());
        let randoms = Randoms {
          agent: Bytes::random().unwrap(),
          command: line.hear(QUESTION_LIMIT).await.unwrap(),
        };
        let greeting = serde_json::to_string(&randoms.agent).unwrap();
        line.say_signed(Step::Greeting, &randoms, greeting).await.unwrap();
        let mut rest = Vec::new();
        let _ = line.stream.read_to_end(&mut rest).await;
        rest
      });
      assert!(matches!(lab.list().await, Err(Trouble::NoAnswer)));
      assert!(heard.await.unwrap().is_empty());
    }
  }

  mod control {
    use super::*;

    mod open {
      use super::*;

      #[tokio::test]
      async fn it_keeps_the_secret_from_other_users() {
        let lab = Lab::new();
        let control = Control::open(&lab.state).await.unwrap();
        assert!(control.listener.local_addr().unwrap().ip().is_loopback());
        let rights = mako_files::rights::read(&lab.state.join(FILE)).unwrap();
        assert!(rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others);
        let next = Control::open(&lab.state).await.unwrap();
        assert_ne!(next.secret, control.secret);
      }

      #[tokio::test]
      async fn it_says_why_it_cannot() {
        let lab = Lab::new();
        std::fs::create_dir_all(lab.state.join(FILE).join("in the way")).unwrap();
        assert!(matches!(Control::open(&lab.state).await, Err(Refusal::Way(_))));
      }
    }

    mod serve {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_answers_beside_commands_that_hang_stop_or_say_too_much() {
        let lab = Lab::new();
        let _agent = lab.start().await;
        let Place {
          port, ..
        } = serde_json::from_slice(&std::fs::read(lab.state.join(FILE)).unwrap()).unwrap();
        let mut strangers = Vec::new();
        for said in ["", "\"", "{}\n", &"x".repeat(100_000)] {
          for _ in 0..20 {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
            // The agent may be gone before it read all of this.
            let _ = stream.write_all(said.as_bytes()).await;
            strangers.push(stream);
          }
        }
        assert!(lab.list().await.is_ok());
      }

      /// Whoever does not know the secret gets no answer, and an unknown question gets one.
      #[tokio::test]
      async fn it_answers_only_who_knows_the_secret() {
        let lab = Lab::new();
        let _agent = lab.start().await;
        let ask = async |question: &str| {
          let (mut line, randoms) = meet(&lab.state).await.unwrap();
          line
            .say_signed(Step::Question, &randoms, question.into())
            .await
            .unwrap();
          line.hear_signed(Step::Answer, &randoms, ANSWER_LIMIT).await
        };
        let list = r#"{"type":"approvals"}"#;
        assert!(ask(list).await.unwrap().contains(r#""approvals":[]"#));
        let unknown = ask(r#"{"type":"new"}"#).await.unwrap();
        assert!(unknown.contains(r#""type":"unknown""#), "{unknown}");
        let (mut stranger, randoms) = meet(&lab.state).await.unwrap();
        stranger.secret = Bytes::random().unwrap();
        stranger
          .say_signed(Step::Question, &randoms, list.into())
          .await
          .unwrap();
        let mut heard = Vec::new();
        // Some systems call the end of this connection an error. What counts is that no byte came before it.
        let end = timeout(Duration::from_secs(60), stranger.stream.read_to_end(&mut heard));
        let _ = end.await.expect("the agent keeps the connection");
        assert_eq!(String::from_utf8_lossy(&heard), "");
      }

      #[tokio::test]
      async fn it_answers_while_strangers_hold_every_connection_of_the_agent() {
        let lab = Lab::new();
        let approvals = Approvals::open(folder::hold(&lab.state));
        let control = Control::open(&lab.state).await.unwrap();
        let listener = server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = listener.local_addr().unwrap();
        let identity = Identity::load(&lab.state).unwrap();
        let requests = Requests::new(&approvals, mako_model::fingerprint(&identity.certificate));
        tokio::spawn(control.serve(requests.clone()));
        let samples = sampler::start(&lab.state).0;
        tokio::spawn(async move {
          let orders = Orders::new(UpdateOrders::Off);
          let end = std::future::pending::<()>();
          server::serve(listener, &identity, &samples, None, &orders, &requests, end).await
        });
        let mut strangers = Vec::new();
        for _ in 0..40 {
          strangers.push(TcpStream::connect(address).await.unwrap());
        }
        // The agent ends the last one, so it has as many as it takes.
        assert_eq!(strangers[39].read(&mut [0]).await.unwrap_or_default(), 0);
        assert!(lab.list().await.is_ok());
      }

      #[tokio::test]
      async fn it_ends_the_oldest_of_too_many_that_say_nothing() {
        // With a clock that goes, each would end by itself after a while.
        let _still = stop_clock();
        let lab = Lab::new();
        let _agent = lab.start().await;
        let place: Place = serde_json::from_slice(&std::fs::read(lab.state.join(FILE)).unwrap()).unwrap();
        let mut strangers = Vec::new();
        for _ in 0..3 * STRANGERS {
          strangers.push(TcpStream::connect((Ipv4Addr::LOCALHOST, place.port)).await.unwrap());
        }
        // The command needs the place of one more.
        assert!(matches!(lab.list().await, Ok(Answer::Approvals { .. })));
        let (gone, kept) = strangers.split_at_mut(2 * STRANGERS + 1);
        for stranger in gone {
          assert_eq!(stranger.read(&mut [0]).await.unwrap(), 0);
        }
        for stranger in kept {
          let error = stranger.try_read(&mut [0]).unwrap_err();
          assert_eq!(error.kind(), ErrorKind::WouldBlock);
        }
      }
    }
  }
}
