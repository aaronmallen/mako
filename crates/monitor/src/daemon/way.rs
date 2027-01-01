//! The way between Mako and its watcher, on this computer.
//!
//! The watcher listens on a port that only this computer reaches, and writes the port and a new secret to a file in its
//! folder. Only this user can read that file. The watcher proves first that it knows the secret, so a program that took
//! the port after the watcher stopped learns nothing that Mako sends, such as the key of a destination. Mako proves it
//! next, so nobody else can change the setup.

use std::{io::ErrorKind, net::Ipv4Addr, path::Path, sync::Arc, time::Duration};

use mako_files::rights;
use mako_model::{Bytes, ChangeId, ChangeResult, Fate, Instruction, ItemId, TestAnswer, WatcherReport};
use mako_updater::Updater;
use mako_watcher::Handle;
use ring::hmac;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
  io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
  net::{TcpListener, TcpStream},
  sync::{OwnedSemaphorePermit, Semaphore, mpsc},
  time::timeout,
};

/// More than the longest report of a real watcher.
const ANSWER_LIMIT: u64 = 16 * 1024 * 1024;
const FILE: &str = "way.json";
/// More than the file of any watcher.
const FILE_LIMIT: u64 = 4 * 1024;
/// How many programs may be about to prove who they are at once. Any program on this computer can reach the port.
const HANDSHAKES: usize = 16;
/// More than the random number that Mako opens with.
const OPENING_LIMIT: u64 = 1024;
/// How long each side waits for the other to prove who it is.
const PATIENCE: Duration = Duration::from_secs(5);
/// More than the longest change, with all the secrets of a destination.
const QUESTION_LIMIT: u64 = 1024 * 1024;

/// What the watcher says.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Answer {
  /// What came of a change. Nothing when the watcher stopped before it.
  Changed {
    result: Option<ChangeResult>,
  },
  Fate {
    fate: Fate,
  },
  /// How the watcher does. Mako gets one at once, and one with each change after that.
  Report {
    report: WatcherReport,
  },
  /// The watcher stops, so that another can take its place.
  Stopping,
  /// What came of a test. Nothing when the watcher stopped before it.
  Tested {
    answer: Option<TestAnswer>,
  },
  /// It does not know this question, so a newer Mako asked it.
  Unknown,
}

/// What the watcher says first, with a proof that it knows the secret.
#[derive(Deserialize, Serialize)]
struct Greeting {
  random: Bytes<32>,
  version: String,
}

/// One connection on either side.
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
    if text.is_empty() {
      return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_slice(&text)?)
  }

  /// Gives the text of a signed message, or an error when somebody without the secret sent it.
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

/// What the file in the folder of the watcher holds.
#[derive(Deserialize, Serialize)]
struct Place {
  port: u16,
  secret: Bytes<32>,
}

/// What Mako asks of its watcher.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Question {
  Change {
    change: ChangeId,
    instruction: Instruction,
  },
  Fate {
    change: ChangeId,
  },
  /// Hears how the watcher does for as long as the connection is open.
  Follow,
  Stop,
  /// Sends a test to a destination. Two that come at once get the same test.
  Test {
    destination: ItemId,
  },
}

/// A random number from each side, which ties every proof to one connection.
struct Randoms {
  mako: Bytes<32>,
  watcher: Bytes<32>,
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
      self.mako.as_ref(),
      self.watcher.as_ref(),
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
  Greeting = 1,
  Question = 2,
}

/// A connection to the watcher, once it proved that it knows the secret.
pub struct Talk {
  line: Line,
  randoms: Randoms,
  /// The version of the watcher, which may be older or newer than this Mako.
  pub version: String,
}

impl Talk {
  /// Asks one question. A `Question::Follow` gives the first report, and `next` gives the ones after it.
  pub async fn ask(mut self, question: &Question) -> std::io::Result<(Answer, Self)> {
    let text = serde_json::to_string(question)?;
    self.line.say_signed(Step::Question, &self.randoms, text).await?;
    let answer = self.next().await?;
    Ok((answer, self))
  }

  /// Waits for what the watcher says next.
  pub async fn next(&mut self) -> std::io::Result<Answer> {
    self.line.hear(ANSWER_LIMIT).await
  }
}

/// The end of the way that the watcher holds.
pub struct Way {
  listener: TcpListener,
  /// How long a Mako may take to prove who it is, which a test can change.
  patience: Duration,
  secret: Bytes<32>,
  /// The version that it says it is, which a test can change.
  version: String,
}

impl Way {
  /// Opens the way into the folder that this watcher holds. What an earlier watcher left there counts no more.
  pub async fn open(folder: &Path) -> std::io::Result<Self> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let secret = Bytes::random().map_err(std::io::Error::other)?;
    let place = Place {
      port: listener.local_addr()?.port(),
      secret,
    };
    mako_files::save(&folder.join(FILE), &serde_json::to_vec(&place)?)?;
    Ok(Self {
      listener,
      patience: PATIENCE,
      secret,
      version: Updater::VERSION.into(),
    })
  }

  /// Answers Mako for as long as the watcher runs. A `Question::Stop` goes to `stop`.
  pub async fn serve(self, handle: Handle, stop: mpsc::Sender<()>) {
    let handshakes = Arc::new(Semaphore::new(HANDSHAKES));
    loop {
      // The system holds the next ones until there is room.
      let Ok(room) = handshakes.clone().acquire_owned().await else {
        return;
      };
      let Ok((stream, _)) = self.listener.accept().await else {
        tokio::time::sleep(Duration::from_secs(1)).await;
        continue;
      };
      let (handle, stop, secret, version) = (handle.clone(), stop.clone(), self.secret, self.version.clone());
      let handshake = (room, self.patience);
      // One Mako that hangs holds up nothing but its own task.
      tokio::spawn(async move {
        let _ = answer(Line::new(stream, secret), handshake, version, handle, stop).await;
      });
    }
  }
}

/// Connects to the watcher that holds this folder, and makes sure that it knows the secret in the file there. It takes no
/// file that another user could have written or read, since anybody with the secret can pass for the watcher.
pub async fn meet(folder: &Path) -> std::io::Result<Talk> {
  rights::check_own(folder)?;
  let Place {
    port,
    secret,
  } = serde_json::from_slice(&rights::read_private(&folder.join(FILE), FILE_LIMIT)?)?;
  let meet = async {
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    let mut line = Line::new(stream, secret);
    let mako = Bytes::random().map_err(std::io::Error::other)?;
    line.say(&mako).await?;
    let Signed {
      proof,
      text,
    } = line.hear(QUESTION_LIMIT).await?;
    let greeting: Greeting = serde_json::from_str(&text)?;
    let randoms = Randoms {
      mako,
      watcher: greeting.random,
    };
    if !randoms.is_proven(&secret, Step::Greeting, &text, &proof) {
      return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(Talk {
      line,
      randoms,
      version: greeting.version,
    })
  };
  timeout(PATIENCE, meet).await?
}

/// Greets a Mako, and answers what it asks once it proved that it knows the secret. It gives its room back once that is
/// settled.
async fn answer(
  mut line: Line,
  (room, patience): (OwnedSemaphorePermit, Duration),
  version: String,
  handle: Handle,
  stop: mpsc::Sender<()>,
) -> std::io::Result<()> {
  let greet = async {
    let randoms = Randoms {
      mako: line.hear(OPENING_LIMIT).await?,
      watcher: Bytes::random().map_err(std::io::Error::other)?,
    };
    let greeting = Greeting {
      random: randoms.watcher,
      version,
    };
    line
      .say_signed(Step::Greeting, &randoms, serde_json::to_string(&greeting)?)
      .await?;
    // Only the question proves that this is Mako, so until then it may not take long.
    line.hear_signed(Step::Question, &randoms, QUESTION_LIMIT).await
  };
  let question = timeout(patience, greet).await;
  drop(room);
  let question = question??;
  let Ok(question) = serde_json::from_str(&question) else {
    return line.say(&Answer::Unknown).await;
  };
  match question {
    Question::Change {
      change,
      instruction,
    } => {
      // The change happens also when this Mako is gone before it is saved.
      let result = handle.change(change, instruction, Box::new(|| true)).await;
      line
        .say(&Answer::Changed {
          result,
        })
        .await
    }
    Question::Fate {
      change,
    } => {
      let fate = handle.fate(change).await;
      line
        .say(&Answer::Fate {
          fate,
        })
        .await
    }
    Question::Follow => {
      let mut reports = handle.follow();
      loop {
        let report = reports.borrow_and_update().as_ref().clone();
        line
          .say(&Answer::Report {
            report,
          })
          .await?;
        // A watcher that stopped said all.
        if reports.changed().await.is_err() {
          return Ok(());
        }
      }
    }
    Question::Stop => {
      // It fails when somebody asked before, and then the watcher stops too.
      let _ = stop.try_send(());
      line.say(&Answer::Stopping).await
    }
    Question::Test {
      destination,
    } => {
      // The test goes on also when this Mako is gone.
      let answer = handle.test(destination, Box::new(|| true)).await;
      line
        .say(&Answer::Tested {
          answer,
        })
        .await
    }
  }
}

#[cfg(any(test, feature = "stand-in"))]
pub mod stand_in;

#[cfg(test)]
impl Way {
  /// Waits this long for a Mako to prove who it is.
  fn with_patience(mut self, patience: Duration) -> Self {
    self.patience = patience;
    self
  }

  /// Says that it is another version.
  pub(crate) fn with_version(mut self, version: &str) -> Self {
    self.version = version.into();
    self
  }
}

#[cfg(test)]
mod tests {
  use mako_model::{Destination, Edit, ItemEdit, Saved, Secret, Service};
  use mako_watcher::{Running, StateFile};

  use super::*;

  /// A watcher with its way open, in a folder of its own.
  struct Lab {
    folder: tempfile::TempDir,
    running: Running,
    stopped: mpsc::Receiver<()>,
  }

  impl Lab {
    async fn start() -> Self {
      Self::start_with(PATIENCE).await
    }

    async fn start_with(patience: Duration) -> Self {
      let folder = tempfile::tempdir().unwrap();
      let running = Running::start(StateFile::new(folder.path()), Updater::new()).unwrap();
      let (stop, stopped) = mpsc::channel(1);
      let way = Way::open(folder.path()).await.unwrap().with_patience(patience);
      tokio::spawn(way.serve(running.handle(), stop));
      Self {
        folder,
        running,
        stopped,
      }
    }

    async fn ask(&self, question: &Question) -> Answer {
      meet(self.folder.path()).await.unwrap().ask(question).await.unwrap().0
    }

    /// Connects as a program does that does not know the secret, and opens the talk.
    async fn stranger(&self) -> Line {
      let place: Place = serde_json::from_slice(&std::fs::read(self.folder.path().join(FILE)).unwrap()).unwrap();
      let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, place.port)).await.unwrap();
      let mut line = Line::new(stream, Bytes::random().unwrap());
      line.say(&Bytes::<32>::random().unwrap()).await.unwrap();
      line
    }
  }

  fn add(name: &str) -> Question {
    let service = Service::Webhook {
      address: Some(Secret::new("http://192.0.2.1/zq-hook")),
      header: None,
    };
    Question::Change {
      change: ChangeId::random().unwrap(),
      instruction: Instruction::Edit(Edit::Destination(ItemEdit::Add(Destination::new(name, service)))),
    }
  }

  fn places(answer: &Answer) -> Vec<String> {
    let Answer::Report {
      report: WatcherReport::Watching(watching),
    } = answer
    else {
      panic!("{answer:?}");
    };
    let places = watching.setup.destinations.iter();
    places.map(|item| item.value().name().clone()).collect()
  }

  mod meet {
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test]
    async fn it_follows_the_watcher_and_changes_its_setup() {
      let lab = Lab::start().await;
      let (first, mut talk) = meet(lab.folder.path())
        .await
        .unwrap()
        .ask(&Question::Follow)
        .await
        .unwrap();
      assert_eq!(talk.version, Updater::VERSION);
      assert!(places(&first).is_empty());
      let Answer::Changed {
        result: Some(ChangeResult::Saved(Saved {
          ..
        })),
      } = lab.ask(&add("Hook")).await
      else {
        panic!("not saved");
      };
      let heard = async { while places(&talk.next().await.unwrap()).is_empty() {} };
      timeout(Duration::from_secs(10), heard).await.unwrap();
      lab.running.stop().await;
    }

    #[tokio::test]
    async fn it_refuses_a_file_or_a_folder_that_others_can_use() {
      let lab = Lab::start().await;
      let path = lab.folder.path().join(FILE);
      let refusal = async || meet(lab.folder.path()).await.err().map(|error| error.kind());
      assert_eq!(refusal().await, None);
      rights::share(&path, "r");
      assert_eq!(refusal().await, Some(ErrorKind::PermissionDenied));
      rights::make_private(&path).unwrap();
      assert_eq!(refusal().await, None);
      rights::share(lab.folder.path(), "w");
      assert_eq!(refusal().await, Some(ErrorKind::PermissionDenied));
    }

    #[tokio::test]
    async fn it_says_nothing_to_a_watcher_without_the_secret() {
      let lab = Lab::start().await;
      let path = lab.folder.path().join(FILE);
      let mut place: Place = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
      place.secret = Bytes::random().unwrap();
      mako_files::save(&path, &serde_json::to_vec(&place).unwrap()).unwrap();
      let error = meet(lab.folder.path()).await.err().unwrap();
      assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    }
  }

  mod way {
    use super::*;

    mod serve {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_changes_nothing_for_a_mako_without_the_secret() {
        let lab = Lab::start().await;
        let place: Place = serde_json::from_slice(&std::fs::read(lab.folder.path().join(FILE)).unwrap()).unwrap();
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, place.port)).await.unwrap();
        let mut line = Line::new(stream, Bytes::random().unwrap());
        let mako = Bytes::random().unwrap();
        line.say(&mako).await.unwrap();
        let Signed {
          text, ..
        } = line.hear(QUESTION_LIMIT).await.unwrap();
        let greeting: Greeting = serde_json::from_str(&text).unwrap();
        let randoms = Randoms {
          mako,
          watcher: greeting.random,
        };
        let question = serde_json::to_string(&add("Hook")).unwrap();
        line.say_signed(Step::Question, &randoms, question).await.unwrap();
        let answer = line.hear::<Answer>(ANSWER_LIMIT).await;
        assert_eq!(answer.unwrap_err().kind(), ErrorKind::UnexpectedEof);
        assert!(places(&lab.ask(&Question::Follow).await).is_empty());
      }

      #[tokio::test]
      async fn it_closes_a_connection_that_proves_nothing_and_keeps_one_that_waits() {
        let lab = Lab::start().await;
        let talk = meet(lab.folder.path()).await.unwrap();
        let (_, mut waiting) = talk.ask(&Question::Follow).await.unwrap();
        let place: Place = serde_json::from_slice(&std::fs::read(lab.folder.path().join(FILE)).unwrap()).unwrap();
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, place.port)).await.unwrap();
        let mut stalled = Line::new(stream, place.secret);
        stalled.say(&Bytes::<32>::random().unwrap()).await.unwrap();
        stalled.hear::<Signed>(QUESTION_LIMIT).await.unwrap();
        stalled.stream.write_all(b"half of a question").await.unwrap();
        let end = timeout(PATIENCE * 12, stalled.hear::<Answer>(ANSWER_LIMIT)).await;
        assert!(end.unwrap().is_err());
        lab.ask(&add("Hook")).await;
        let heard = async { while places(&waiting.next().await.unwrap()).is_empty() {} };
        timeout(Duration::from_secs(10), heard).await.unwrap();
        lab.running.stop().await;
      }

      #[tokio::test]
      async fn it_greets_no_more_at_once_than_it_has_room_for() {
        const HOUR: Duration = Duration::from_secs(3600);
        let lab = Lab::start_with(HOUR).await;
        // Those that proved who they are take up no room.
        let mut feeds = Vec::new();
        for _ in 0..=HANDSHAKES {
          let talk = meet(lab.folder.path()).await.unwrap();
          feeds.push(talk.ask(&Question::Follow).await.unwrap());
        }
        let mut greeted = Vec::new();
        for _ in 0..HANDSHAKES {
          let mut line = lab.stranger().await;
          line.hear::<Signed>(QUESTION_LIMIT).await.unwrap();
          greeted.push(line);
        }
        let mut next = lab.stranger().await;
        // Another watcher on this thread greets those that came later, so this one had its turn too.
        let other = Lab::start().await;
        for _ in 0..HANDSHAKES {
          other.stranger().await.hear::<Signed>(QUESTION_LIMIT).await.unwrap();
        }
        let greeting = timeout(Duration::ZERO, next.stream.fill_buf()).await;
        assert!(greeting.is_err(), "{greeting:?}");
        // One that leaves makes room, and so does one that proves nothing.
        greeted.pop();
        next.hear::<Signed>(QUESTION_LIMIT).await.unwrap();
        let mut last = lab.stranger().await;
        let proof = Bytes::random().unwrap();
        let text = serde_json::to_string(&Question::Stop).unwrap();
        next
          .say(&Signed {
            proof,
            text,
          })
          .await
          .unwrap();
        last.hear::<Signed>(QUESTION_LIMIT).await.unwrap();
        other.running.stop().await;
        lab.running.stop().await;
      }

      #[tokio::test]
      async fn it_makes_room_again_after_programs_that_say_nothing() {
        let lab = Lab::start_with(Duration::from_secs(1)).await;
        let mut silent = Vec::new();
        for _ in 0..HANDSHAKES * 2 {
          silent.push(lab.stranger().await);
        }
        let greeted = async {
          // On a slow computer its own time can be over before it is greeted.
          while lab.stranger().await.hear::<Signed>(QUESTION_LIMIT).await.is_err() {}
        };
        timeout(Duration::from_secs(60), greeted).await.unwrap();
        lab.running.stop().await;
      }

      #[tokio::test]
      async fn it_sends_a_test_to_a_destination_that_is_there() {
        let lab = Lab::start().await;
        let Answer::Changed {
          result: Some(ChangeResult::Saved(saved)),
        } = lab.ask(&add("Hook")).await
        else {
          panic!("not saved");
        };
        let test = |destination| Question::Test {
          destination,
        };
        let answer = lab.ask(&test(saved.item)).await;
        assert!(matches!(
          answer,
          Answer::Tested {
            answer: Some(TestAnswer::Tested { .. })
          }
        ));
        let answer = lab.ask(&test(ItemId::random().unwrap())).await;
        assert_eq!(
          answer,
          Answer::Tested {
            answer: Some(TestAnswer::NoDestination)
          }
        );
        lab.running.stop().await;
      }

      #[tokio::test]
      async fn it_stops_when_mako_asks() {
        let mut lab = Lab::start().await;
        // It answers also when it was asked before and takes long to stop.
        for _ in 0..3 {
          let answer = timeout(Duration::from_secs(10), lab.ask(&Question::Stop)).await;
          assert_eq!(answer.unwrap(), Answer::Stopping);
        }
        lab.stopped.recv().await.unwrap();
      }
    }
  }
}
