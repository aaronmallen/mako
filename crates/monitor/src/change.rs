//! Sends changes and tests to the watcher, and finds out what came of them.

use std::{
  path::{Path, PathBuf},
  sync::{Arc, Mutex},
  time::Duration,
};

use mako_model::{
  ChangeId, ChangeResult, Edit, EditRefusal, Fate, Instruction, ItemId, PlaceId, Saved, TestAnswer, WatcherId, Watching,
};
use tokio::{
  sync::{Notify, mpsc, oneshot},
  time::{Instant, sleep, timeout},
};

use crate::{
  Monitor, Watcher, WatcherState,
  changes::lock,
  daemon::way::{self, Answer, Question},
};

/// How long Mako waits between two questions about a change whose answer got lost.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// How often Mako looks whether something has come.
const LOOK_EVERY: Duration = Duration::from_millis(25);
/// How long the watcher may take to save a change.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long the setup with a change may take to come after the answer.
const REPORT_PATIENCE: Duration = Duration::from_secs(5);
/// How long a test may take. The service at the other end has its own time to answer.
const TEST_PATIENCE: Duration = Duration::from_secs(30);

/// Asks at once what became of a change whose answer got lost, and does not wait for the next time.
#[derive(Clone, Debug, Default)]
pub struct AskNow(Arc<Notify>);

impl AskNow {
  pub fn ask(&self) {
    self.0.notify_one();
  }
}

/// A change on its way to the watcher. When this is dropped, Mako stops asking about it.
#[derive(Debug)]
pub struct Change {
  ask_now: AskNow,
  news: mpsc::UnboundedReceiver<ChangeNews>,
}

impl Change {
  pub fn ask_now(&self) -> AskNow {
    self.ask_now.clone()
  }

  /// Waits for what came of it. More news comes only after `ChangeNews::NoAnswer`.
  pub async fn next(&mut self) -> Option<ChangeNews> {
    self.news.recv().await
  }
}

/// What came of a change.
#[derive(Clone, Debug, PartialEq)]
pub enum ChangeNews {
  /// Too much happened at the watcher since, so it does not know any more whether it saved the change.
  CannotTell,
  /// It was saved after all, and somebody changed the item again since.
  MovedOn(Saved),
  /// It went out, and nobody knows yet whether it was saved. Mako asks as soon as it can, and more news follows.
  NoAnswer,
  /// The watcher does not run, so nothing changed.
  NotRunning,
  /// The answer got lost, and the watcher says that it never saved this.
  NotSaved,
  /// Nothing went out. This is how the watcher does.
  NotSent(WatcherState),
  Refused(EditRefusal),
  /// It is in force, and the setup that Mako shows has it.
  Saved(Saved),
  /// It is in force, but its report did not come in time, so the setup that Mako shows does not have it yet.
  SavedNotShown(Saved),
}

/// What the setup shows once a change is in it.
#[derive(Clone, Copy, Debug)]
enum Expected {
  Item,
  NoLost(ItemId),
  NoPlace(PlaceId),
}

impl Expected {
  const fn of(instruction: &Instruction) -> Self {
    match instruction {
      Instruction::DismissLost(id) => Self::NoLost(*id),
      Instruction::DismissOldPlace(id) => Self::NoPlace(*id),
      Instruction::Edit(Edit::Destination(_) | Edit::Outside(_) | Edit::Rule(_)) => Self::Item,
    }
  }

  fn is_in(self, watching: &Watching, saved: Saved) -> bool {
    match self {
      Self::Item => match (watching.setup.version_of(saved.item), saved.version) {
        (Some(there), Some(version)) => there >= version,
        (there, _) => there.is_none() && saved.version.is_none(),
      },
      Self::NoLost(id) => {
        let mut destinations = watching.destinations.iter();
        destinations.all(|health| health.destination != id || health.lost.is_none())
      }
      Self::NoPlace(id) => watching.old_places.iter().all(|place| place.id != id),
    }
  }
}

impl Monitor {
  /// Sends one change to the watcher. It fails at once while Mako cannot reach it, and nothing waits for later.
  pub fn change_watcher(&self, instruction: Instruction) -> Change {
    let folder = self.watcher_folder.get().cloned();
    change(
      folder,
      self.watcher.clone(),
      instruction,
      REPORT_PATIENCE,
      self.runtime.handle(),
    )
  }

  /// Sends a test to a destination of the watcher.
  pub fn send_test(&self, destination: ItemId) -> impl Future<Output = TestNews> + use<> {
    let (tell, told) = oneshot::channel();
    let test = test(self.watcher_folder.get().cloned(), self.watcher.clone(), destination);
    self.runtime.spawn(async move {
      let _ = tell.send(test.await);
    });
    async { told.await.unwrap_or(TestNews::NoAnswer) }
  }
}

/// A change that went out. It holds no secret.
struct Sent {
  /// How many changes the watcher had counted before this one.
  changes: u64,
  expected: Expected,
  folder: PathBuf,
  id: ChangeId,
  /// How long the report with the change may take.
  report_patience: Duration,
  watcher: Arc<Mutex<Watcher>>,
  /// The file that it went to.
  watcher_id: Option<WatcherId>,
}

impl Sent {
  /// Asks what became of the change until the watcher says it.
  async fn learn(&self, ask_now: &Notify) -> ChangeNews {
    loop {
      tokio::select! {
        () = ask_now.notified() => {}
        () = sleep(ASK_EVERY) => {}
      }
      let Ok(talk) = way::meet(&self.folder).await else {
        continue;
      };
      let question = Question::Fate {
        change: self.id,
      };
      let fate = match timeout(PATIENCE, talk.ask(&question)).await {
        Ok(Ok((
          Answer::Fate {
            fate,
          },
          _,
        ))) => fate,
        Ok(Ok(_)) => return ChangeNews::CannotTell,
        Ok(Err(_)) | Err(_) => continue,
      };
      return match fate {
        Fate::NotKnown {
          changes,
        } => {
          let now = shown_id(&self.watcher);
          not_known(changes, self.changes, now.is_some() && now == self.watcher_id)
        }
        Fate::NotRunning => continue,
        Fate::Saved {
          has_moved_on: true,
          saved,
        } => ChangeNews::MovedOn(saved),
        Fate::Saved {
          has_moved_on: false,
          saved,
        } => self.saved(saved).await,
      };
    }
  }

  async fn run(&self, instruction: Instruction, tell: &mpsc::UnboundedSender<ChangeNews>, ask_now: &Notify) {
    let Ok(talk) = way::meet(&self.folder).await else {
      let _ = tell.send(ChangeNews::NotSent(why_not(&self.watcher).await));
      return;
    };
    let question = Question::Change {
      change: self.id,
      instruction,
    };
    let news = match timeout(PATIENCE, talk.ask(&question)).await {
      Ok(Ok((
        Answer::Changed {
          result: Some(result),
        },
        _,
      ))) => match result {
        ChangeResult::NotRunning => ChangeNews::NotRunning,
        ChangeResult::Refused(why) => ChangeNews::Refused(why),
        ChangeResult::Saved(saved) => self.saved(saved).await,
      },
      // A newer watcher that cannot read the question did nothing with it.
      Ok(Ok((Answer::Unknown, _))) => ChangeNews::NotSent(WatcherState::MakoTooOld),
      Ok(Ok((
        Answer::Changed {
          result: None,
        },
        _,
      )))
      | Err(_)
      | Ok(Err(_)) => {
        let _ = tell.send(ChangeNews::NoAnswer);
        self.learn(ask_now).await
      }
      Ok(Ok(_)) => ChangeNews::CannotTell,
    };
    let _ = tell.send(news);
  }

  /// Waits until the setup that Mako shows has the change, but not for longer than a report may take.
  async fn saved(&self, saved: Saved) -> ChangeNews {
    let end = Instant::now() + self.report_patience;
    while Instant::now() < end {
      let is_there = {
        let watcher = lock(&self.watcher);
        let shown = watcher.shown().as_ref();
        shown.is_some_and(|shown| self.expected.is_in(&shown.watching, saved))
      };
      if is_there {
        return ChangeNews::Saved(saved);
      }
      sleep(LOOK_EVERY).await;
    }
    ChangeNews::SavedNotShown(saved)
  }
}

/// What came of a test.
#[derive(Clone, Debug, PartialEq)]
pub enum TestNews {
  Answer(TestAnswer),
  /// It may have gone out. Mako does not ask again.
  NoAnswer,
  /// Nothing went out. This is how the watcher does.
  NotSent(WatcherState),
}

/// Sends a change to the watcher in this folder, which follows `watcher`.
pub(crate) fn change(
  folder: Option<PathBuf>,
  watcher: Arc<Mutex<Watcher>>,
  instruction: Instruction,
  report_patience: Duration,
  runtime: &tokio::runtime::Handle,
) -> Change {
  let (tell, news) = mpsc::unbounded_channel();
  let ask_now = AskNow::default();
  match reach(folder.as_deref(), &watcher) {
    Err(state) => drop(tell.send(ChangeNews::NotSent(state))),
    Ok(folder) => {
      let shown = lock(&watcher).shown().clone();
      let sent = Sent {
        changes: shown.as_ref().map_or(0, |shown| shown.watching.changes),
        expected: Expected::of(&instruction),
        folder,
        id: ChangeId::random().expect("the system gives random numbers"),
        report_patience,
        watcher,
        watcher_id: shown.map(|shown| shown.watching.id),
      };
      let ask_now = ask_now.clone();
      runtime.spawn(async move {
        tokio::select! {
          () = sent.run(instruction, &tell, &ask_now.0) => {}
          // Nobody waits for it any more.
          () = tell.closed() => {}
        }
      });
    }
  }
  Change {
    ask_now,
    news,
  }
}

/// Sends a test to a destination of the watcher in this folder.
pub(crate) async fn test(folder: Option<PathBuf>, watcher: Arc<Mutex<Watcher>>, destination: ItemId) -> TestNews {
  let folder = match reach(folder.as_deref(), &watcher) {
    Ok(folder) => folder,
    Err(state) => return TestNews::NotSent(state),
  };
  let Ok(talk) = way::meet(&folder).await else {
    return TestNews::NotSent(why_not(&watcher).await);
  };
  let question = Question::Test {
    destination,
  };
  match timeout(TEST_PATIENCE, talk.ask(&question)).await {
    Ok(Ok((
      Answer::Tested {
        answer: Some(answer),
      },
      _,
    ))) => TestNews::Answer(answer),
    Ok(Ok((Answer::Unknown, _))) => TestNews::NotSent(WatcherState::MakoTooOld),
    _ => TestNews::NoAnswer,
  }
}

/// What the watcher said of a change that it does not know, which it had counted `before` changes before.
fn not_known(changes: u64, before: u64, is_same_watcher: bool) -> ChangeNews {
  let since = changes.checked_sub(before);
  let is_remembered = since.is_some_and(|since| since < Watching::REMEMBERED as u64);
  // Without that, the file was put aside, or the watcher forgot.
  if is_same_watcher && is_remembered {
    ChangeNews::NotSaved
  } else {
    ChangeNews::CannotTell
  }
}

/// The folder of the watcher, while Mako reaches it.
fn reach(folder: Option<&Path>, watcher: &Mutex<Watcher>) -> Result<PathBuf, WatcherState> {
  match (folder, lock(watcher).state()) {
    (Some(folder), WatcherState::Watching) => Ok(folder.to_path_buf()),
    (None, _) => Err(WatcherState::Connecting),
    (_, state) => Err(state.clone()),
  }
}

fn shown_id(watcher: &Mutex<Watcher>) -> Option<WatcherId> {
  lock(watcher).shown().as_ref().map(|shown| shown.watching.id)
}

/// Finds out why nothing could go to the watcher. The reason can come a moment later.
async fn why_not(watcher: &Mutex<Watcher>) -> WatcherState {
  let end = Instant::now() + ASK_EVERY;
  loop {
    let state = lock(watcher).state().clone();
    match state {
      WatcherState::Watching if Instant::now() >= end => return WatcherState::Connecting,
      WatcherState::Watching => sleep(LOOK_EVERY).await,
      state => return state,
    }
  }
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::{AtomicUsize, Ordering};

  use mako_model::{
    Condition, Destination, Field, ItemEdit, Problem, Rule, RuleHosts, RuleMetric, Secret, Sensor, Service, Starter,
    TestResult,
  };
  use mako_updater::Updater;
  use mako_watcher::{Running, StateFile};
  use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
  };

  use super::*;
  use crate::{daemon::way::Way, watcher};

  /// Only a test that hangs waits this long.
  const LONG: Duration = Duration::from_secs(60);

  /// A watcher that Mako follows, and a second way to it that can lose what goes through.
  struct Lab {
    connections: Arc<AtomicUsize>,
    folder: tempfile::TempDir,
    mode: Arc<Mutex<Mode>>,
    running: Running,
    watcher: Arc<Mutex<Watcher>>,
  }

  impl Lab {
    async fn start() -> Self {
      let folder = tempfile::tempdir().unwrap();
      let real = folder.path().join("real");
      std::fs::create_dir(&real).unwrap();
      let running = Running::start(StateFile::new(&real), Updater::new()).unwrap();
      let (stop, _) = mpsc::channel(1);
      tokio::spawn(Way::open(&real).await.unwrap().serve(running.handle(), stop));
      let watcher = Arc::<Mutex<Watcher>>::default();
      tokio::spawn(watcher::follow(
        real.clone(),
        Box::new(|| Ok(())),
        watcher.clone(),
        |_| {},
      ));
      let lab = Self {
        connections: Arc::default(),
        folder,
        mode: Arc::new(Mutex::new(Mode::Pass)),
        running,
        watcher,
      };
      lab.stand_between(&real).await;
      lab
        .until(|| *lab.watcher.lock().unwrap().state() == WatcherState::Watching)
        .await;
      lab
    }

    fn change(&self, instruction: Instruction) -> Change {
      let folder = Some(self.folder.path().join("between"));
      change(
        folder,
        self.watcher.clone(),
        instruction,
        LONG,
        &tokio::runtime::Handle::current(),
      )
    }

    fn set(&self, mode: Mode) {
      *self.mode.lock().unwrap() = mode;
    }

    /// Opens a way of its own in the folder `between`, with the secret of the watcher, and passes all on.
    async fn stand_between(&self, real: &Path) {
      let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
      let mut place: serde_json::Value =
        serde_json::from_slice(&std::fs::read(real.join("way.json")).unwrap()).unwrap();
      let upstream = place["port"].as_u64().unwrap();
      place["port"] = listener.local_addr().unwrap().port().into();
      let between = self.folder.path().join("between");
      std::fs::create_dir(&between).unwrap();
      mako_files::save(&between.join("way.json"), place.to_string().as_bytes()).unwrap();
      let (mode, connections) = (self.mode.clone(), self.connections.clone());
      tokio::spawn(async move {
        loop {
          let (mako, _) = listener.accept().await.unwrap();
          connections.fetch_add(1, Ordering::SeqCst);
          let watcher = TcpStream::connect(("127.0.0.1", u16::try_from(upstream).unwrap()))
            .await
            .unwrap();
          let mode = *mode.lock().unwrap();
          let (from_mako, to_mako) = mako.into_split();
          let (from_watcher, to_watcher) = watcher.into_split();
          tokio::spawn(pass(from_mako, to_watcher, (mode == Mode::LoseQuestion).then_some(2)));
          tokio::spawn(pass(from_watcher, to_mako, (mode == Mode::LoseAnswer).then_some(2)));
        }
      });
    }

    async fn until(&self, is_so: impl Fn() -> bool) {
      let until = async {
        while !is_so() {
          sleep(Duration::from_millis(10)).await;
        }
      };
      timeout(LONG, until).await.unwrap();
    }
  }

  /// What the stand-in between Mako and the watcher lets through.
  #[derive(Clone, Copy, Debug, PartialEq)]
  enum Mode {
    /// It drops what the watcher answers.
    LoseAnswer,
    /// It drops what Mako asks.
    LoseQuestion,
    Pass,
  }

  fn add(name: &str) -> Instruction {
    let service = Service::Webhook {
      address: Some(Secret::new("http://192.0.2.1/zq-hook")),
      header: None,
    };
    Instruction::Edit(Edit::Destination(ItemEdit::Add(Destination::new(name, service))))
  }

  async fn next(change: &mut Change) -> Option<ChangeNews> {
    timeout(LONG, change.next()).await.expect("no news came")
  }

  /// Passes lines on, and stops at the line with this number, which it drops.
  async fn pass(from: impl tokio::io::AsyncRead + Unpin, mut to: impl AsyncWriteExt + Unpin, stop: Option<usize>) {
    let mut lines = BufReader::new(from).lines();
    let mut number = 0;
    while let Ok(Some(line)) = lines.next_line().await {
      number += 1;
      if Some(number) == stop {
        return;
      }
      if to.write_all(format!("{line}\n").as_bytes()).await.is_err() {
        return;
      }
    }
  }

  mod change {
    use pretty_assertions::{assert_eq, assert_ne};

    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn it_adds_each_starter_once_when_two_take_all_at_once() {
      let lab = Lab::start().await;
      let take = || {
        let changes = Starter::ALL.map(|starter| {
          let edit = Edit::Rule(ItemEdit::Add(starter.rule(starter.name(), Vec::new())));
          lab.change(Instruction::Edit(edit))
        });
        async move {
          let mut news = Vec::new();
          for mut change in changes {
            news.push(next(&mut change).await.unwrap());
          }
          news
        }
      };
      let (one, other) = tokio::join!(take(), take());
      for (one, other) in one.iter().zip(&other) {
        let (saved, refused) = if matches!(one, ChangeNews::Saved(_)) {
          (one, other)
        } else {
          (other, one)
        };
        assert!(matches!(saved, ChangeNews::Saved(_)), "{saved:?}");
        let ChangeNews::Refused(EditRefusal::Check(error)) = refused else {
          panic!("{refused:?}");
        };
        assert_eq!((error.field, error.problem), (Field::Starter, Problem::Taken));
      }
      // Taking them again, as after a lost answer, adds none.
      let again = take().await;
      assert!(
        again.iter().all(|news| matches!(news, ChangeNews::Refused(_))),
        "{again:?}"
      );
      let rules = || {
        let watcher = lab.watcher.lock().unwrap().clone();
        watcher.shown().as_ref().map(|shown| shown.watching.setup.rules.len())
      };
      lab.until(|| rules() == Some(Starter::ALL.len())).await;
      lab.running.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_asks_what_became_of_a_change_whose_answer_got_lost() {
      for (mode, is_saved) in [(Mode::LoseAnswer, true), (Mode::LoseQuestion, false)] {
        let lab = Lab::start().await;
        lab.set(mode);
        let mut change = lab.change(add("Hook"));
        assert_eq!(next(&mut change).await, Some(ChangeNews::NoAnswer));
        lab.set(Mode::Pass);
        change.ask_now().ask();
        match next(&mut change).await {
          Some(ChangeNews::Saved(_)) if is_saved => {}
          Some(ChangeNews::NotSaved) if !is_saved => {}
          news => panic!("{mode:?}: {news:?}"),
        }
        assert_eq!(next(&mut change).await, None);
        lab.running.stop().await;
      }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_fails_at_once_without_a_watcher_and_keeps_nothing_for_later() {
      let lab = Lab::start().await;
      let runtime = tokio::runtime::Handle::current();
      let mut alone = change(None, lab.watcher.clone(), add("Hook"), LONG, &runtime);
      assert_eq!(
        next(&mut alone).await,
        Some(ChangeNews::NotSent(WatcherState::Connecting))
      );
      lab.watcher.lock().unwrap().state = WatcherState::Stopped;
      let mut stopped = lab.change(add("Hook"));
      assert_eq!(
        next(&mut stopped).await,
        Some(ChangeNews::NotSent(WatcherState::Stopped))
      );
      assert_eq!(lab.connections.load(Ordering::SeqCst), 0);
      lab.running.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_gives_the_answer_once_the_setup_has_the_change() {
      let lab = Lab::start().await;
      let Some(ChangeNews::Saved(saved)) = next(&mut lab.change(add("Hook"))).await else {
        panic!("not saved");
      };
      let watcher = lab.watcher.lock().unwrap().clone();
      let shown = watcher.shown().as_ref().unwrap();
      assert_eq!(shown.watching.setup.version_of(saved.item), saved.version);
      let remove = Instruction::Edit(Edit::Destination(ItemEdit::Remove {
        id: ItemId::random().unwrap(),
        rules: Vec::new(),
        version: 1,
      }));
      assert_eq!(
        next(&mut lab.change(remove)).await,
        Some(ChangeNews::Refused(EditRefusal::Moved(None)))
      );
      lab.running.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_saves_one_rule_of_each_condition() {
      let lab = Lab::start().await;
      let conditions = [
        Condition::AppTrouble,
        Condition::Disk {
          limit: 90.0,
        },
        Condition::HostDown {
          minutes: 5,
        },
        Condition::Metric {
          limit: 8.5,
          metric: RuleMetric::Load,
          minutes: 5,
        },
        Condition::Temperature {
          // 184 °F, which has decimals in °C.
          limit: 84.444,
          minutes: 1440,
          sensor: Sensor::Gpu,
        },
        Condition::Update,
      ];
      let rule = |name: &str, condition| {
        let rule = Rule::new(name, condition, RuleHosts::Every, Vec::new(), None);
        Instruction::Edit(Edit::Rule(ItemEdit::Add(rule)))
      };
      for (number, condition) in conditions.into_iter().enumerate() {
        let news = next(&mut lab.change(rule(&format!("Rule {number}"), condition))).await;
        assert!(matches!(news, Some(ChangeNews::Saved(_))), "{news:?}");
      }
      let watcher = lab.watcher.lock().unwrap().clone();
      let rules = &watcher.shown().as_ref().unwrap().watching.setup.rules;
      let there: Vec<_> = rules.iter().map(|rule| rule.value().condition()).collect();
      assert_eq!(there, conditions);
      let news = next(&mut lab.change(rule("RULE 1", Condition::Update))).await;
      assert!(matches!(news, Some(ChangeNews::Refused(_))), "{news:?}");
      lab.running.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_says_when_the_setup_does_not_show_a_saved_change_in_time() {
      let save = async |mode| {
        let lab = Lab::start().await;
        lab.set(mode);
        // Nobody brings this one up to date.
        let frozen = Arc::new(Mutex::new(lab.watcher.lock().unwrap().clone()));
        let runtime = tokio::runtime::Handle::current();
        let between = Some(lab.folder.path().join("between"));
        let mut change = change(between, frozen.clone(), add("Hook"), LOOK_EVERY, &runtime);
        if mode == Mode::LoseAnswer {
          assert_eq!(next(&mut change).await, Some(ChangeNews::NoAnswer));
          lab.set(Mode::Pass);
          change.ask_now().ask();
        }
        let news = next(&mut change).await;
        let Some(ChangeNews::SavedNotShown(saved)) = news else {
          panic!("{mode:?}: {news:?}");
        };
        assert_eq!(next(&mut change).await, None);
        let version = |watcher: &Mutex<Watcher>| {
          let watcher = watcher.lock().unwrap();
          watcher.shown().as_ref().unwrap().watching.setup.version_of(saved.item)
        };
        assert_eq!(version(&frozen), None);
        lab.until(|| version(&lab.watcher) == saved.version).await;
        let count = lab.watcher.lock().unwrap().shown().as_ref().unwrap().watching.changes;
        assert_eq!(count, 1);
        lab.running.stop().await;
      };
      tokio::join!(save(Mode::Pass), save(Mode::LoseAnswer));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_says_that_a_change_with_a_lost_answer_is_not_the_newest() {
      let lab = Lab::start().await;
      lab.set(Mode::LoseAnswer);
      let mut lost = lab.change(add("Hook"));
      assert_eq!(next(&mut lost).await, Some(ChangeNews::NoAnswer));
      let there = || {
        let watcher = lab.watcher.lock().unwrap().clone();
        let shown = watcher.shown().as_ref()?;
        let item = shown.watching.setup.destinations.first()?;
        Some((item.id(), item.version()))
      };
      lab.until(|| there().is_some()).await;
      let (id, version) = there().unwrap();
      // Another Mako changes it before this one hears what became of its own change.
      let Instruction::Edit(Edit::Destination(ItemEdit::Add(value))) = add("Other") else {
        unreachable!();
      };
      let replace = Instruction::Edit(Edit::Destination(ItemEdit::Replace {
        id,
        value,
        version,
      }));
      let real = Some(lab.folder.path().join("real"));
      let runtime = tokio::runtime::Handle::current();
      let news = next(&mut change(real, lab.watcher.clone(), replace, LONG, &runtime)).await;
      assert!(matches!(news, Some(ChangeNews::Saved(_))), "{news:?}");
      assert_ne!(there(), Some((id, version)));
      lab.set(Mode::Pass);
      lost.ask_now().ask();
      let first = Saved {
        item: id,
        version: Some(version),
      };
      assert_eq!(next(&mut lost).await, Some(ChangeNews::MovedOn(first)));
      assert_eq!(next(&mut lost).await, None);
      lab.running.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_stops_asking_once_nobody_waits() {
      let lab = Lab::start().await;
      lab.set(Mode::LoseQuestion);
      // The task that asks holds the only other copy of this one, for as long as it runs.
      let held = Arc::new(Mutex::new(lab.watcher.lock().unwrap().clone()));
      let between = Some(lab.folder.path().join("between"));
      let runtime = tokio::runtime::Handle::current();
      let mut change = change(between, held.clone(), add("Hook"), LONG, &runtime);
      assert_eq!(next(&mut change).await, Some(ChangeNews::NoAnswer));
      lab.until(|| lab.connections.load(Ordering::SeqCst) >= 3).await;
      assert_eq!(Arc::strong_count(&held), 2);
      drop(change);
      lab.until(|| Arc::strong_count(&held) == 1).await;
      lab.running.stop().await;
    }
  }

  mod not_known {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_says_not_saved_only_while_the_same_watcher_remembers() {
      let last = Watching::REMEMBERED as u64 - 1;
      assert_eq!(not_known(5 + last, 5, true), ChangeNews::NotSaved);
      assert_eq!(not_known(5 + last + 1, 5, true), ChangeNews::CannotTell);
      assert_eq!(not_known(4, 5, true), ChangeNews::CannotTell);
      assert_eq!(not_known(5, 5, false), ChangeNews::CannotTell);
    }
  }

  mod test {
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn it_gives_one_answer() {
      let lab = Lab::start().await;
      let between = || Some(lab.folder.path().join("between"));
      let nowhere = ItemId::random().unwrap();
      let answer = test(between(), lab.watcher.clone(), nowhere).await;
      assert_eq!(answer, TestNews::Answer(TestAnswer::NoDestination));
      lab.set(Mode::LoseAnswer);
      assert_eq!(test(between(), lab.watcher.clone(), nowhere).await, TestNews::NoAnswer);
      assert_eq!(
        test(None, lab.watcher.clone(), nowhere).await,
        TestNews::NotSent(WatcherState::Connecting)
      );
      lab.running.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_sends_a_test_that_every_mako_sees() {
      let lab = Lab::start().await;
      let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
      let port = server.local_addr().unwrap().port();
      tokio::spawn(async move {
        while let Ok((mut stream, _)) = server.accept().await {
          tokio::spawn(async move {
            let mut buffer = [0; 8192];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer).await;
            let _ = stream
              .write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n")
              .await;
          });
        }
      });
      let service = Service::Webhook {
        address: Some(Secret::new(format!("http://127.0.0.1:{port}/zq-hook"))),
        header: None,
      };
      let add = Instruction::Edit(Edit::Destination(ItemEdit::Add(Destination::new("Mine", service))));
      let Some(ChangeNews::Saved(saved)) = next(&mut lab.change(add)).await else {
        panic!("not saved");
      };
      let between = Some(lab.folder.path().join("between"));
      let answer = test(between, lab.watcher.clone(), saved.item).await;
      let TestNews::Answer(TestAnswer::Tested {
        result: TestResult::Arrived(204),
        ..
      }) = answer
      else {
        panic!("{answer:?}");
      };
      let seen = || {
        let watcher = lab.watcher.lock().unwrap().clone();
        let shown = watcher.shown().clone();
        shown.and_then(|shown| {
          let health = shown
            .watching
            .destinations
            .iter()
            .find(|health| health.destination == saved.item);
          health.and_then(|health| health.test)
        })
      };
      lab
        .until(|| seen().is_some_and(|test| test.result == Some(TestResult::Arrived(204))))
        .await;
      lab.running.stop().await;
    }
  }
}
