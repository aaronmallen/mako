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
  task::{JoinError, JoinSet, spawn_blocking},
  time::{Instant, MissedTickBehavior, interval, timeout},
};

use crate::{Hosts, Now, Storage, Watcher, call::Caller, message::Outcome, newest, outside};

/// How long a message that is on its way may take when the watcher stops. The answer that comes later is lost, and the
/// message then goes out once more after the next start.
const PARTING: Duration = Duration::from_secs(if cfg!(test) { 60 * 60 } else { 5 });
const SECOND: Duration = Duration::from_secs(1);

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
  pub fn set_hosts(&self, hosts: Vec<Item<WatchedHost>>, omitted: Vec<ItemId>) {
    let _ = self.orders.send(Order::Hosts(hosts, omitted));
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
  Hosts(Vec<Item<WatchedHost>>, Vec<ItemId>),
  /// Somebody new wants to hear how the watcher does.
  Report,
  Stop,
  Test {
    answer: oneshot::Sender<Option<TestAnswer>>,
    destination: ItemId,
    may_ask: MayAsk,
  },
}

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
    Self::start_with(storage, updater, Caller::new())
  }

  /// Starts the watcher as `start` does, with this caller for its messages.
  pub fn start_with(storage: impl Storage + 'static, updater: Updater, caller: Caller) -> std::io::Result<Self> {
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
        let work = work(watcher, clock, ordered, &tell, updater, caller);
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

/// Whether two reports say the same, apart from when they say it. The next one has the time of the last one while this
/// compares them, since a copy of either can be large.
fn is_same(last: &WatcherReport, next: &mut WatcherReport) -> bool {
  match (last, next) {
    (WatcherReport::Watching(last), WatcherReport::Watching(next)) => {
      let now = std::mem::replace(&mut next.now, last.now);
      let is_same = last == next;
      next.now = now;
      is_same
    }
    (last, next) => last == next,
  }
}

/// Does what can save the file on another thread, so that the hosts and the messages on their way go on while the disk is
/// slow. The watcher goes along and comes back, so one save follows the other.
async fn on_worker<T: Send + 'static>(
  mut watcher: Watcher,
  act: impl FnOnce(&mut Watcher) -> T + Send + 'static,
) -> (Watcher, T) {
  let done = spawn_blocking(move || {
    let result = act(&mut watcher);
    (watcher, result)
  });
  unless_failed(done.await)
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
  caller: Caller,
) {
  let caller = Arc::new(caller);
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
          let result;
          (watcher, result) = on_worker(watcher, move |watcher| {
            may_ask().then(|| watcher.change(clock.now(), change, instruction))
          })
          .await;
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
        Some(Order::Hosts(new, omitted)) => {
          (watcher, ()) = on_worker(watcher, move |watcher| watcher.set_hosts(clock.now(), &new, &omitted)).await;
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
    let jobs;
    (watcher, jobs) = on_worker(watcher, move |watcher| watcher.step(clock.now())).await;
    for job in jobs {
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
      let mut report = watcher.report_on(clock.now(), *has_called.borrow());
      reports.send_if_modified(|last| {
        let is_new = !is_same(last, &mut report);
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
  use mako_model::{
    Alert, Condition, Delivery, Destination, DownReason, Edit, HostSource, ItemEdit, Region, Rule, RuleHosts, Service,
    TestResult, Trouble,
  };
  use mako_stand_in::{Received, Reply, Site};
  use serde_json::Value;

  use super::*;
  use crate::StateFile;

  /// A watcher with one open alert, which no destination has heard of. So its start goes out at once.
  struct Lab {
    folder: tempfile::TempDir,
    running: Option<Running>,
    stand_ins: String,
  }

  impl Lab {
    /// The rule sends to so many of the services, the first ones. `stand_ins` says who is in the place of whom.
    fn new(services: Vec<Service>, count: usize, stand_ins: &[(&str, &Site)]) -> Self {
      let pairs = stand_ins.iter().map(|(host, site)| format!("{host}={} ", site.url()));
      let mut lab = Self {
        folder: folder(services, count),
        running: None,
        stand_ins: pairs.collect(),
      };
      lab.start();
      lab
    }

    async fn edit(&self, edit: ItemEdit<Rule>) {
      let instruction = Instruction::Edit(Edit::Rule(edit));
      let change = ChangeId::random().unwrap();
      let handle = self.running.as_ref().unwrap().handle();
      let result = handle.change(change, instruction, Box::new(|| true)).await;
      assert!(matches!(result, Some(ChangeResult::Saved(_))), "{result:?}");
    }

    async fn restart(&mut self) {
      self.running.take().unwrap().stop().await;
      self.start();
    }

    fn start(&mut self) {
      let caller = caller().with_stand_ins(&self.stand_ins);
      let file = StateFile::new(self.folder.path());
      self.running = Some(Running::start_with(file, updater(), caller).unwrap());
    }

    async fn test(&self, destination: u8) -> TestResult {
      let handle = self.running.as_ref().unwrap().handle();
      let answer = handle.test(id(destination), Box::new(|| true)).await;
      let Some(TestAnswer::Tested {
        result, ..
      }) = answer
      else {
        panic!("{answer:?}");
      };
      result
    }

    /// Waits until the watcher says that a destination does so.
    async fn wait_until(&self, destination: u8, delivery: Delivery) {
      let mut reports = self.running.as_ref().unwrap().handle().follow();
      let does = reports.wait_for(|report| {
        let WatcherReport::Watching(watching) = &**report else {
          return false;
        };
        let mut known = watching.destinations.iter();
        known.any(|health| health.destination == id(destination) && health.delivery == delivery)
      });
      let result = timeout(20 * SECOND, does).await;
      assert!(matches!(result, Ok(Ok(_))), "it is not {delivery:?}");
    }
  }

  /// It never gives up on a service while a test runs, however slow the computer is.
  fn caller() -> Caller {
    Caller::new().with_patience(Duration::from_secs(60 * 60))
  }

  fn discord(number: u8) -> Service {
    Service::Discord {
      address: Some(Secret::new(format!("https://discord.com/api/webhooks/{number}/token"))),
    }
  }

  /// A folder with the file of a watcher with one open alert, which no destination has heard of. The rule sends to so
  /// many of the services, the first ones.
  fn folder(services: Vec<Service>, count: usize) -> tempfile::TempDir {
    let destinations = (1..).zip(services);
    let destinations = destinations.map(|(at, service)| Item::new(id(at), Destination::new(&name(at), service)));
    let host = WatchedHost::new("box", "127.0.0.1:9", HostSource::Agent);
    let alert = Alert {
      host: id(20),
      host_name: "box".into(),
      id: AlertId::random().unwrap(),
      rule: id(30),
      rule_name: "Down".into(),
      started: mako_model::now(),
      trouble: Trouble::HostDown {
        reason: DownReason::NoAnswer,
      },
    };
    let setup = Setup {
      destinations: destinations.collect(),
      hosts: vec![Item::new(id(20), host)],
      rules: vec![Item::new(id(30), rule(count))],
      ..Setup::default()
    };
    let contents = serde_json::json!({ "alerts": [alert], "format": 1, "id": "0".repeat(32), "setup": setup });
    let folder = tempfile::tempdir().unwrap();
    StateFile::new(folder.path())
      .write(contents.to_string().as_bytes())
      .unwrap();
    folder
  }

  fn id(number: u8) -> ItemId {
    format!("{number:016x}").try_into().unwrap()
  }

  fn json(request: &Received) -> Value {
    serde_json::from_slice(&request.body).unwrap()
  }

  fn name(number: u8) -> String {
    format!("Place {number}")
  }

  fn pager_duty() -> Service {
    Service::PagerDuty {
      key: Some(Secret::new("k".repeat(32))),
      region: Region::Us,
    }
  }

  fn rule(count: usize) -> Rule {
    let condition = Condition::HostDown {
      minutes: 1,
    };
    let destinations = (1..).take(count).map(id).collect();
    Rule::new("Down", condition, RuleHosts::Every, destinations, None)
  }

  /// It cannot look for a release, so no test calls anybody for one.
  fn updater() -> Updater {
    Updater::custom("http://127.0.0.1:9", "", "nowhere")
  }

  /// Waits for so many requests, while the other tasks go on.
  async fn wait_for(site: &Arc<Site>, count: usize) -> Vec<Received> {
    let site = site.clone();
    tokio::task::spawn_blocking(move || site.wait_for(count)).await.unwrap()
  }

  fn webhook(site: &Site) -> Service {
    Service::Webhook {
      address: Some(Secret::new(site.url())),
      header: None,
    }
  }

  mod handle {
    use super::*;

    mod change {
      use std::sync::mpsc::{Receiver, Sender, channel};

      use pretty_assertions::assert_eq;

      use super::*;

      const WAIT: Duration = Duration::from_secs(20);

      /// A disk whose saves wait for the test, until the test drops its end of `gate`.
      struct Gated {
        begins: Sender<()>,
        file: StateFile,
        gate: Receiver<()>,
      }

      impl Storage for Gated {
        fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
          self.file.read()
        }

        fn write(&self, contents: &[u8]) -> std::io::Result<()> {
          let _ = self.begins.send(());
          let _ = self.gate.recv();
          self.file.write(contents)
        }
      }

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

      #[tokio::test]
      async fn it_lets_a_message_go_out_while_the_save_waits() {
        let site = Arc::new(Site::http());
        let folder = folder(vec![webhook(&site)], 1);
        let ((begins, begun), (go, gate)) = (channel(), channel());
        let disk = Gated {
          begins,
          file: StateFile::new(folder.path()),
          gate,
        };
        let running = Running::start(disk, updater()).unwrap();
        begun.recv_timeout(WAIT).unwrap();
        let add = Edit::Destination(ItemEdit::Add(Destination::new("New", webhook(&site))));
        let change = running
          .handle()
          .change(ChangeId::random().unwrap(), Instruction::Edit(add), Box::new(|| true));
        let mut change = pin!(change);
        // The first save has the message, which goes out after it. The next one is that of the change, and it waits.
        go.send(()).unwrap();
        begun.recv_timeout(WAIT).unwrap();
        wait_for(&site, 1).await;
        assert!(timeout(Duration::ZERO, &mut change).await.is_err());
        drop(go);
        let result = timeout(WAIT, change).await.unwrap();
        assert!(matches!(result, Some(ChangeResult::Saved(_))), "{result:?}");
        running.stop().await;
      }

      #[tokio::test]
      async fn it_sends_an_open_alert_once_when_its_destination_arrives() {
        let site = Arc::new(Site::http());
        let mut lab = Lab::new(Vec::new(), 1, &[]);
        lab.restart().await;
        assert!(site.requests().is_empty());
        let handle = lab.running.as_ref().unwrap().handle();
        let fill = ItemEdit::Replace {
          id: id(1),
          value: Destination::new("Home", webhook(&site)),
          version: 0,
        };
        let instruction = Instruction::Edit(Edit::Destination(fill));
        let result = handle
          .change(ChangeId::random().unwrap(), instruction, Box::new(|| true))
          .await;
        assert!(matches!(result, Some(ChangeResult::Saved(_))), "{result:?}");
        wait_for(&site, 1).await;
        lab.running.take().unwrap().stop().await;
        assert_eq!(site.requests().len(), 1);
      }
    }

    mod test {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_calls_nobody_for_a_mako_that_may_not_ask_any_more() {
        let site = Site::http();
        let mut lab = Lab::new(vec![webhook(&site)], 0, &[]);
        let running = lab.running.take().unwrap();
        assert_eq!(running.handle().test(id(1), Box::new(|| false)).await, None);
        // It waits for each message that is on its way.
        running.stop().await;
        assert_eq!(site.requests().len(), 0);
      }

      #[tokio::test]
      async fn it_holds_a_wait_of_discord_for_as_many_as_it_names() {
        for is_global in [true, false] {
          let (site, other) = (Site::http(), Site::http());
          // The wait is never over before the test is.
          let body = serde_json::json!({ "global": is_global, "message": "slow", "retry_after": 3600 });
          site.answer([Reply::status(429).with_body(body.to_string()), Reply::status(200)]);
          let services = vec![discord(1), discord(2), webhook(&other)];
          let mut lab = Lab::new(services, 1, &[("discord.com", &site)]);
          lab.wait_until(1, Delivery::ToldToWait).await;
          for _ in 0..2 {
            assert!(matches!(lab.test(1).await, TestResult::ToldToWait(_)));
            lab.restart().await;
          }
          assert_eq!(lab.test(3).await, TestResult::Arrived(200));
          let result = lab.test(2).await;
          assert!(
            matches!(result, TestResult::ToldToWait(_)) == is_global
              && (result == TestResult::Arrived(200)) != is_global,
            "{result:?}"
          );
          // The second one gets the alert too from now on.
          let replace = ItemEdit::Replace {
            id: id(30),
            value: rule(2),
            version: 1,
          };
          lab.edit(replace).await;
          let expected: &[u8] = if is_global { &[1] } else { &[1, 2, 2] };
          site.wait_for(expected.len());
          // It sends nothing more after this.
          lab.running.take().unwrap().stop().await;
          let targets: Vec<_> = site.requests().into_iter().map(|request| request.path).collect();
          let path = |at: &u8| format!("/api/webhooks/{at}/token?wait=true");
          assert_eq!(targets, expected.iter().map(path).collect::<Vec<_>>());
        }
      }

      #[tokio::test]
      async fn it_never_calls_a_webhook_again_that_discord_removed() {
        let site = Site::http();
        site.answer([Reply::status(404).with_body(r#"{"code":10015,"message":"Unknown Webhook"}"#)]);
        let mut lab = Lab::new(vec![discord(1)], 1, &[("discord.com", &site)]);
        lab.wait_until(1, Delivery::Gone).await;
        for _ in 0..2 {
          assert_eq!(lab.test(1).await, TestResult::Gone);
          lab.restart().await;
        }
        let remove = ItemEdit::Remove {
          id: id(30),
          rules: Vec::new(),
          version: 1,
        };
        lab.edit(remove).await;
        // It sends nothing more after this.
        lab.running.take().unwrap().stop().await;
        assert_eq!(site.requests().len(), 1);
      }
    }
  }

  mod is_same {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_leaves_out_the_time_and_keeps_the_new_one() {
      let folder = tempfile::tempdir().unwrap();
      let watcher = Watcher::open(StateFile::new(folder.path()), Now::default()).unwrap();
      let at = |wall| Now {
        wall,
        ..Now::default()
      };
      let last = watcher.report_on(at(1), Pings::default());
      let mut next = watcher.report_on(at(2), Pings::default());
      assert!(is_same(&last, &mut next));
      let WatcherReport::Watching(watching) = &mut next else {
        panic!("{next:?}");
      };
      assert_eq!(watching.now, 2);
      watching.changes += 1;
      assert!(!is_same(&last, &mut next));
      assert!(!is_same(&WatcherReport::Stopped, &mut next));
      assert!(is_same(&WatcherReport::Stopped, &mut WatcherReport::Stopped));
    }
  }

  mod running {
    use super::*;

    mod start {
      use std::{
        io::Result,
        sync::{LazyLock, Mutex},
      };

      use mako_model::Unusable;
      use mako_stand_in::leaks;
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::recorder::LINES;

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
      async fn it_closes_a_test_after_a_restart_when_that_failed_before() {
        let site = Arc::new(Site::http());
        site.answer([Reply::status(202), Reply::status(503), Reply::status(202)]);
        let mut lab = Lab::new(vec![pager_duty()], 0, &[("events.pagerduty.com", &site)]);
        assert_eq!(lab.test(1).await, TestResult::Arrived(202));
        wait_for(&site, 2).await;
        lab.restart().await;
        let told: Vec<_> = wait_for(&site, 3).await.iter().map(json).collect();
        let actions: Vec<_> = told
          .iter()
          .map(|event| event["event_action"].as_str().unwrap())
          .collect();
        assert_eq!(actions, ["trigger", "resolve", "resolve"]);
        for field in ["dedup_key", "routing_key"] {
          assert!(told.iter().all(|event| event[field] == told[0][field]), "{told:?}");
        }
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

      #[tokio::test]
      async fn it_tells_three_services_while_the_fourth_hangs() {
        let sites = [(); 4].map(|()| Arc::new(Site::http()));
        let [pager, chat, sentry, own] = &sites;
        chat.answer([Reply::Silence]);
        let dsn = Service::Sentry {
          dsn: Some(Secret::new("https://key@o1.ingest.sentry.io/1")),
        };
        let stand_ins = [
          ("events.pagerduty.com", &**pager),
          ("discord.com", &**chat),
          ("o1.ingest.sentry.io", &**sentry),
        ];
        // Discord never answers, and the watcher waits an hour for it.
        let lab = Lab::new(vec![pager_duty(), discord(1), dsn, webhook(own)], 4, &stand_ins);
        for site in [pager, sentry, own] {
          wait_for(site, 1).await;
        }
        let remove = ItemEdit::Remove {
          id: id(30),
          rules: Vec::new(),
          version: 1,
        };
        lab.edit(remove).await;
        for site in [pager, sentry, own] {
          wait_for(site, 2).await;
        }
        assert_eq!(wait_for(chat, 1).await.len(), 1);
        let action = |at: usize| json(&pager.requests()[at])["event_action"].clone();
        assert_eq!([action(0), action(1)], ["trigger", "resolve"]);
      }
    }

    mod stop {
      use std::sync::Barrier;

      use mako_model::Cause;
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{Report, message::Verdict};

      /// As on an update of the agent.
      #[tokio::test]
      async fn it_leaves_all_to_the_next_one_so_that_nothing_goes_out_twice() {
        let site = Site::http();
        let gate = Arc::new(Barrier::new(2));
        site.answer([Reply::Held(gate.clone()), Reply::status(200)]);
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
        watcher.set_hosts(at(0), &hosts, &[]);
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
        let running = Running::start_with(StateFile::new(folder.path()), updater(), caller()).unwrap();
        site.wait_for(1);
        // The watcher takes its orders one after the other, so with this answer it is about to stop.
        let fate = running.handle().fate(ChangeId::random().unwrap());
        let mut stop = pin!(running.stop());
        assert!(timeout(Duration::ZERO, &mut stop).await.is_err());
        timeout(20 * SECOND, fate).await.unwrap();
        gate.wait();
        timeout(20 * SECOND, stop).await.unwrap();
        // The answer is in the file.
        let watcher = Watcher::open(StateFile::new(folder.path()), at(0)).unwrap();
        let WatcherReport::Watching(saved) = watcher.report_on(at(0), Pings::default()) else {
          panic!("it watches");
        };
        assert_eq!((saved.all_alerts, saved.destinations[0].waiting), (2, 0));
        drop(watcher);
        // The next one has only the test to send. What waits would go out with the step that takes the answer to it.
        let running = Running::start_with(StateFile::new(folder.path()), updater(), caller()).unwrap();
        let answer = running.handle().test(place, Box::new(|| true)).await;
        assert!(matches!(
          answer,
          Some(TestAnswer::Tested {
            result: TestResult::Arrived(200),
            ..
          })
        ));
        running.stop().await;
        assert_eq!(site.requests().len(), 2);
      }
    }
  }
}
