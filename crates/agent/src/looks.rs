//! Looks at what this host is each hour, whether or not a Mako is connected.

use std::{
  collections::VecDeque,
  io::ErrorKind,
  path::{Path, PathBuf},
  sync::Arc,
  time::{Duration, Instant},
};

use mako_collector::inventory;
use mako_model::{Entry, Inventory, Look, Response};
use tokio::{sync::watch, task::JoinHandle};

use crate::{
  Error,
  change_log::{ChangeLog, Entries},
};

/// About how many bytes of the change log go into one message.
const CHANGES_CHUNK: usize = 256 * 1024;
/// How long to wait after a look that failed or that could not be saved.
const RETRY: Duration = Duration::from_secs(600);
/// How often to check the clock. A timer stands still while a computer sleeps, so one for an hour would come late.
const STEP: Duration = Duration::from_secs(5);

/// Why a look failed.
#[derive(Debug)]
struct Failure {
  /// For the log of the agent alone. It can name the state folder, and so the user.
  logged: String,
  /// For everyone who can reach the agent.
  told: String,
}

impl Failure {
  /// What went wrong with the change log. Others hear only what kind of error it was.
  fn new(what: &str, error: &Error) -> Self {
    let kind = match error {
      Error::Io(error) => error.kind(),
      Error::Persist(error) => error.error.kind(),
      _ => ErrorKind::Other,
    };
    Self {
      logged: format!("{what}: {error}"),
      told: format!("{what}: {kind}"),
    }
  }
}

impl From<String> for Failure {
  /// What went wrong with reading the host, which names no folder of the agent.
  fn from(reason: String) -> Self {
    Self {
      logged: reason.clone(),
      told: reason,
    }
  }
}

/// What the looks found so far.
#[derive(Clone, Debug, Default)]
pub struct Latest {
  /// Why the newest look failed, if it did.
  pub failure: Option<String>,
  pub look: Option<Arc<Look>>,
  /// The name of the newest entry in the change log.
  pub newest: Option<String>,
}

impl Latest {
  pub fn of(log: &ChangeLog) -> Self {
    Self {
      failure: None,
      look: log.look().cloned().map(Arc::new),
      newest: log.newest(),
    }
  }
}

/// The looks of this agent, for as long as anyone holds this.
#[derive(Clone, Debug)]
pub struct Looks {
  /// The folder with the change log.
  pub folder: PathBuf,
  pub latest: watch::Receiver<Latest>,
}

/// What one Mako hears about the looks and the change log.
pub struct News {
  /// The name of the last entry that this Mako has, if it asked for those after it and nobody reads them yet.
  asked: Option<Option<String>>,
  looks: Looks,
  /// The next part of the change log for this Mako. A disk can block, so a thread for that reads it, and only one at a
  /// time for each Mako.
  part: Option<JoinHandle<Part>>,
  /// The look that it got last.
  sent: Option<Arc<Look>>,
  waiting: VecDeque<Response>,
}

impl News {
  pub fn new(mut looks: Looks) -> Self {
    looks.latest.mark_changed();
    Self {
      asked: None,
      looks,
      part: None,
      sent: None,
      waiting: VecDeque::new(),
    }
  }

  /// Sends the entries after the one with this name, or all of them.
  pub fn ask(&mut self, after: Option<String>) {
    self.asked = Some(after);
  }

  /// The next message, or nothing when the agent stopped looking.
  pub async fn next(&mut self) -> Option<Response> {
    loop {
      if self.looks.latest.has_changed().ok()? {
        let latest = self.looks.latest.borrow_and_update().clone();
        self.waiting = self.compare(&latest).into();
        self.sent = latest.look.or(self.sent.take());
      }
      if let Some(response) = self.waiting.pop_front() {
        return Some(response);
      }
      if self.part.is_none()
        && let Some(after) = self.asked.take()
      {
        self.part = Some(self.find(after));
      }
      let part = async {
        match &mut self.part {
          None => std::future::pending().await,
          Some(part) => part.await,
        }
      };
      tokio::select! {
        biased;
        changed = self.looks.latest.changed() => {
          changed.ok()?;
          self.looks.latest.mark_changed();
        }
        part = part => {
          self.part = None;
          // It can have asked for something else meanwhile.
          if self.asked.is_none() {
            return Some(self.tell(part.unwrap_or_else(|error| Part::failed(std::io::Error::other(error)))));
          }
        }
      }
    }
  }

  /// Says what is new since the last look that this Mako got. The whole inventory goes out only when it changed.
  fn compare(&self, latest: &Latest) -> Vec<Response> {
    let newest = || latest.newest.clone();
    let look = latest.look.as_deref().and_then(|look| match self.sent.as_deref() {
      Some(sent) if sent == look && latest.failure.is_some() => None,
      Some(sent) if sent.inventory() == look.inventory() => Some(Response::Looked {
        at: look.at(),
        newest: newest(),
      }),
      _ => Some(Response::Look {
        look: Box::new(look.clone()),
        newest: newest(),
      }),
    });
    let failure = latest.failure.clone().map(|reason| Response::LookFailed {
      reason,
    });
    look.into_iter().chain(failure).collect()
  }

  /// Reads the first part after this entry. Nothing comes after the newest one, so that needs no look into the log.
  fn find(&self, after: Option<String>) -> JoinHandle<Part> {
    let folder = self.looks.folder.clone();
    let has_all = after.is_some() && after == self.looks.latest.borrow().newest;
    tokio::task::spawn_blocking(move || {
      if has_all {
        return Part::default();
      }
      ChangeLog::entries(&folder, after.as_deref()).map_or_else(Part::failed, Part::read)
    })
  }

  /// The message with this part. Unless it is the last, a thread reads the one after it.
  fn tell(&mut self, mut part: Part) -> Response {
    let failure = part.rest.failure.take().map(|error| {
      eprintln!("mako-agent: cannot read the change log: {error}");
      error.kind().to_string()
    });
    let is_last = part.entries.is_empty() || failure.is_some();
    if !is_last {
      self.part = Some(tokio::task::spawn_blocking(move || Part::read(part.rest)));
    }
    Response::Changes {
      entries: part.entries,
      failure,
      is_last,
    }
  }
}

/// Some entries of the change log, and where to read on.
#[derive(Default)]
struct Part {
  entries: Vec<Entry>,
  rest: Entries,
}

impl Part {
  fn failed(error: std::io::Error) -> Self {
    Self {
      entries: Vec::new(),
      rest: Entries::failed(error),
    }
  }

  fn read(mut rest: Entries) -> Self {
    Self {
      entries: rest.next_part(CHANGES_CHUNK),
      rest,
    }
  }
}

/// The thread that looks.
struct Watcher {
  folder: PathBuf,
  latest: watch::Sender<Latest>,
  log: Option<ChangeLog>,
  not_before: Option<Instant>,
}

impl Watcher {
  /// Says so once, and not again with each try.
  fn fail(&self, failure: Failure) {
    self.latest.send_if_modified(|latest| {
      let is_new = latest.failure.as_ref() != Some(&failure.told);
      if is_new {
        eprintln!("mako-agent: the look at this host failed: {}", failure.logged);
        latest.failure = Some(failure.told);
      }
      is_new
    });
  }

  /// Looks if that is due. It opens the log again and again, since the agent before this one may still hold it.
  fn step(&mut self, now: i64, read: &mut impl FnMut() -> Result<Inventory, String>) {
    if self.not_before.is_some_and(|not_before| Instant::now() < not_before) {
      return;
    }
    let log = match &mut self.log {
      Some(log) => log,
      log => match ChangeLog::open(&self.folder) {
        Ok(opened) => {
          self.latest.send_replace(Latest::of(&opened));
          log.insert(opened)
        }
        Err(error) => {
          self.fail(Failure::new("cannot open the change log", &error));
          return;
        }
      },
    };
    // A failed write can leave a new look in the log, so a retry does not ask how old that one is.
    if self.not_before.is_none() && !log.is_due(now) {
      return;
    }
    let result = read().map_err(Failure::from).and_then(|inventory| {
      let saved = log.push(mako_model::now().max(now), inventory);
      saved.map_err(|error| Failure::new("cannot save the change log", &error))
    });
    match result {
      Ok(()) => {
        self.not_before = None;
        self.latest.send_replace(Latest::of(log));
      }
      Err(failure) => {
        self.not_before = Some(Instant::now() + RETRY);
        self.fail(failure);
      }
    }
  }
}

/// Looks at this host from now on, in a thread of its own, and keeps what changed in this folder.
pub fn start(folder: &Path) -> Looks {
  start_with(folder, || inventory::read().map_err(|error| error.to_string()))
}

pub fn start_with(folder: &Path, mut read: impl FnMut() -> Result<Inventory, String> + Send + 'static) -> Looks {
  let (sender, latest) = watch::channel(Latest::default());
  let mut watcher = Watcher {
    folder: folder.into(),
    latest: sender,
    log: None,
    not_before: None,
  };
  std::thread::spawn(move || {
    while !watcher.latest.is_closed() {
      watcher.step(mako_model::now(), &mut read);
      std::thread::sleep(STEP);
    }
  });
  Looks {
    folder: folder.into(),
    latest,
  }
}

/// Forgets the last look, for an agent that takes none. It tries until that works, or a later agent would tell what
/// changed meanwhile.
pub fn turn_off(folder: &Path) {
  let folder = folder.to_owned();
  let mut told = false;
  std::thread::spawn(move || {
    while let Err(error) = ChangeLog::turn_off(&folder) {
      if !std::mem::replace(&mut told, true) {
        eprintln!("mako-agent: cannot forget the last look, and will try again: {error}");
      }
      std::thread::sleep(STEP);
    }
  });
}

#[cfg(test)]
mod tests {
  use super::*;

  mod failure {
    use super::*;

    mod new {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_tells_others_no_path() {
        let text = "/home/ann/changes.jsonl belongs to another user";
        let error = std::io::Error::new(ErrorKind::PermissionDenied, text);
        let failure = Failure::new("cannot open the change log", &error.into());
        assert_eq!(failure.told, "cannot open the change log: permission denied");
        assert!(failure.logged.contains(text));
      }
    }
  }

  mod news {
    use super::*;

    mod next {
      use pretty_assertions::assert_eq;

      use super::*;

      const LOG: &str = "changes.jsonl";

      /// The names of the entries in the next message, and whether the agent could read them.
      async fn hear(news: &mut News) -> (Vec<String>, bool) {
        match news.next().await {
          Some(Response::Changes {
            entries,
            failure,
            ..
          }) => (
            entries.iter().map(|entry| entry.id().clone()).collect(),
            failure.is_none(),
          ),
          other => panic!("{other:?}"),
        }
      }

      /// The news from a folder where the newest entry has this name.
      fn news(folder: &Path, newest: &str) -> (News, watch::Sender<Latest>) {
        let (sender, latest) = watch::channel(Latest {
          newest: Some(newest.into()),
          ..Latest::default()
        });
        let news = News::new(Looks {
          folder: folder.into(),
          latest,
        });
        (news, sender)
      }

      #[cfg(unix)]
      #[tokio::test]
      async fn it_holds_up_nothing_else_while_a_disk_blocks() {
        use futures_util::FutureExt;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(LOG);
        // Whoever opens a pipe to read it waits for one who writes.
        let made = std::process::Command::new("mkfifo").arg(&path).status().unwrap();
        assert!(made.success());
        let (mut news, _sender) = news(folder.path(), "a1-2");
        news.ask(None);
        assert!(hear(&mut news).now_or_never().is_none());
        // It leaves and asks again. The first reading goes on, and only the second counts.
        news.ask(Some("a1-1".into()));
        assert!(hear(&mut news).now_or_never().is_none());
        let lines: String = ["a1-1", "a1-2"]
          .map(|id| {
            let entry = Entry::new(mako_model::EntryKind::Changes, 1, 2).with_id(id.into());
            serde_json::to_string(&entry).unwrap() + "\n"
          })
          .concat();
        std::fs::write(&path, &lines).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, &lines).unwrap();
        assert_eq!(hear(&mut news).await, (vec!["a1-2".into()], true));
        assert_eq!(hear(&mut news).await, (Vec::new(), true));
      }

      #[tokio::test]
      async fn it_reads_no_log_for_a_mako_that_has_all() {
        let folder = tempfile::tempdir().unwrap();
        // Nobody can read a folder as a file.
        std::fs::create_dir(folder.path().join(LOG)).unwrap();
        let (mut news, _sender) = news(folder.path(), "a1-2");
        news.ask(Some("a1-2".into()));
        assert_eq!(hear(&mut news).await, (Vec::new(), true));
        news.ask(Some("a1-1".into()));
        assert_eq!(hear(&mut news).await, (Vec::new(), false));
      }

      #[tokio::test]
      async fn it_tells_others_no_path() {
        let folder = tempfile::tempdir().unwrap();
        let (_sender, latest) = watch::channel(Latest::default());
        let mut news = News::new(Looks {
          folder: folder.path().into(),
          latest,
        });
        let text = format!("{} is gone", folder.path().display());
        news.part = Some(tokio::task::spawn_blocking(|| {
          Part::failed(std::io::Error::other(text))
        }));
        let Some(Response::Changes {
          failure: Some(failure),
          ..
        }) = news.next().await
        else {
          panic!("no failure");
        };
        assert!(!failure.contains(folder.path().to_str().unwrap()), "{failure}");
      }
    }
  }

  mod watcher {
    use super::*;

    mod step {
      use pretty_assertions::assert_eq;

      use super::*;

      const HOUR: i64 = 3_600_000;

      fn watcher(folder: &Path) -> (Watcher, watch::Receiver<Latest>) {
        let (latest, receiver) = watch::channel(Latest::default());
        let watcher = Watcher {
          folder: folder.into(),
          latest,
          log: None,
          not_before: None,
        };
        (watcher, receiver)
      }

      #[test]
      fn it_looks_again_ten_minutes_after_a_write_that_failed() {
        let start = mako_model::now();
        for (name, has_looked) in [("changes.jsonl", false), ("inventory.json", true)] {
          let folder = tempfile::tempdir().unwrap();
          let (path, aside) = (folder.path().join(name), folder.path().join("aside"));
          let mut looks = 0;
          let mut read = || {
            looks += 1;
            Ok(Inventory::default())
          };
          let (mut watcher, receiver) = watcher(folder.path());
          let mut log = ChangeLog::open(folder.path()).unwrap();
          if has_looked {
            log.push(start, Inventory::default()).unwrap();
            std::fs::rename(&path, &aside).unwrap();
          }
          watcher.log = Some(log);
          // Nobody can write to a folder as to a file.
          std::fs::create_dir(&path).unwrap();
          watcher.step(start + 2 * HOUR, &mut read);
          assert!(receiver.borrow().failure.is_some(), "{name}");
          assert!(watcher.not_before.unwrap() <= Instant::now() + RETRY);
          std::fs::remove_dir(&path).unwrap();
          if has_looked {
            std::fs::rename(&aside, &path).unwrap();
          }
          watcher.not_before = Some(Instant::now());
          for minutes in [10, 11] {
            watcher.step(start + 2 * HOUR + minutes * 60_000, &mut read);
          }
          assert_eq!(receiver.borrow().failure, None);
          assert_eq!(looks, 2, "{name}");
        }
      }

      #[test]
      fn it_looks_when_due_and_not_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let mut looks = 0;
        let mut read = || {
          looks += 1;
          Ok(Inventory::default())
        };
        let start = mako_model::now();
        let (mut first, _receiver) = watcher(folder.path());
        first.step(start, &mut read);
        first.step(start + HOUR / 2, &mut read);
        drop(first);
        let (mut second, receiver) = watcher(folder.path());
        second.step(start + HOUR / 2, &mut read);
        assert!(receiver.borrow().look.is_some());
        // The computer slept, and wakes hours later.
        second.step(start + 9 * HOUR, &mut read);
        second.step(start + 9 * HOUR + 1000, &mut read);
        assert_eq!(looks, 2);
      }

      #[test]
      fn it_waits_after_a_failure_and_keeps_the_last_look() {
        let folder = tempfile::tempdir().unwrap();
        let (mut watcher, receiver) = watcher(folder.path());
        let start = mako_model::now();
        watcher.step(start, &mut || Ok(Inventory::default()));
        watcher.step(start + 2 * HOUR, &mut || Err("no".into()));
        watcher.step(start + 2 * HOUR, &mut || panic!("it looked again at once"));
        assert_eq!(receiver.borrow().failure.as_deref(), Some("no"));
        assert!(receiver.borrow().look.is_some());
        watcher.not_before = None;
        watcher.step(start + 2 * HOUR, &mut || Ok(Inventory::default()));
        assert_eq!(receiver.borrow().failure, None);
      }
    }
  }
}
