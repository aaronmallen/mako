//! A watcher for the tests of other crates. It speaks the way as a real one does, and answers as a test tells it.

use std::{
  collections::VecDeque,
  path::Path,
  sync::{
    Arc, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering},
  },
};

use mako_model::{Bytes, WatcherReport};
use mako_updater::Updater;
use serde_json::Value;
use tokio::{net::TcpListener, sync::watch};

use super::{Answer, FILE, Greeting, Line, PATIENCE, Place, QUESTION_LIMIT, Question, Randoms, Step};

/// What the stand-in does with each question but `Follow`.
#[derive(Clone, Debug)]
pub enum Reaction {
  Say(Answer),
  /// It keeps the connection and never answers.
  Silent,
}

/// What a test tells the stand-in, and what it heard.
#[derive(Debug)]
pub struct Script {
  /// What it says to the next questions but `Follow`, one each, before it goes back to `reaction`.
  pub answers: VecDeque<Answer>,
  /// Each question as it came, in JSON.
  pub heard: Vec<String>,
  pub reaction: Reaction,
}

/// A watcher that listens in a folder, as a real one does.
pub struct StandIn {
  is_away: Arc<AtomicBool>,
  /// Goes up each time that it leaves, which ends each connection.
  leaves: watch::Sender<u64>,
  reports: watch::Sender<Option<Value>>,
  script: Arc<Mutex<Script>>,
}

impl StandIn {
  /// Listens in this folder. It says nothing to `Follow` until `show`, and answers `Stopping` to the rest.
  pub async fn start(folder: &Path) -> Self {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let secret = Bytes::random().unwrap();
    let place = Place {
      port: listener.local_addr().unwrap().port(),
      secret,
    };
    std::fs::create_dir_all(folder).unwrap();
    mako_files::save(&folder.join(FILE), &serde_json::to_vec(&place).unwrap()).unwrap();
    let script = Arc::new(Mutex::new(Script {
      answers: VecDeque::new(),
      heard: Vec::new(),
      reaction: Reaction::Say(Answer::Stopping),
    }));
    let (reports, _) = watch::channel(None);
    let (leaves, _) = watch::channel(0);
    let is_away = Arc::new(AtomicBool::new(false));
    let (shared, sender, left, away) = (script.clone(), reports.clone(), leaves.clone(), is_away.clone());
    tokio::spawn(async move {
      while let Ok((stream, _)) = listener.accept().await {
        if away.load(Ordering::SeqCst) {
          continue;
        }
        let (script, reports, mut left) = (shared.clone(), sender.subscribe(), left.subscribe());
        tokio::spawn(async move {
          tokio::select! {
            _ = answer(Line::new(stream, secret), &script, reports) => {}
            _ = left.changed() => {}
          }
        });
      }
    });
    Self {
      is_away,
      leaves,
      reports,
      script,
    }
  }

  /// Takes connections again.
  pub fn come_back(&self) {
    self.is_away.store(false, Ordering::SeqCst);
  }

  /// Ends each connection, and takes no new one until `come_back`.
  pub fn leave(&self) {
    self.is_away.store(true, Ordering::SeqCst);
    self.leaves.send_modify(|leaves| *leaves += 1);
  }

  pub fn script(&self) -> MutexGuard<'_, Script> {
    self.script.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Sends this report to each Mako that follows, now and when it comes later.
  pub fn show(&self, report: WatcherReport) {
    let answer = Answer::Report {
      report,
    };
    self.show_odd(serde_json::to_value(answer).unwrap());
  }

  /// Does as `show` with any answer, such as one that only a later version knows.
  pub fn show_odd(&self, answer: Value) {
    self.reports.send_replace(Some(answer));
  }
}

async fn answer(
  mut line: Line,
  script: &Mutex<Script>,
  mut reports: watch::Receiver<Option<Value>>,
) -> std::io::Result<()> {
  let randoms = Randoms {
    mako: line.hear(QUESTION_LIMIT).await?,
    watcher: Bytes::random().map_err(std::io::Error::other)?,
  };
  let greeting = Greeting {
    random: randoms.watcher,
    version: Updater::VERSION.into(),
  };
  line
    .say_signed(Step::Greeting, &randoms, serde_json::to_string(&greeting)?)
    .await?;
  let question = tokio::time::timeout(PATIENCE, line.hear_signed(Step::Question, &randoms, QUESTION_LIMIT)).await??;
  let is_follow = matches!(serde_json::from_str(&question), Ok(Question::Follow));
  let reaction = {
    let mut script = script.lock().unwrap_or_else(PoisonError::into_inner);
    script.heard.push(question.clone());
    let next = (!is_follow).then(|| script.answers.pop_front()).flatten();
    next.map_or_else(|| script.reaction.clone(), Reaction::Say)
  };
  if is_follow {
    loop {
      let report = reports.borrow_and_update().clone();
      if let Some(report) = report {
        line.say(&report).await?;
      }
      if reports.changed().await.is_err() {
        return Ok(());
      }
    }
  }
  match reaction {
    Reaction::Say(answer) => line.say(&answer).await,
    Reaction::Silent => std::future::pending().await,
  }
}
