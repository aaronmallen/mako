//! The watcher as it runs, on a thread of its own. Neither a slow disk nor a fault in here holds up the rest of the
//! program.

use std::{
  future::pending,
  panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
  pin::pin,
  sync::Arc,
  time::Duration,
};

use mako_model::{
  AlertId, ChangeId, ChangeResult, Fate, Instruction, Item, ItemId, Pings, PlaceId, Secret, Setup, TestAnswer,
  WatchedHost, WatcherReport,
};
use mako_updater::Updater;
use tokio::{
  sync::{
    mpsc::{self, UnboundedReceiver, UnboundedSender},
    oneshot, watch,
  },
  task::{JoinError, JoinSet},
  time::{Instant, MissedTickBehavior, interval, timeout},
};

use crate::{Hosts, Now, Storage, Watcher, call::Caller, message::Outcome, newest, outside};

/// How long a message that is on its way may take when the watcher stops. The answer that comes later is lost, and the
/// message then goes out once more after the next start.
const PARTING: Duration = Duration::from_secs(5);
const SECOND: Duration = Duration::from_secs(1);

/// The way to a watcher, for each Mako that is connected.
#[derive(Clone)]
pub struct Handle {
  orders: UnboundedSender<Order>,
  reports: watch::Sender<Arc<WatcherReport>>,
}

impl Handle {
  /// Asks for a change, which happens also when nobody waits for its result. The watcher looks at `may_ask` right before
  /// it saves the change. If that says no, nothing changes and there is no result.
  pub fn change(
    &self,
    change: ChangeId,
    instruction: Instruction,
    may_ask: MayAsk,
  ) -> impl Future<Output = Option<ChangeResult>> + use<> {
    let (answer, result) = oneshot::channel();
    let _ = self.orders.send(Order::Change {
      answer,
      change,
      instruction,
      may_ask,
    });
    // A watcher that does not run drops the order, and the way for the answer with it.
    async { result.await.unwrap_or(Some(ChangeResult::NotRunning)) }
  }

  /// Asks what became of a change. One that is still being saved gets the answer once that is done, since the watcher
  /// does one thing after the other.
  pub fn fate(&self, change: ChangeId) -> impl Future<Output = Fate> + use<> {
    let (answer, fate) = oneshot::channel();
    let _ = self.orders.send(Order::Fate {
      answer,
      change,
    });
    async { fate.await.unwrap_or(Fate::NotRunning) }
  }

  /// Hears how the watcher does: at once, and with each change after that, once a second at most.
  pub fn follow(&self) -> watch::Receiver<Arc<WatcherReport>> {
    let mut reports = self.reports.subscribe();
    if self.orders.send(Order::Report).is_err() {
      // It does not run, and what it said last still holds.
      reports.mark_changed();
    }
    reports
  }

  /// Watches these hosts from now on, the hosts of Mako.
  pub fn set_hosts(&self, hosts: Vec<Item<WatchedHost>>) {
    let _ = self.orders.send(Order::Hosts(hosts));
  }

  /// Asks for a test of a destination, which goes on also when nobody waits for its result. The watcher looks at `may_ask`
  /// before the test goes out. If that says no, none does and there is no result.
  pub fn test(&self, destination: ItemId, may_ask: MayAsk) -> impl Future<Output = Option<TestAnswer>> + use<> {
    let (answer, result) = oneshot::channel();
    let _ = self.orders.send(Order::Test {
      answer,
      destination,
      may_ask,
    });
    async { result.await.unwrap_or(Some(TestAnswer::NotRunning)) }
  }
}

/// Whether the Mako that asks may still ask, at the moment of the call.
pub type MayAsk = Box<dyn Fn() -> bool + Send>;

/// A watcher that runs until `stop`, or until this and each handle are gone.
pub struct Running {
  /// It ends when the thread does.
  ended: oneshot::Receiver<()>,
  handle: Handle,
}

impl Running {
  /// Starts the watcher from its file. The caller has to hold the folder of that file alone. `updater` finds the newest
  /// agent.
  pub fn start(storage: impl Storage + 'static, updater: Updater) -> std::io::Result<Self> {
    let clock = Clock::new();
    let (orders, ordered) = mpsc::unbounded_channel();
    let (alive, ended) = oneshot::channel();
    let watcher = Watcher::open(storage, clock.now());
    let report = match &watcher {
      Err(reason) => WatcherReport::CannotRead(*reason),
      Ok(watcher) => watcher.report_on(clock.now(), Pings::default()),
    };
    let reports = watch::Sender::new(Arc::new(report));
    if let Ok(watcher) = watcher {
      let setup = watcher.setup();
      log::info!(
        "the watcher is on, with hosts: {}, rules: {}, destinations: {}",
        setup.hosts.len(),
        setup.rules.len(),
        setup.destinations.len()
      );
      let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
      let tell = reports.clone();
      let run = move || {
        let work = work(watcher, clock, ordered, &tell, updater);
        let result = catch_unwind(AssertUnwindSafe(|| runtime.block_on(work)));
        // This ends all that the watcher started, such as the calls to the outside address.
        runtime.shutdown_background();
        if result.is_err() {
          log::error!("the watcher failed and has stopped. Open Mako again to go on");
          tell.send_replace(Arc::new(WatcherReport::Stopped));
        }
        drop(alive);
      };
      std::thread::Builder::new().name("watcher".into()).spawn(run)?;
    }
    Ok(Self {
      ended,
      handle: Handle {
        orders,
        reports,
      },
    })
  }

  pub fn handle(&self) -> Handle {
    self.handle.clone()
  }

  /// Saves all that is open, and returns once the watcher needs its file no more.
  pub async fn stop(self) {
    let _ = self.handle.orders.send(Order::Stop);
    let _ = self.ended.await;
  }
}

#[derive(Clone, Copy)]
struct Clock(Instant);

impl Clock {
  fn new() -> Self {
    Self(Instant::now())
  }

  fn now(self) -> Now {
    Now {
      steady: self.0.elapsed(),
      wall: mako_model::now(),
    }
  }
}

enum Order {
  Change {
    answer: oneshot::Sender<Option<ChangeResult>>,
    change: ChangeId,
    instruction: Instruction,
    may_ask: MayAsk,
  },
  Fate {
    answer: oneshot::Sender<Fate>,
    change: ChangeId,
  },
  Hosts(Vec<Item<WatchedHost>>),
  /// Somebody new wants to hear how the watcher does.
  Report,
  Stop,
  Test {
    answer: oneshot::Sender<Option<TestAnswer>>,
    destination: ItemId,
    may_ask: MayAsk,
  },
}

/// Whether two reports say the same, apart from when they say it.
fn is_same(last: &WatcherReport, next: &WatcherReport) -> bool {
  match (last, next) {
    (WatcherReport::Watching(last), WatcherReport::Watching(next)) => {
      let mut last = last.clone();
      last.now = next.now;
      last == *next
    }
    _ => last == next,
  }
}

fn outside_address(setup: &Setup) -> Option<Secret> {
  setup.outside.as_ref().map(|item| item.value().address.clone())
}

/// Passes a failure on in place of a result, so that the watcher never goes on with a part missing.
fn unless_failed<T>(result: Result<T, JoinError>) -> T {
  result.unwrap_or_else(|error| resume_unwind(error.into_panic()))
}

async fn work(
  mut watcher: Watcher,
  clock: Clock,
  mut orders: UnboundedReceiver<Order>,
  reports: &watch::Sender<Arc<WatcherReport>>,
  updater: Updater,
) {
  let caller = Arc::new(Caller::new());
  let mut hosts = Hosts::default();
  hosts.set(&watcher.alerts().covered());
  let (set_address, address) = watch::channel(outside_address(watcher.setup()));
  let (stepped, has_stepped) = watch::channel(Instant::now());
  let (pings, has_called) = watch::channel(Pings::default());
  let (set_needs_newest, needs_newest) = watch::channel(watcher.alerts().needs_newest());
  let (found, mut newest) = watch::channel(None);
  // These are no tasks of their own, so a failure in one of them stops the whole watcher.
  let mut calls = pin!(outside::follow(address, has_stepped, pings, mako_model::now));
  let mut looks = pin!(async {
    newest::follow(updater, needs_newest, found).await;
    // It ends at once in a build that cannot look for a release.
    pending::<()>().await;
  });
  let mut sends: JoinSet<(PlaceId, Outcome)> = JoinSet::new();
  // The tests that are under way, and who waits for each. Two Makos can wait for one test.
  let mut tests: Vec<(ItemId, AlertId, oneshot::Sender<Option<TestAnswer>>)> = Vec::new();
  let mut seconds = interval(SECOND);
  seconds.set_missed_tick_behavior(MissedTickBehavior::Delay);
  loop {
    let mut tells = false;
    let has_news = tokio::select! {
      _ = seconds.tick() => {
        tells = reports.receiver_count() > 0;
        true
      }
      (host, report) = hosts.next() => watcher.report(clock.now(), host, report),
      Some(sent) = sends.join_next() => {
        let (place, outcome) = unless_failed(sent);
        watcher.done(clock.now(), place, outcome);
        true
      }
      () = &mut calls => false,
      () = &mut looks => false,
      Ok(()) = newest.changed() => {
        if let Some(version) = newest.borrow_and_update().clone() {
          watcher.set_newest(version);
        }
        false
      }
      order = orders.recv() => match order {
        Some(Order::Change { answer, change, instruction, may_ask }) => {
          let result = may_ask().then(|| watcher.change(clock.now(), change, instruction));
          // The Mako may be gone.
          let _ = answer.send(result);
          hosts.set(&watcher.alerts().covered());
          set_address.send_replace(outside_address(watcher.setup()));
          set_needs_newest.send_replace(watcher.alerts().needs_newest());
          true
        }
        Some(Order::Fate { answer, change }) => {
          let _ = answer.send(watcher.fate(change));
          false
        }
        Some(Order::Hosts(new)) => {
          watcher.set_hosts(clock.now(), &new);
          hosts.set(&watcher.alerts().covered());
          set_needs_newest.send_replace(watcher.alerts().needs_newest());
          true
        }
        Some(Order::Report) => {
          let report = watcher.report_on(clock.now(), *has_called.borrow());
          reports.send_replace(Arc::new(report));
          false
        }
        Some(Order::Test { answer, destination, may_ask }) => {
          match may_ask().then(|| watcher.test(clock.now(), destination)) {
            Some(Some(test)) => tests.push((destination, test, answer)),
            Some(None) => {
              let _ = answer.send(Some(TestAnswer::NoDestination));
            }
            None => {
              let _ = answer.send(None);
            }
          }
          true
        }
        Some(Order::Stop) | None => break,
      },
    };
    if !has_news {
      continue;
    }
    for job in watcher.step(clock.now()) {
      let caller = caller.clone();
      sends.spawn(async move { (job.place, job.send(&caller, mako_model::now()).await) });
    }
    stepped.send_replace(Instant::now());
    for (destination, test, answer) in std::mem::take(&mut tests) {
      match watcher.test_answer(clock.now(), destination, test) {
        Some(result) => {
          let _ = answer.send(Some(result));
        }
        None => tests.push((destination, test, answer)),
      }
    }
    if tells {
      let report = watcher.report_on(clock.now(), *has_called.borrow());
      reports.send_if_modified(|last| {
        let is_new = !is_same(last, &report);
        if is_new {
          *last = Arc::new(report);
        }
        is_new
      });
    }
  }
  let answers = async {
    while let Some(sent) = sends.join_next().await {
      let (place, outcome) = unless_failed(sent);
      watcher.done(clock.now(), place, outcome);
    }
  };
  let _ = timeout(PARTING, answers).await;
  watcher.save(clock.now());
}

#[cfg(test)]
mod tests {
  use super::*;

  /// It cannot look for a release, so no test calls anybody for one.
  fn updater() -> Updater {
    Updater::custom("http://127.0.0.1:9", "", "nowhere")
  }

  mod running {
    use super::*;

    mod start {
      use std::{
        io::Result,
        sync::{LazyLock, Mutex},
      };

      use mako_model::Unusable;
      use mako_stand_in::{Reply, Site, leaks};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{StateFile, recorder::LINES};

      /// A disk whose code fails after so many saves.
      struct Broken {
        file: StateFile,
        saves: Mutex<usize>,
      }

      impl Storage for Broken {
        fn read(&self) -> Result<Option<Vec<u8>>> {
          self.file.read()
        }

        fn write(&self, contents: &[u8]) -> Result<()> {
          let mut saves = self.saves.lock().unwrap();
          *saves = saves.checked_sub(1).expect("nobody planned this");
          self.file.write(contents)
        }
      }

      async fn report(running: &Running) -> Arc<WatcherReport> {
        let mut reports = running.handle().follow();
        reports.changed().await.unwrap();
        reports.borrow().clone()
      }

      #[tokio::test]
      async fn it_says_how_many_it_watches_and_no_names() {
        LazyLock::force(&LINES);
        let folder = tempfile::tempdir().unwrap();
        let mut contents = serde_json::json!({ "format": 1, "id": "0".repeat(32), "setup": leaks::setup() });
        // It may not look for a made-up host or service.
        for list in ["destinations", "hosts"] {
          contents["setup"][list] = serde_json::json!([]);
        }
        contents["setup"]["outside"] = serde_json::Value::Null;
        for rule in contents["setup"]["rules"].as_array_mut().unwrap() {
          rule["value"]["destinations"] = serde_json::json!([]);
        }
        let rules = contents["setup"]["rules"].as_array().unwrap().len();
        StateFile::new(folder.path())
          .write(contents.to_string().as_bytes())
          .unwrap();
        let running = Running::start(StateFile::new(folder.path()), updater()).unwrap();
        let report = report(&running).await;
        assert!(matches!(&*report, WatcherReport::Watching(watching) if watching.can_write));
        running.stop().await;
        let line = format!("the watcher is on, with hosts: 0, rules: {rules}, destinations: 0");
        assert!(LINES.text().contains(&line), "{}", LINES.text());
        assert_eq!(leaks::find(LINES.text().as_bytes()), Default::default());
      }

      #[tokio::test]
      async fn it_says_why_it_does_not_run() {
        let folder = tempfile::tempdir().unwrap();
        StateFile::new(folder.path()).write(b"{").unwrap();
        let running = Running::start(StateFile::new(folder.path()), updater()).unwrap();
        assert_eq!(*report(&running).await, WatcherReport::CannotRead(Unusable::Damaged));
        running.stop().await;
      }

      #[tokio::test]
      async fn it_stops_whole_when_its_code_fails() {
        let site = Site::http();
        site.answer([Reply::status(200)]);
        let folder = tempfile::tempdir().unwrap();
        let outside = serde_json::json!({
          "id": "1".repeat(16),
          "value": { "address": site.url() },
          "version": 1,
        });
        let setup = serde_json::json!({ "outside": outside });
        let contents = serde_json::json!({ "format": 1, "id": "0".repeat(32), "setup": setup });
        StateFile::new(folder.path())
          .write(contents.to_string().as_bytes())
          .unwrap();
        // The first step saves the file in its newest form.
        let storage = Broken {
          file: StateFile::new(folder.path()),
          saves: Mutex::new(0),
        };
        let mut running = Running::start(storage, updater()).unwrap();
        // Its thread is gone, and with it all that called somebody.
        assert!((&mut running.ended).await.is_err());
        assert_eq!(*report(&running).await, WatcherReport::Stopped);
      }
    }

    mod change {
      use mako_model::{Destination, Edit, ItemEdit, Secret, Service};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::StateFile;

      #[tokio::test]
      async fn it_changes_nothing_for_a_mako_that_may_not_ask_any_more() {
        let folder = tempfile::tempdir().unwrap();
        let running = Running::start(StateFile::new(folder.path()), updater()).unwrap();
        let add = |name: &str| {
          let service = Service::Webhook {
            address: Some(Secret::new("http://127.0.0.1:9")),
            header: None,
          };
          Instruction::Edit(Edit::Destination(ItemEdit::Add(Destination::new(name, service))))
        };
        let id = || ChangeId::random().unwrap();
        let handle = running.handle();
        assert_eq!(handle.change(id(), add("one"), Box::new(|| false)).await, None);
        // Nobody waits for this one, and it happens all the same.
        drop(handle.change(id(), add("two"), Box::new(|| true)));
        running.stop().await;
        let watcher = Watcher::open(StateFile::new(folder.path()), Now::default()).unwrap();
        let places = watcher.setup().destinations.iter();
        assert_eq!(
          places.map(|place| place.value().name().as_str()).collect::<Vec<_>>(),
          ["two"]
        );
        let late = handle.change(id(), add("three"), Box::new(|| true)).await;
        assert_eq!(late, Some(ChangeResult::NotRunning));
      }
    }

    mod stop {
      use mako_model::{
        Cause, Condition, Destination, Edit, HostSource, ItemEdit, ItemId, Rule, RuleHosts, Secret, Service,
        WatchedHost,
      };
      use mako_stand_in::{Reply, Site};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{
        Report, StateFile,
        message::{Outcome, Verdict},
      };

      /// As on an update of the agent.
      #[tokio::test]
      async fn it_leaves_all_to_the_next_one_so_that_nothing_goes_out_twice() {
        let site = Site::http();
        // The answer takes a while, so the first watcher stops while the message is on its way.
        site.answer([Reply::Drip(Duration::from_millis(20))]);
        let folder = tempfile::tempdir().unwrap();
        // One alert is open and known at the service, and another one waits.
        let at = |seconds| Now {
          steady: Duration::from_secs(seconds),
          wall: mako_model::now(),
        };
        let mut watcher = Watcher::open(StateFile::new(folder.path()), at(0)).unwrap();
        let hosts = ["one", "two"].map(|name| {
          let host = WatchedHost::new(name, "127.0.0.1:9", HostSource::Agent);
          Item::new(ItemId::random().unwrap(), host)
        });
        watcher.set_hosts(at(0), &hosts);
        let hosts = hosts.map(|host| host.id());
        let mut add = |edit| watcher.try_edit(at(0), edit).unwrap().item;
        let service = Service::Webhook {
          address: Some(Secret::new(site.url())),
          header: None,
        };
        let place = add(Edit::Destination(ItemEdit::Add(Destination::new("Webhook", service))));
        let condition = Condition::HostDown {
          minutes: 1,
        };
        let rule = Rule::new("Down", condition, RuleHosts::Every, vec![place], None);
        add(Edit::Rule(ItemEdit::Add(rule)));
        for host in hosts {
          watcher.report(at(0), host, Report::Lost(Cause::NoAnswer));
        }
        let mut jobs = Vec::new();
        for second in 1..=61 {
          jobs.extend(watcher.step(at(second)));
        }
        let arrived = Outcome {
          answer: Ok(200),
          verdict: Verdict::Arrived(None),
        };
        watcher.done(at(61), jobs[0].place, arrived);
        watcher.save(at(61));
        drop(watcher);
        for _ in 0..2 {
          let running = Running::start(StateFile::new(folder.path()), updater()).unwrap();
          site.wait_for(1);
          // The first step comes at once, and a message that waits would go out with it.
          tokio::time::sleep(Duration::from_millis(300)).await;
          running.stop().await;
        }
        assert_eq!(site.requests().len(), 1);
      }
    }
  }
}
