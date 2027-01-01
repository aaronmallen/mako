//! The watcher of this Mako, as the window sees it. Mako starts it when none runs, puts a newer one in the place of an
//! older one, and follows what it says.

use std::{
  io::ErrorKind,
  path::{Path, PathBuf},
  sync::{Arc, Mutex},
  time::Duration,
};

use getset::Getters;
use mako_model::{ShownSetup, Unusable, WatcherReport, Watching};
use mako_updater::{Updater, is_older};
use tokio::time::{Instant, timeout};

use crate::{
  changes::lock,
  daemon::way::{self, Answer, Question},
};

/// How long a watcher may take for its first report, or to say that it stops.
const ANSWER_PATIENCE: Duration = Duration::from_secs(10);
/// How long a watcher that Mako started may take before it answers.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long Mako waits before it starts a watcher once more that did not come.
const RETRY: Duration = Duration::from_secs(60);
const STEP: Duration = Duration::from_secs(1);

/// The setup that Mako last got from the watcher. Mako keeps it in memory alone.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
  /// When it came, by the clock of this computer, in milliseconds since 1970.
  pub at: i64,
  /// Whether the watcher may have moved on since.
  pub is_old: bool,
  pub watching: Arc<Watching>,
}

/// How Mako starts its watcher, as a program of its own that goes on after Mako.
pub type Start = Box<dyn Fn() -> std::io::Result<()> + Send + Sync>;

/// The watcher as the window shows it.
#[derive(Clone, Debug, Default, Getters, PartialEq)]
#[getset(get = "pub")]
pub struct Watcher {
  is_newer: bool,
  shown: Option<Shown>,
  pub(crate) state: WatcherState,
}

impl Watcher {
  /// A watcher as the window could see it, for a test of the window.
  pub const fn new(shown: Option<Shown>, state: WatcherState) -> Self {
    Self {
      is_newer: false,
      shown,
      state,
    }
  }

  /// Takes in what the watcher said.
  fn hear(&mut self, report: WatcherReport) {
    self.state = match report {
      WatcherReport::CannotRead(reason) => WatcherState::CannotRead(reason),
      WatcherReport::Stopped => WatcherState::Stopped,
      WatcherReport::Watching(watching) => {
        self.shown = Some(Shown {
          at: mako_model::now(),
          is_old: false,
          watching: Arc::new(*watching),
        });
        WatcherState::Watching
      }
    };
  }

  /// Takes in that Mako lost the watcher.
  fn lose(&mut self, state: WatcherState) {
    if let Some(shown) = &mut self.shown {
      shown.is_old = true;
    }
    self.state = state;
  }
}

/// How the watcher does, as far as this Mako can tell. The window has words for each.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum WatcherState {
  /// The watcher cannot use its file.
  CannotRead(Unusable),
  /// Mako has not heard from it yet.
  #[default]
  Connecting,
  /// A newer Mako started the watcher, and this one cannot read what it says.
  MakoTooOld,
  /// Mako cannot reach it, or start it.
  NoAnswer {
    /// The last contact, by the clock of this computer. It is nothing when there was none since Mako started.
    since: Option<i64>,
  },
  /// Its code failed.
  Stopped,
  /// It does its job, and Mako has its newest setup.
  Watching,
}

/// Keeps the watcher of this folder running and follows it, for as long as Mako runs.
pub(crate) async fn follow(
  folder: PathBuf,
  start: Start,
  watcher: Arc<Mutex<Watcher>>,
  received: impl Fn(&ShownSetup),
) {
  let mut since = None;
  // A watcher whose code failed gets one more start each time that Mako opens.
  let mut may_restart = true;
  let mut started: Option<Instant> = None;
  loop {
    let talk = way::meet(&folder).await;
    let (state, did_stop) = match talk {
      Ok(talk) if is_older(&talk.version, Updater::VERSION) => {
        log::info!("Mako puts its own watcher in the place of an older one");
        (None, stop(talk).await)
      }
      Ok(talk) => {
        let is_newer = is_older(Updater::VERSION, &talk.version);
        let before = since;
        let heard = hear(
          talk,
          &folder,
          &watcher,
          &mut since,
          &mut may_restart,
          is_newer,
          &received,
        )
        .await;
        if since != before {
          // It came, so the next one may start at once.
          started = None;
        }
        heard
      }
      Err(_) => (None, true),
    };
    if did_stop && started.is_none_or(|at| at.elapsed() >= RETRY) {
      match start() {
        Ok(()) => started = Some(Instant::now()),
        Err(error) => log::error!("cannot start the watcher: {error}"),
      }
    }
    let is_starting = started.is_some_and(|at| at.elapsed() < PATIENCE);
    let state = state.unwrap_or(if is_starting {
      WatcherState::Connecting
    } else {
      WatcherState::NoAnswer {
        since,
      }
    });
    lock(&watcher).lose(state);
    tokio::time::sleep(STEP).await;
  }
}

/// Asks a watcher to stop, and says whether it does.
pub(crate) async fn stop(talk: way::Talk) -> bool {
  let answer = timeout(ANSWER_PATIENCE, talk.ask(&Question::Stop)).await;
  matches!(answer, Ok(Ok((Answer::Stopping, _))))
}

/// Follows a watcher that runs until the connection ends. It gives what to show then, and whether the watcher stops.
async fn hear(
  talk: way::Talk,
  folder: &Path,
  watcher: &Mutex<Watcher>,
  since: &mut Option<i64>,
  may_restart: &mut bool,
  is_newer: bool,
  received: &impl Fn(&ShownSetup),
) -> (Option<WatcherState>, bool) {
  let is_too_new = |error: &std::io::Error| error.kind() == ErrorKind::InvalidData && is_newer;
  // The first report comes at once. The next ones come only when something changes.
  let (mut answer, mut talk) = match timeout(ANSWER_PATIENCE, talk.ask(&Question::Follow)).await {
    Ok(Err(error)) if is_too_new(&error) => return (Some(WatcherState::MakoTooOld), false),
    Ok(Err(_)) | Err(_) => return (None, false),
    Ok(Ok(first)) => first,
  };
  loop {
    let report = match answer {
      Answer::Report {
        report,
      } => report,
      // It does not know how to follow, so it is not one that this Mako can read.
      _ => return (Some(WatcherState::MakoTooOld), false),
    };
    *since = Some(mako_model::now());
    if report == WatcherReport::Stopped && std::mem::take(may_restart) {
      log::warn!("the watcher had stopped, and Mako starts it again");
      // The watcher only talks on the connection that follows it, and takes no other question there.
      let did_stop = match way::meet(folder).await {
        Ok(talk) => stop(talk).await,
        Err(_) => false,
      };
      return (None, did_stop);
    }
    if let WatcherReport::Watching(watching) = &report {
      received(&watching.setup);
    }
    {
      let mut current = lock(watcher);
      current.is_newer = is_newer;
      current.hear(report);
    }
    answer = match talk.next().await {
      Ok(answer) => answer,
      Err(error) if is_too_new(&error) => return (Some(WatcherState::MakoTooOld), false),
      Err(_) => return (None, false),
    };
  }
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::{AtomicUsize, Ordering};

  use mako_config::File;
  use mako_watcher::{Running, StateFile, call::Caller};
  use tokio::{sync::mpsc, time::timeout};

  use super::*;
  use crate::{
    daemon::{self, way::Way},
    monitor::tests::monitor::StandIn,
  };

  /// A settings file, a history and the folder of a watcher, with a way to start one in this process.
  struct Lab {
    folder: PathBuf,
    starts: Arc<AtomicUsize>,
    watcher: Arc<Mutex<Watcher>>,
    _temp: tempfile::TempDir,
  }

  impl Lab {
    fn new() -> Self {
      let temp = tempfile::tempdir().unwrap();
      let config = temp.path().join("config.toml");
      std::fs::write(
        &config,
        "[[hosts]]\nname = 'pi'\naddress = '127.0.0.1:9'\nsource = 'agent'\n",
      )
      .unwrap();
      Self {
        folder: temp.path().join("watcher"),
        starts: Arc::default(),
        watcher: Arc::default(),
        _temp: temp,
      }
    }

    fn follow(&self) {
      let (folder, starts) = (self.folder.clone(), self.starts.clone());
      let config = folder.with_file_name("config.toml");
      let history = folder.with_file_name("history.db");
      let start: Start = Box::new(move || {
        starts.fetch_add(1, Ordering::SeqCst);
        let (file, folder, history) = (
          File::new(Some(config.clone())).unwrap(),
          folder.clone(),
          history.clone(),
        );
        std::thread::spawn(move || {
          daemon::run_with(file, &folder, Arc::new(StandIn::default()), &history, Caller::new()).unwrap()
        });
        Ok(())
      });
      tokio::spawn(follow(self.folder.clone(), start, self.watcher.clone(), |_| {}));
    }

    async fn until(&self, state: &WatcherState) {
      let until = async {
        while lock(&self.watcher).state() != state {
          tokio::time::sleep(Duration::from_millis(20)).await;
        }
      };
      timeout(Duration::from_secs(20), until).await.unwrap();
    }
  }

  mod follow {
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test]
    async fn it_puts_its_own_watcher_in_the_place_of_an_older_one() {
      let lab = Lab::new();
      mako_files::rights::create_folder(&lab.folder).unwrap();
      let old = Running::start(StateFile::new(&lab.folder), Updater::new()).unwrap();
      let (stop, mut stopped) = mpsc::channel(1);
      let way = Way::open(&lab.folder).await.unwrap().with_version("0.0.1");
      tokio::spawn(way.serve(old.handle(), stop));
      lab.follow();
      timeout(Duration::from_secs(20), stopped.recv()).await.unwrap().unwrap();
      old.stop().await;
      lab.until(&WatcherState::Watching).await;
      assert_eq!(way::meet(&lab.folder).await.unwrap().version, Updater::VERSION);
      assert_eq!(lab.starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn it_starts_a_watcher_that_failed_only_once_more() {
      let lab = Lab::new();
      // It stays there when somebody asks it to stop, and says each time that it failed.
      let failed = way::stand_in::StandIn::start(&lab.folder).await;
      failed.show(WatcherReport::Stopped);
      let starts = lab.starts.clone();
      let start: Start = Box::new(move || {
        starts.fetch_add(1, Ordering::SeqCst);
        Ok(())
      });
      tokio::spawn(follow(lab.folder.clone(), start, lab.watcher.clone(), |_| {}));
      lab.until(&WatcherState::Stopped).await;
      let stop = serde_json::to_string(&Question::Stop).unwrap();
      let stops = failed.script().heard.iter().filter(|heard| **heard == stop).count();
      assert_eq!((stops, lab.starts.load(Ordering::SeqCst)), (1, 1));
    }

    #[tokio::test]
    async fn it_starts_the_watcher_again_once_it_is_gone() {
      let lab = Lab::new();
      lab.follow();
      let hosts = || {
        lock(&lab.watcher)
          .shown()
          .as_ref()
          .map(|shown| shown.watching.setup.hosts.len())
      };
      let has_host = async {
        while hosts() != Some(1) {
          tokio::time::sleep(Duration::from_millis(20)).await;
        }
      };
      timeout(Duration::from_secs(20), has_host).await.unwrap();
      assert_eq!(lock(&lab.watcher).state(), &WatcherState::Watching);
      let talk = way::meet(&lab.folder).await.unwrap();
      assert!(stop(talk).await);
      let again = async {
        while lab.starts.load(Ordering::SeqCst) < 2 {
          tokio::time::sleep(Duration::from_millis(20)).await;
        }
      };
      timeout(Duration::from_secs(20), again).await.unwrap();
      lab.until(&WatcherState::Watching).await;
      assert_eq!(lab.starts.load(Ordering::SeqCst), 2);
    }
  }

  mod hear {
    use pretty_assertions::assert_eq;

    use super::*;

    async fn hear(lab: &Lab, is_newer: bool) -> Option<WatcherState> {
      timeout(Duration::from_secs(20), hear_on(lab, is_newer)).await.unwrap()
    }

    /// Follows the watcher for as long as it stays.
    async fn hear_on(lab: &Lab, is_newer: bool) -> Option<WatcherState> {
      let talk = way::meet(&lab.folder).await.unwrap();
      let (mut since, mut may_restart) = (None, false);
      super::super::hear(
        talk,
        &lab.folder,
        &lab.watcher,
        &mut since,
        &mut may_restart,
        is_newer,
        &|_| {},
      )
      .await
      .0
    }

    /// Waits until Mako asked this watcher something.
    async fn until_asked(watcher: &way::stand_in::StandIn) {
      while watcher.script().heard.is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
      }
    }

    #[tokio::test]
    async fn it_gives_up_on_a_watcher_that_never_reports() {
      let lab = Lab::new();
      let watcher = way::stand_in::StandIn::start(&lab.folder).await;
      let quiet = async {
        until_asked(&watcher).await;
        // From here on nothing moves but the clock.
        tokio::time::pause();
      };
      let (state, ()) = tokio::join!(hear(&lab, true), quiet);
      assert_eq!(state, None);
    }

    #[tokio::test]
    async fn it_keeps_a_watcher_that_says_nothing_more_after_its_report() {
      let lab = Lab::new();
      let watcher = way::stand_in::StandIn::start(&lab.folder).await;
      let damaged = WatcherReport::CannotRead(Unusable::Damaged);
      watcher.show(damaged);
      let watch = async {
        let state = WatcherState::CannotRead(Unusable::Damaged);
        lab.until(&state).await;
        tokio::time::pause();
        tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
        tokio::time::resume();
        watcher.show(WatcherReport::Stopped);
        lab.until(&WatcherState::Stopped).await;
        assert_eq!(watcher.script().heard.len(), 1);
        watcher.leave();
      };
      tokio::join!(hear_on(&lab, false), watch);
    }

    #[tokio::test]
    async fn it_says_that_mako_is_too_old_only_for_a_first_report_of_a_newer_watcher() {
      let lab = Lab::new();
      let watcher = way::stand_in::StandIn::start(&lab.folder).await;
      watcher.show_odd(serde_json::json!({ "type": "report", "report": { "dreaming": {} } }));
      assert_eq!(hear(&lab, true).await, Some(WatcherState::MakoTooOld));
      assert_eq!(hear(&lab, false).await, None);
    }

    #[tokio::test]
    async fn it_says_that_nobody_answers_when_the_connection_ends_before_the_first_report() {
      let lab = Lab::new();
      let watcher = way::stand_in::StandIn::start(&lab.folder).await;
      let leave = async {
        until_asked(&watcher).await;
        watcher.leave();
      };
      let (state, ()) = tokio::join!(hear(&lab, true), leave);
      assert_eq!(state, None);
    }
  }

  mod stop {
    use super::*;

    #[tokio::test]
    async fn it_gives_up_on_a_watcher_that_does_not_answer() {
      let lab = Lab::new();
      let watcher = way::stand_in::StandIn::start(&lab.folder).await;
      watcher.script().reaction = way::stand_in::Reaction::Silent;
      let talk = way::meet(&lab.folder).await.unwrap();
      let quiet = async {
        while watcher.script().heard.is_empty() {
          tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // From here on nothing moves but the clock.
        tokio::time::pause();
      };
      let (did_stop, ()) = tokio::join!(timeout(Duration::from_secs(20), stop(talk)), quiet);
      assert_eq!(did_stop, Ok(false));
    }
  }
}
