mod place;
mod timer;

use std::{
  collections::{HashMap, HashSet},
  sync::Arc,
};

use mako_model::{
  Alert, AlertId, DestinationHealth, ItemId, OldPlace, PlaceId, Service, ServiceKind, Setup, TestResult,
};
use place::Place;
use serde::{Deserialize, Serialize};
use timer::Timer;

use crate::{
  alerts::{Change, Now},
  call::Caller,
  destination,
  message::{Message, Outcome},
};

/// Decides which message goes to which destination, and when. It takes in the setup, the alerts, the time and what came
/// of each message. It sends nothing itself, and never asks for the time.
///
/// Each destination has a line of its own, so none waits for another. A line goes out one message at a time, the oldest
/// first. A message stays in it until it arrived or never can.
///
/// It turns into JSON and back. Call `resume` after that.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Deliveries {
  /// Whether something that goes in the file changed since the last `take_has_changed`.
  #[serde(skip)]
  has_changed: bool,
  /// The addresses that the user took away and that may still have open alerts.
  left: Vec<OldPlace>,
  places: Vec<Place>,
  /// The destinations of each rule.
  #[serde(skip)]
  routes: HashMap<ItemId, Vec<ItemId>>,
  /// The waits that hold for every destination at a service.
  told: Vec<(ServiceKind, Timer)>,
}

impl Deliveries {
  /// Forgets that alerts may be open at an address that the user took away.
  pub fn dismiss_left(&mut self, place: PlaceId) {
    self.has_changed = true;
    self.left.retain(|left| left.id != place);
  }

  /// Forgets how many messages never arrived at a destination.
  pub fn dismiss_lost(&mut self, destination: ItemId) {
    self.has_changed = true;
    if let Some(place) = self.current(destination) {
      place.dismiss_lost();
    }
  }

  /// Takes in what came of a message that `take` gave out.
  pub fn done(&mut self, now: Now, place: PlaceId, outcome: Outcome) {
    let Some(found) = self.places.iter_mut().find(|known| known.id() == place) else {
      return;
    };
    if let Some(timer) = found.done(now, outcome) {
      self.told.push((found.service().kind(), timer));
    }
    self.has_changed = true;
    self.sweep(now);
  }

  pub(crate) fn has_latency(&self) -> bool {
    self.places.iter().any(Place::has_latency)
  }

  /// Whether the lines and the alerts in them belong together. A file that somebody changed can hold others.
  pub(crate) fn is_linked(&self) -> bool {
    self.places.iter().all(Place::is_linked)
  }

  /// The addresses that the user took away: those where the watcher still ends alerts, and those where some may be open.
  pub fn old_places(&self, now: Now) -> impl Iterator<Item = OldPlace> {
    let leaving = self.places.iter().filter_map(move |place| place.old(now));
    leaving.chain(self.left.iter().cloned())
  }

  /// Goes on after a restart, with what the file held.
  pub fn resume(&mut self, now: Now) {
    self.has_changed = true;
    self.told.iter_mut().for_each(|(_, timer)| timer.resume(now));
    self.places.iter_mut().for_each(|place| place.resume(now));
  }

  /// Follows the setup from now on. `open` holds the alerts that are open under this setup, after the changes that it
  /// caused went into `take_changes`.
  pub fn set_setup<'a>(&mut self, now: Now, setup: &Setup, open: impl Iterator<Item = &'a Alert>) {
    self.has_changed = true;
    let rules = setup.rules.iter();
    self.routes = rules
      .map(|rule| (rule.id(), rule.value().destinations().clone()))
      .collect();
    let is_there = |place: &Place| setup.destinations.iter().any(|item| item.id() == place.destination());
    for place in self.places.iter_mut().filter(|place| !place.is_leaving()) {
      if !is_there(place) {
        place.leave(now);
      }
    }
    for item in &setup.destinations {
      let (name, service) = (item.value().name(), item.value().service());
      let mut place = Place::new(item.id(), name, service.clone());
      if let Some(known) = self.current(item.id()) {
        if is_same_place(known.service(), service) {
          known.set_service(name, service);
          continue;
        }
        place.take_lost(known);
        known.leave(now);
      }
      self.places.push(place);
    }
    let mut wanted: HashMap<ItemId, HashMap<AlertId, Arc<Message>>> = HashMap::new();
    for alert in open {
      let text = Arc::new(Message::start(alert));
      for destination in self.destinations(alert.rule) {
        wanted.entry(destination).or_default().insert(alert.id, text.clone());
      }
    }
    let none = HashMap::new();
    for place in self.places.iter_mut().filter(|place| !place.is_leaving()) {
      place.set_alerts(wanted.get(&place.destination()).unwrap_or(&none), now);
    }
    self.sweep(now);
  }

  /// How each destination of the setup does.
  pub fn statuses(&self, now: Now) -> impl Iterator<Item = DestinationHealth> {
    let places = self.places.iter().filter(|place| !place.is_leaving());
    places.map(move |place| place.status(now, self.told(place.service())))
  }

  /// Gives the messages that go out now, one for each destination at most. Save this before you send them, and give what
  /// comes of each to `done`.
  pub fn take(&mut self, now: Now) -> Vec<Job> {
    self.sweep(now);
    let told: HashSet<_> = self.told.iter().map(|(kind, _)| *kind).collect();
    let is_free = |place: &&mut Place| place.is_last(now) || !told.contains(&place.service().kind());
    let starts_last = self.places.iter().any(|place| place.starts_last(now));
    let free = self.places.iter_mut().filter(is_free);
    let jobs: Vec<_> = free.filter_map(|place| place.take(now)).collect();
    self.has_changed |= starts_last || !jobs.is_empty();
    jobs
  }

  /// Puts the starts and ends of alerts in the lines of the destinations that their rules name.
  pub fn take_changes(&mut self, now: Now, changes: Vec<Change>) {
    self.has_changed |= !changes.is_empty();
    for change in changes {
      let destinations: Vec<_> = self.destinations(change.alert.rule).collect();
      let is_end = change.is_end;
      let message = Arc::new(Message::from(change));
      for place in &mut self.places {
        if is_end {
          place.end(&message, now);
        } else if !place.is_leaving() && destinations.contains(&place.destination()) {
          place.start(&message, now);
        }
      }
    }
  }

  /// Whether something that goes in the file changed since the last call. It can say so when nothing did.
  pub(crate) const fn take_has_changed(&mut self) -> bool {
    std::mem::replace(&mut self.has_changed, false)
  }

  /// Asks for a test of a destination, which `take` gives out before all that waits there. It gives the ID of the test
  /// for `test_result`, or nothing if there is no such destination. Another call shortly after it gives the same test.
  pub fn test(&mut self, now: Now, destination: ItemId) -> Option<AlertId> {
    let test = self.current(destination)?.test(now);
    self.sweep(now);
    Some(test)
  }

  /// What came of a test, or nothing while it is under way. That takes no more than two calls to a service.
  pub fn test_result(&self, test: AlertId) -> Option<TestResult> {
    let known = self.places.iter().find_map(|place| place.test_result(test));
    // Somebody took the destination away in the meantime.
    known.unwrap_or(Some(TestResult::Gone))
  }

  /// The place where messages for a destination go now.
  fn current(&mut self, destination: ItemId) -> Option<&mut Place> {
    let mut places = self.places.iter_mut();
    places.find(|place| place.destination() == destination && !place.is_leaving())
  }

  /// The destinations of a rule, each once.
  fn destinations(&self, rule: ItemId) -> impl Iterator<Item = ItemId> {
    let named: HashSet<_> = self.routes.get(&rule).into_iter().flatten().copied().collect();
    named.into_iter()
  }

  /// Forgets each wait that is over, and each old address with nothing left to do, together with its secret.
  fn sweep(&mut self, now: Now) {
    let before = (self.places.len(), self.told.len());
    self.told.retain(|(_, timer)| !timer.is_over(now));
    // A service can have asked for two waits. The last one in the map counts, and that has to be the longest.
    self.told.sort_by_key(|(_, timer)| timer.until());
    let told: HashMap<_, _> = self.told.iter().map(|(kind, timer)| (*kind, *timer)).collect();
    for place in &mut self.places {
      place.refuse_test(now, told.get(&place.service().kind()).copied());
    }
    let left = &mut self.left;
    self.places.retain(|place| match place.old(now) {
      Some(old) if old.until.is_none() => {
        if old.may_be_open > 0 {
          left.push(old);
        }
        false
      }
      _ => true,
    });
    self.has_changed |= before != (self.places.len(), self.told.len());
  }

  /// The wait that holds for every destination at this service.
  fn told(&self, service: &Service) -> Option<Timer> {
    let timers = self.told.iter().filter(|(kind, _)| *kind == service.kind());
    timers.map(|(_, timer)| *timer).max_by_key(|timer| timer.until())
  }
}

/// A message that goes out now.
#[derive(Clone, Debug)]
pub struct Job {
  /// It closes a test.
  is_test_end: bool,
  pub(crate) message: Arc<Message>,
  /// Where the outcome goes.
  pub place: PlaceId,
  service: Service,
}

impl Job {
  /// Sends the message once. `clock` is the time in milliseconds since 1970.
  pub async fn send(&self, caller: &Caller, clock: i64) -> Outcome {
    if self.is_test_end {
      return destination::send_test_end(caller, &self.service, &self.message).await;
    }
    destination::send(caller, &self.service, &self.message, clock).await
  }
}

/// Whether two forms of a destination lead to the same address, so that what one knows the other knows too.
fn is_same_place(one: &Service, other: &Service) -> bool {
  let address = |service: &Service| match service.clone() {
    Service::Webhook {
      address, ..
    } => Service::Webhook {
      address,
      header: None,
    },
    service => service,
  };
  address(one) == address(other)
}

#[cfg(test)]
use std::time::Duration;

#[cfg(test)]
impl Deliveries {
  /// When `take` may have something to give, by the steady clock, if nothing else happens before.
  fn next_try(&self) -> Option<Duration> {
    let tries = self.places.iter().filter_map(|place| {
      let told = self.told(place.service()).map_or(Duration::ZERO, Timer::until);
      let next = place.next_try()?.max(told);
      Some(place.last_try().map_or(next, |last| last.min(next)))
    });
    tries.min()
  }
}

#[cfg(test)]
mod tests {
  use mako_model::{
    CallFailure, Condition as Trouble, Delivery, Destination, DownReason, Header, Item, Lost, Region, Rule, RuleHosts,
    Secret,
  };

  use super::*;
  use crate::message::{Scope, State, Verdict, Wait};

  const ARRIVED: Outcome = Outcome {
    answer: Ok(200),
    verdict: Verdict::Arrived(None),
  };
  const LOST_ANSWER: Outcome = later(CallFailure::NoAnswer);
  const OFF: Outcome = later(CallFailure::NoConnection);
  const REFUSED: Outcome = Outcome {
    answer: Err(CallFailure::Status(400)),
    verdict: Verdict::MessageRefused,
  };

  /// The deliveries with a clock that the test moves, and made-up services.
  struct Lab {
    deliveries: Deliveries,
    now: Now,
    open: Vec<Alert>,
    /// What went out: the seconds since the start, the destination, and the state with the name of the host.
    sent: Vec<(u64, u8, String)>,
    setup: Setup,
  }

  impl Lab {
    /// A setup with so many destinations, which the one rule names.
    fn new(destinations: u8) -> Self {
      let mut lab = Self {
        deliveries: Deliveries::default(),
        now: Now {
          steady: Duration::from_secs(1000),
          wall: 1_000_000,
        },
        open: Vec::new(),
        sent: Vec::new(),
        setup: Setup::default(),
      };
      for number in 1..=destinations {
        lab
          .setup
          .destinations
          .push(webhook(number, &format!("http://box.lan/{number}")));
      }
      lab.name(&(1..=destinations).collect::<Vec<_>>());
      lab
    }

    /// Ends the alert of a host.
    fn end(&mut self, host: &str) {
      let at = self.open.iter().position(|alert| alert.host_name == host).unwrap();
      let alert = self.open.remove(at);
      let change = Change {
        alert,
        at: self.now.wall,
        is_end: true,
      };
      self.deliveries.take_changes(self.now, vec![change]);
    }

    /// Lets the rule name these destinations.
    fn name(&mut self, destinations: &[u8]) {
      let condition = Trouble::HostDown {
        minutes: 1,
      };
      let destinations = destinations.iter().copied().map(id).collect();
      let rule = Rule::new("Down", condition, RuleHosts::Every, destinations, None);
      self.setup.rules = vec![Item::new(id(100), rule)];
      self.set_setup();
    }

    fn number(&self, job: &Job) -> u8 {
      let place = self
        .deliveries
        .places
        .iter()
        .find(|place| place.id() == job.place)
        .unwrap();
      (1..200).find(|number| id(*number) == place.destination()).unwrap()
    }

    fn pass(&mut self, seconds: u64) {
      self.now.steady += Duration::from_secs(seconds);
      self.now.wall += seconds as i64 * 1000;
    }

    /// Writes the state to the file and reads it again so many seconds later.
    fn restart(&mut self, seconds: u64) {
      let file = serde_json::to_string(&self.deliveries).unwrap();
      self.now.wall += seconds as i64 * 1000;
      self.now.steady = Duration::from_secs(5);
      self.deliveries = serde_json::from_str(&file).unwrap();
      self.deliveries.resume(self.now);
      self.set_setup();
    }

    /// Lets so many seconds pass. Each message gets the outcome that the destination has for the state in it.
    fn run(&mut self, seconds: u64, outcome: impl Fn(u8, &str) -> Outcome) {
      for passed in 0..seconds {
        // A line goes on as soon as an answer came.
        loop {
          let jobs = self.deliveries.take(self.now);
          if jobs.is_empty() {
            break;
          }
          for job in jobs {
            let number = self.number(&job);
            let text = text(&job);
            let outcome = outcome(number, &text);
            self
              .sent
              .push((self.now.steady.as_secs().saturating_sub(1000), number, text));
            self.deliveries.done(self.now, job.place, outcome);
          }
        }
        let next = self.deliveries.next_try();
        assert!(
          next.is_none_or(|next| next > self.now.steady),
          "something can go out after {passed} seconds"
        );
        self.pass(1);
      }
    }

    /// What went out since the last call.
    fn sent(&mut self) -> Vec<String> {
      let sent = std::mem::take(&mut self.sent);
      sent
        .into_iter()
        .map(|(at, number, text)| format!("{at} {number} {text}"))
        .collect()
    }

    fn set_setup(&mut self) {
      self.deliveries.set_setup(self.now, &self.setup, self.open.iter());
    }

    /// Starts an alert about a host.
    fn start(&mut self, host: &str) {
      let alert = alert(host, self.now.wall);
      self.open.push(alert.clone());
      let change = Change {
        alert,
        at: self.now.wall,
        is_end: false,
      };
      self.deliveries.take_changes(self.now, vec![change]);
    }

    fn status(&self, number: u8) -> DestinationHealth {
      let mut statuses = self.deliveries.statuses(self.now);
      statuses.find(|status| status.destination == id(number)).unwrap()
    }
  }

  fn alert(host: &str, started: i64) -> Alert {
    Alert {
      host: id(150),
      host_name: host.into(),
      id: AlertId::random().unwrap(),
      rule: id(100),
      rule_name: "Down".into(),
      started,
      trouble: mako_model::Trouble::HostDown {
        reason: DownReason::NoAnswer,
      },
    }
  }

  fn id(number: u8) -> ItemId {
    format!("{number:016x}").try_into().unwrap()
  }

  const fn later(failure: CallFailure) -> Outcome {
    Outcome {
      answer: Err(failure),
      verdict: Verdict::TryLater(None),
    }
  }

  fn text(job: &Job) -> String {
    let (word, facts) = match job.message.state() {
      State::Ended(facts) => ("end", facts),
      State::Started(facts) => ("start", facts),
      State::Test => return if job.is_test_end { "close" } else { "test" }.into(),
    };
    format!("{word} {}", facts.host())
  }

  fn told(seconds: u64, scope: Scope) -> Outcome {
    Outcome {
      answer: Err(CallFailure::Status(429)),
      verdict: Verdict::TryLater(Some(Wait {
        scope,
        time: Duration::from_secs(seconds),
      })),
    }
  }

  fn webhook(number: u8, address: &str) -> Item<Destination> {
    let service = Service::Webhook {
      address: Some(Secret::new(address)),
      header: None,
    };
    Item::new(id(number), Destination::new(&format!("Place {number}"), service))
  }

  mod deliveries {
    use super::*;

    mod deserialize {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_a_file_from_before_it() {
        let deliveries: Deliveries = serde_json::from_str("{}").unwrap();
        assert_eq!(deliveries.next_try(), None);
      }
    }

    mod done {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_doubles_the_wait_up_to_fifteen_minutes() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        lab.run(4000, |_, _| OFF);
        let times: Vec<_> = lab.sent.iter().map(|(at, ..)| *at).collect();
        assert_eq!(times, [0, 10, 30, 70, 150, 310, 630, 1270, 2170, 3070, 3970]);
        let status = lab.status(1);
        assert_eq!(
          (status.delivery, status.failure),
          (Delivery::Fails, Some(CallFailure::NoConnection))
        );
        assert_eq!(
          (status.failing_since, status.waiting_since),
          (Some(1_000_000), Some(1_000_000))
        );
        assert_eq!((status.next_try, status.waiting), (Some(1_000_000 + 4_870_000), 1));
        lab.run(1000, |_, _| ARRIVED);
        let status = lab.status(1);
        assert_eq!(
          (status.delivery, status.arrived),
          (Delivery::Works, Some(1_000_000 + 4_870_000))
        );
        assert_eq!(
          (status.failure, status.failing_since, status.next_try),
          (None, None, None)
        );
        assert_eq!((status.waiting, status.waiting_since), (0, None));
      }

      #[test]
      fn it_gives_up_a_message_that_is_refused_and_counts_it() {
        let mut lab = Lab::new(1);
        lab.start("bad");
        lab.start("good");
        lab.run(5, |_, text| if text == "start bad" { REFUSED } else { ARRIVED });
        lab.end("bad");
        lab.end("good");
        lab.run(5, |_, _| ARRIVED);
        assert_eq!(lab.sent(), ["0 1 start bad", "0 1 start good", "5 1 end good"]);
        let lost = Lost {
          count: 1,
          last: 1_000_000,
        };
        assert_eq!(lab.status(1).lost, Some(lost));
        lab.set_setup();
        lab.run(5, |_, _| ARRIVED);
        assert_eq!(lab.sent(), Vec::<String>::new());
        lab.restart(10);
        assert_eq!(lab.status(1).lost, Some(lost));
        lab.deliveries.dismiss_lost(id(1));
        assert_eq!(lab.status(1).lost, None);
      }

      #[test]
      fn it_goes_on_with_a_destination_that_fails_every_second_time() {
        let mut lab = Lab::new(1);
        for host in ["a", "b", "c"] {
          lab.start(host);
        }
        let count = std::cell::Cell::new(0);
        lab.run(60, |_, _| {
          count.set(count.get() + 1);
          if count.get() % 2 == 1 { OFF } else { ARRIVED }
        });
        let expected = [
          "0 1 start a",
          "10 1 start a",
          "10 1 start b",
          "20 1 start b",
          "20 1 start c",
          "30 1 start c",
        ];
        assert_eq!(lab.sent(), expected);
      }

      #[test]
      fn it_leaves_a_service_alone_for_as_long_as_it_asks() {
        let mut lab = Lab::new(3);
        let discord = Service::Discord {
          address: Some(Secret::new("https://discord.com/api/webhooks/1/a")),
        };
        lab.setup.destinations[2] = Item::new(id(3), Destination::new("Chat", discord));
        lab.set_setup();
        lab.start("nas");
        let limited = |scope| move |number, _: &str| if number == 1 { told(100, scope) } else { ARRIVED };
        lab.run(50, limited(Scope::Destination));
        assert_eq!(lab.sent(), ["0 1 start nas", "0 2 start nas", "0 3 start nas"]);
        let status = lab.status(1);
        assert_eq!(
          (status.delivery, status.next_try),
          (Delivery::ToldToWait, Some(1_100_000))
        );
        assert_eq!(lab.status(2).delivery, Delivery::Works);
        // Now it says so for every webhook.
        lab.run(60, limited(Scope::Service));
        lab.end("nas");
        assert_eq!(lab.status(2).delivery, Delivery::ToldToWait);
        lab.run(200, |_, _| ARRIVED);
        let expected = [
          "100 1 start nas",
          "110 3 end nas",
          "200 1 start nas",
          "200 2 end nas",
          "200 1 end nas",
        ];
        assert_eq!(lab.sent(), expected);
      }

      #[test]
      fn it_makes_no_pause_for_a_header_that_changed_on_the_way() {
        let refused = Outcome {
          answer: Err(CallFailure::Status(401)),
          verdict: Verdict::KeyRefused,
        };
        for is_test in [false, true] {
          let mut lab = Lab::new(1);
          lab.start("nas");
          let test = is_test.then(|| lab.deliveries.test(lab.now, id(1)).unwrap());
          let late = lab.deliveries.take(lab.now).remove(0);
          let service = Service::Webhook {
            address: Some(Secret::new("http://box.lan/1")),
            header: Some(Header {
              name: "Token".into(),
              value: Some(Secret::new("0000")),
            }),
          };
          lab.setup.destinations[0] = Item::new(id(1), Destination::new("Place 1", service.clone()));
          lab.set_setup();
          lab.deliveries.done(lab.now, late.place, refused);
          if let Some(test) = test {
            let result = TestResult::Failed(CallFailure::Status(401));
            assert_eq!(lab.deliveries.test_result(test), Some(result));
          }
          assert_eq!(lab.status(1).failure, Some(CallFailure::Status(401)));
          let next = lab.deliveries.take(lab.now).remove(0);
          assert_eq!((text(&next), &next.service), ("start nas".to_owned(), &service));
          // A refusal of the new one counts.
          lab.deliveries.done(lab.now, next.place, refused);
          assert_eq!(lab.status(1).delivery, Delivery::Refused);
        }
      }

      #[test]
      fn it_never_waits_more_than_a_day_for_a_service() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        lab.run(1, |_, _| told(1_000_000, Scope::Destination));
        assert_eq!(lab.deliveries.next_try(), Some(Duration::from_secs(1000 + 86_400)));
      }

      #[test]
      fn it_stops_when_the_address_is_gone_until_there_is_another() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        let gone = Outcome {
          answer: Err(CallFailure::Status(404)),
          verdict: Verdict::Gone,
        };
        lab.run(100_000, |_, _| gone);
        assert_eq!(lab.sent(), ["0 1 start nas"]);
        let status = lab.status(1);
        assert_eq!(
          (status.delivery, status.next_try, status.waiting),
          (Delivery::Gone, None, 1)
        );
        lab.setup.destinations[0] = webhook(1, "http://box.lan/new");
        lab.set_setup();
        lab.run(5, |_, _| ARRIVED);
        assert_eq!(lab.sent(), ["100000 1 start nas"]);
      }

      #[test]
      fn it_tries_a_refused_key_once_an_hour() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        let refused = Outcome {
          answer: Err(CallFailure::Status(401)),
          verdict: Verdict::KeyRefused,
        };
        lab.run(7300, move |_, _| refused);
        assert_eq!(lab.sent(), ["0 1 start nas", "3600 1 start nas", "7200 1 start nas"]);
        assert_eq!(lab.status(1).delivery, Delivery::Refused);
        // Another header is worth a try at once.
        let service = Service::Webhook {
          address: Some(Secret::new("http://box.lan/1")),
          header: Some(Header {
            name: "Token".into(),
            value: Some(Secret::new("0000")),
          }),
        };
        lab.setup.destinations[0] = Item::new(id(1), Destination::new("Place 1", service));
        lab.set_setup();
        lab.run(1, |_, _| ARRIVED);
        assert_eq!(lab.sent(), ["7300 1 start nas"]);
      }
    }

    mod old_places {
      use pretty_assertions::assert_eq;

      use super::*;

      /// Whether a secret of the first address is still in the file.
      fn has_secret(lab: &Lab) -> bool {
        serde_json::to_string(&lab.deliveries).unwrap().contains("box.lan/1\"")
      }

      /// Gives the destination another address.
      fn move_away(lab: &mut Lab) {
        lab.setup.destinations[0] = webhook(1, &format!("http://box.lan/{}", lab.now.steady.as_secs()));
        lab.set_setup();
      }

      fn old(lab: &Lab) -> Vec<(usize, Option<i64>, usize)> {
        let places = lab.deliveries.old_places(lab.now);
        places
          .map(|place| (place.to_end, place.until, place.may_be_open))
          .collect()
      }

      #[test]
      fn it_counts_all_alerts_at_a_service_that_closes_nothing() {
        let mut lab = Lab::new(1);
        let sentry = Service::Sentry {
          dsn: Some(Secret::new("https://a@errors.lan/1")),
        };
        lab.setup.destinations[0] = Item::new(id(1), Destination::new("Errors", sentry));
        lab.set_setup();
        lab.start("a");
        lab.pass(1);
        lab.start("b");
        lab.run(1, |_, _| ARRIVED);
        lab.setup.destinations.clear();
        lab.set_setup();
        lab.run(1, |_, _| ARRIVED);
        assert_eq!(lab.sent(), ["1 1 start a", "1 1 start b", "2 1 end a", "2 1 end b"]);
        let left = lab.deliveries.old_places(lab.now).next().unwrap();
        assert_eq!(
          (left.name.as_str(), left.service, left.may_be_open),
          ("Errors", ServiceKind::Sentry, 2)
        );
      }

      #[test]
      fn it_does_not_take_another_name_or_header_for_a_new_address() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        lab.run(1, |_, _| ARRIVED);
        let service = Service::Webhook {
          address: Some(Secret::new("http://box.lan/1")),
          header: Some(Header {
            name: "Token".into(),
            value: Some(Secret::new("0000")),
          }),
        };
        lab.setup.destinations[0] = Item::new(id(1), Destination::new("Other", service.clone()));
        lab.set_setup();
        lab.end("nas");
        assert_eq!(lab.deliveries.take(lab.now)[0].service, service);
        assert_eq!(old(&lab), []);
      }

      #[test]
      fn it_ends_what_the_old_address_can_have_and_starts_it_at_the_new_one() {
        let mut lab = Lab::new(1);
        lab.start("has");
        lab.run(1, |_, _| ARRIVED);
        lab.start("unsure");
        lab.run(1, |_, _| LOST_ANSWER);
        lab.start("waits");
        lab.end("has");
        lab.sent();
        move_away(&mut lab);
        assert_eq!(old(&lab), [(2, Some(1_000_000 + 602_000), 2)]);
        lab.run(1, |_, _| ARRIVED);
        // Both places belong to the one destination. The old one goes on after the wait that it was in.
        assert_eq!(lab.sent(), ["2 1 start unsure", "2 1 start waits"]);
        assert_eq!((lab.status(1).lost, has_secret(&lab)), (None, true));
        lab.run(10, |_, _| ARRIVED);
        assert_eq!(lab.sent(), ["11 1 end has", "11 1 end unsure"]);
        assert_eq!((old(&lab), has_secret(&lab)), (vec![], false));
      }

      #[test]
      fn it_gives_an_answer_that_comes_late_to_the_old_address() {
        for (outcome, ends) in [(ARRIVED, 1), (LOST_ANSWER, 1), (OFF, 0), (REFUSED, 0)] {
          let mut lab = Lab::new(1);
          lab.start("nas");
          let late = lab.deliveries.take(lab.now).remove(0);
          move_away(&mut lab);
          let new = lab.deliveries.take(lab.now).remove(0);
          assert_eq!((text(&new), new.place == late.place), ("start nas".to_owned(), false));
          lab.deliveries.done(lab.now, late.place, outcome);
          assert_eq!(lab.status(1).delivery, Delivery::NeverUsed);
          lab.deliveries.done(lab.now, new.place, ARRIVED);
          assert_eq!(old(&lab).len(), ends);
          lab.run(20, |_, _| ARRIVED);
          assert_eq!((lab.sent().len(), old(&lab).len()), (ends, 0));
        }
      }

      #[test]
      fn it_gives_each_old_address_its_own_time_and_says_what_may_stay_open() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        lab.run(1, |_, _| ARRIVED);
        move_away(&mut lab);
        lab.run(300, |_, text| if text.starts_with("start") { ARRIVED } else { OFF });
        lab.setup.destinations.clear();
        lab.set_setup();
        let start = 1_000_000 + 1000;
        assert_eq!(
          old(&lab),
          [(1, Some(start + 600_000), 1), (1, Some(start + 900_000), 1)]
        );
        lab.run(310, |_, _| OFF);
        assert_eq!(old(&lab), [(1, Some(start + 900_000), 1), (0, None, 1)]);
        assert!(!has_secret(&lab));
        lab.run(300, |_, _| OFF);
        assert_eq!(old(&lab), [(0, None, 1), (0, None, 1)]);
        assert_eq!(lab.deliveries.next_try(), None);
        lab.restart(1);
        let left: Vec<_> = lab.deliveries.old_places(lab.now).map(|place| place.id).collect();
        lab.deliveries.dismiss_left(left[0]);
        assert_eq!(old(&lab), [(0, None, 1)]);
      }

      #[test]
      fn it_tries_each_end_once_more_when_the_time_is_up() {
        for restarts in [false, true] {
          let mut lab = Lab::new(1);
          lab.start("a");
          lab.run(1, |_, _| ARRIVED);
          lab.start("b");
          lab.run(1, |_, _| ARRIVED);
          lab.setup.destinations.clear();
          lab.set_setup();
          lab.run(5, |_, _| told(50_000, Scope::Service));
          assert_eq!(lab.sent(), ["0 1 start a", "1 1 start b", "2 1 end a"]);
          assert_eq!(lab.deliveries.next_try(), Some(Duration::from_secs(1602)));
          if restarts {
            // A week later, after the job was off.
            lab.restart(7 * 86_400);
            assert!(has_secret(&lab));
          } else {
            lab.pass(600);
          }
          lab.run(1, |_, text| if text == "end a" { OFF } else { ARRIVED });
          let texts: Vec<_> = lab.sent.iter().map(|(.., text)| text.as_str()).collect();
          assert_eq!(texts, ["end a", "end b"]);
          assert_eq!((old(&lab), has_secret(&lab)), (vec![(0, None, 1)], false));
        }
      }

      #[test]
      fn it_waits_no_longer_when_the_old_address_is_gone() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        lab.run(1, |_, _| ARRIVED);
        lab.setup.destinations.clear();
        lab.set_setup();
        let gone = Outcome {
          answer: Err(CallFailure::Status(404)),
          verdict: Verdict::Gone,
        };
        lab.run(1, |_, _| gone);
        assert_eq!(old(&lab), [(0, None, 1)]);
      }
    }

    mod resume {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_ends_a_start_at_an_old_address_whose_answer_it_missed() {
        for (destinations, expected) in [
          (vec![], vec!["1 end nas"]),
          (vec![webhook(1, "http://box.lan/new")], vec!["1 end nas", "1 start nas"]),
        ] {
          let mut lab = Lab::new(1);
          lab.start("nas");
          assert_eq!(lab.deliveries.take(lab.now).len(), 1);
          lab.setup.destinations = destinations;
          lab.set_setup();
          lab.restart(1);
          lab.run(100, |_, _| ARRIVED);
          let sent = lab.sent.iter().map(|(_, number, text)| format!("{number} {text}"));
          assert_eq!(sent.collect::<Vec<_>>(), expected);
          assert_eq!(lab.deliveries.old_places(lab.now).count(), 0);
        }
      }

      #[test]
      fn it_goes_on_where_it_was() {
        for scope in [Scope::Destination, Scope::Service] {
          let mut lab = Lab::new(1);
          for host in ["a", "b", "c"] {
            lab.start(host);
          }
          lab.run(
            20,
            |_, text| {
              if text == "start a" { ARRIVED } else { told(3600, scope) }
            },
          );
          lab.end("a");
          lab.sent();
          lab.restart(600);
          assert_eq!(lab.deliveries.next_try(), Some(Duration::from_secs(5 + 3600 - 620)));
          lab.pass(3600);
          lab.run(1, |_, _| ARRIVED);
          let texts: Vec<_> = lab.sent.iter().map(|(.., text)| text.as_str()).collect();
          assert_eq!(texts, ["start b", "start c", "end a"]);
        }
      }

      #[test]
      fn it_repeats_only_the_message_whose_answer_it_missed() {
        let mut lab = Lab::new(1);
        lab.start("a");
        lab.start("b");
        let first = lab.deliveries.take(lab.now).remove(0);
        lab.end("a");
        lab.restart(1);
        lab.pass(1000);
        let again = lab.deliveries.take(lab.now).remove(0);
        assert_eq!(first.message, again.message);
        lab.deliveries.done(lab.now, again.place, ARRIVED);
        lab.run(1, |_, _| ARRIVED);
        let texts: Vec<_> = lab.sent.iter().map(|(.., text)| text.as_str()).collect();
        assert_eq!(texts, ["start b", "end a"]);
      }
    }

    mod set_setup {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_ends_a_start_that_was_on_its_way_when_the_destination_left() {
        for (outcome, expected) in [
          (ARRIVED, vec!["0 1 end nas"]),
          (LOST_ANSWER, vec!["10 1 start nas", "10 1 end nas"]),
          (OFF, vec![]),
          (REFUSED, vec![]),
        ] {
          let mut lab = Lab::new(1);
          lab.start("nas");
          let job = lab.deliveries.take(lab.now).remove(0);
          lab.name(&[]);
          lab.deliveries.done(lab.now, job.place, outcome);
          lab.run(100, |_, _| ARRIVED);
          assert_eq!(lab.sent(), expected);
        }
      }

      #[test]
      fn it_ends_at_a_destination_that_leaves_only_what_that_one_can_have() {
        let mut lab = Lab::new(4);
        lab.start("nas");
        // The first has it, the second may have it, the third cannot, and the fourth hears of it at this moment.
        lab.run(1, |number, _| match number {
          1 | 4 => ARRIVED,
          2 => LOST_ANSWER,
          _ => OFF,
        });
        lab.sent();
        lab.name(&[4]);
        lab.run(100, |_, _| ARRIVED);
        assert_eq!(lab.sent(), ["1 1 end nas", "10 2 start nas", "10 2 end nas"]);
        assert_eq!(lab.status(3).waiting, 0);
      }

      #[test]
      fn it_sends_the_open_alerts_to_a_destination_that_joins() {
        let mut lab = Lab::new(2);
        lab.name(&[1]);
        lab.start("nas");
        lab.run(60, |_, _| ARRIVED);
        lab.name(&[1, 2, 2]);
        lab.run(1, |_, _| ARRIVED);
        lab.name(&[1]);
        lab.run(1, |_, _| ARRIVED);
        lab.name(&[1, 2]);
        lab.run(1, |_, _| ARRIVED);
        assert_eq!(
          lab.sent(),
          ["0 1 start nas", "60 2 start nas", "61 2 end nas", "62 2 start nas"]
        );
      }

      #[test]
      fn it_takes_back_an_end_only_before_it_went_out() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        lab.run(1, |_, _| ARRIVED);
        lab.name(&[]);
        lab.name(&[1]);
        lab.run(1, |_, _| ARRIVED);
        assert_eq!(lab.sent(), ["0 1 start nas"]);
        lab.name(&[]);
        let job = lab.deliveries.take(lab.now).remove(0);
        lab.name(&[1]);
        lab.deliveries.done(lab.now, job.place, ARRIVED);
        lab.run(1, |_, _| ARRIVED);
        assert_eq!(lab.sent(), ["2 1 start nas"]);
      }
    }

    mod take {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_one_message_at_a_time_and_holds_up_nobody_else() {
        let mut lab = Lab::new(2);
        lab.start("a");
        let hangs = lab.deliveries.take(lab.now);
        assert_eq!(hangs.len(), 2);
        let works = hangs[1].place;
        lab.deliveries.done(lab.now, works, ARRIVED);
        lab.end("a");
        lab.start("b");
        for expected in ["end a", "start b"] {
          let jobs = lab.deliveries.take(lab.now);
          assert_eq!(jobs.iter().map(text).collect::<Vec<_>>(), [expected]);
          lab.deliveries.done(lab.now, works, ARRIVED);
        }
        assert!(lab.deliveries.take(lab.now).is_empty());
        assert_eq!(lab.deliveries.next_try(), None);
        assert_eq!(lab.status(1).waiting, 3);
      }

      #[test]
      fn it_keeps_messages_and_their_times_for_days() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        lab.run(10, |_, _| OFF);
        lab.end("nas");
        for _ in 0..3 * 24 * 4 {
          lab.pass(900);
          for job in lab.deliveries.take(lab.now) {
            lab.deliveries.done(lab.now, job.place, OFF);
          }
        }
        lab.pass(900);
        let mut times = Vec::new();
        while let Some(job) = lab.deliveries.take(lab.now).pop() {
          times.push((text(&job), job.message.time()));
          lab.deliveries.done(lab.now, job.place, ARRIVED);
        }
        assert_eq!(
          times,
          [("start nas".to_owned(), 1_000_000), ("end nas".to_owned(), 1_010_000)]
        );
      }
    }

    mod take_changes {
      use std::time::Instant;

      use pretty_assertions::assert_eq;

      use super::*;

      /// The starts of so many new alerts.
      fn starts(count: usize) -> Vec<Change> {
        let alerts = (0..count).map(|number| alert(&number.to_string(), 0));
        let changes = alerts.map(|alert| Change {
          alert,
          at: 0,
          is_end: false,
        });
        changes.collect()
      }

      #[test]
      fn it_gives_up_the_oldest_start_that_was_never_tried_when_too_many_wait() {
        let mut lab = Lab::new(1);
        lab.start("has");
        lab.run(1, |_, _| ARRIVED);
        lab.start("unsure");
        lab.run(1, |_, _| LOST_ANSWER);
        lab.start("old");
        lab.end("old");
        lab.end("has");
        lab.end("unsure");
        for number in 0..place::LINE - 5 {
          lab.start(&number.to_string());
        }
        assert_eq!((lab.status(1).waiting, lab.status(1).lost), (place::LINE, None));
        lab.start("one more");
        // The start and the end of "old" went as one.
        assert_eq!(
          (lab.status(1).waiting, lab.status(1).lost.unwrap().count),
          (place::LINE - 1, 1)
        );
        for _ in 0..3 {
          lab.start("more");
        }
        assert_eq!(
          (lab.status(1).waiting, lab.status(1).lost.unwrap().count),
          (place::LINE, 3)
        );
        lab.sent();
        lab.pass(100);
        lab.run(1, |_, _| ARRIVED);
        let texts: Vec<_> = lab.sent.iter().map(|(.., text)| text.as_str()).collect();
        assert_eq!(texts[..4], ["start unsure", "end has", "end unsure", "start 2"]);
        // What was given up does not come back while its alert is open.
        lab.set_setup();
        lab.end("0");
        assert!(lab.deliveries.take(lab.now).is_empty());
      }

      #[test]
      fn it_keeps_every_end_that_somebody_waits_for() {
        let mut lab = Lab::new(1);
        let hosts: Vec<_> = (0..place::LINE + 5).map(|number| number.to_string()).collect();
        for host in &hosts {
          lab.start(host);
        }
        let mut open = std::mem::take(&mut lab.open);
        while let Some(job) = lab.deliveries.take(lab.now).pop() {
          lab.deliveries.done(lab.now, job.place, ARRIVED);
        }
        assert_eq!(lab.status(1).lost.unwrap().count, 5);
        lab.deliveries.dismiss_lost(id(1));
        for _ in 0..5 {
          lab.start("late");
        }
        let now = lab.now;
        let ends = open.drain(5..).map(|alert| Change {
          alert,
          at: now.wall,
          is_end: true,
        });
        lab.deliveries.take_changes(now, ends.collect());
        lab.start("last");
        // All starts went, and each end stays.
        assert_eq!(
          (lab.status(1).waiting, lab.status(1).lost.unwrap().count),
          (place::LINE, 6)
        );
      }

      #[test]
      fn it_makes_room_for_new_starts_at_every_destination() {
        let mut lab = Lab::new(20);
        lab.deliveries.take_changes(lab.now, starts(place::LINE));
        lab.deliveries.take_changes(lab.now, starts(10));
        for number in 1..=20 {
          let status = lab.status(number);
          assert_eq!((status.waiting, status.lost.unwrap().count), (place::LINE, 10));
        }
        let jobs = lab.deliveries.take(lab.now);
        assert_eq!(jobs.len(), 20);
        for job in jobs {
          lab.deliveries.done(lab.now, job.place, ARRIVED);
        }
        assert!((1..=20).all(|number| lab.status(number).waiting == place::LINE - 1));
      }

      #[ignore = "it measures time, so run it alone and in a release build"]
      #[test]
      fn it_stays_quick_with_full_lines_everywhere() {
        let mut lab = Lab::new(20);
        lab.deliveries.take_changes(lab.now, starts(place::LINE));
        let samples = (0..5).map(|_| {
          let changes = starts(10);
          let start = Instant::now();
          lab.deliveries.take_changes(lab.now, changes);
          // Each destination takes ten starts.
          for _ in 0..10 {
            for job in lab.deliveries.take(lab.now) {
              lab.deliveries.done(lab.now, job.place, ARRIVED);
            }
          }
          lab.deliveries.statuses(lab.now).for_each(drop);
          start.elapsed()
        });
        // Something else on the computer can hold up one of them, but not all.
        let took = samples.min().unwrap();
        // Only a release build has to be fast.
        assert!(cfg!(debug_assertions) || took < Duration::from_millis(100), "{took:?}");
        println!("ten starts took {took:?}");
      }
    }

    mod test {
      use mako_model::TestState;
      use pretty_assertions::assert_eq;

      use super::*;

      fn ask(lab: &mut Lab) -> AlertId {
        lab.deliveries.test(lab.now, id(1)).unwrap()
      }

      fn pager(lab: &mut Lab) {
        let service = Service::PagerDuty {
          key: Some(Secret::new("0")),
          region: Region::Us,
        };
        lab.setup.destinations[0] = Item::new(id(1), Destination::new("Pager", service));
        lab.set_setup();
      }

      fn result(lab: &mut Lab, test: AlertId) -> Option<TestResult> {
        lab.deliveries.test_result(test)
      }

      #[test]
      fn it_closes_a_test_with_its_own_id_and_goes_on_until_that_arrives() {
        let mut lab = Lab::new(1);
        pager(&mut lab);
        lab.start("nas");
        let test = ask(&mut lab);
        let job = lab.deliveries.take(lab.now).remove(0);
        assert_eq!((text(&job), job.message.id()), ("test".to_owned(), test));
        // The end is noted before the test goes out.
        assert!(lab.status(1).may_have_open_test);
        lab.deliveries.done(lab.now, job.place, ARRIVED);
        let end = lab.deliveries.take(lab.now).remove(0);
        assert_eq!((text(&end), end.message.id()), ("close".to_owned(), test));
        lab.deliveries.done(lab.now, end.place, OFF);
        assert_eq!(result(&mut lab, test), Some(TestResult::Arrived(200)));
        lab.pass(10);
        lab.run(1, |_, _| LOST_ANSWER);
        assert!(lab.status(1).may_have_open_test);
        lab.restart(60);
        assert!(lab.status(1).may_have_open_test);
        lab.run(1, |_, _| ARRIVED);
        let texts: Vec<_> = lab.sent.iter().map(|(.., text)| text.as_str()).collect();
        assert_eq!(texts, ["close", "close", "start nas"]);
        assert_eq!((lab.status(1).may_have_open_test, lab.status(1).lost), (false, None));
      }

      #[test]
      fn it_closes_only_what_may_be_open() {
        for (outcome, expected) in [
          (OFF, vec!["test"]),
          (REFUSED, vec!["test"]),
          (LOST_ANSWER, vec!["test", "close"]),
        ] {
          let mut lab = Lab::new(1);
          pager(&mut lab);
          let test = ask(&mut lab);
          lab.run(1, |_, text| if text == "test" { outcome } else { ARRIVED });
          let texts: Vec<_> = lab.sent.iter().map(|(.., text)| text.as_str()).collect();
          assert_eq!(texts, expected);
          assert_eq!(
            result(&mut lab, test),
            Some(TestResult::Failed(outcome.answer.unwrap_err()))
          );
          assert_eq!(lab.status(1).lost, None);
        }
      }

      #[test]
      fn it_counts_an_open_test_when_the_destination_goes() {
        let mut lab = Lab::new(1);
        pager(&mut lab);
        ask(&mut lab);
        lab.run(1, |_, text| if text == "test" { ARRIVED } else { OFF });
        lab.setup.destinations.clear();
        lab.set_setup();
        lab.run(1000, |_, _| OFF);
        let left: Vec<_> = lab.deliveries.old_places(lab.now).collect();
        assert_eq!((left.len(), left[0].may_be_open, left[0].until), (1, 1, None));
      }

      #[test]
      fn it_goes_before_all_that_waits_and_sets_a_destination_going_again() {
        let mut lab = Lab::new(1);
        lab.start("a");
        lab.start("b");
        let refused = Outcome {
          answer: Err(CallFailure::Status(401)),
          verdict: Verdict::KeyRefused,
        };
        lab.run(100, |_, _| refused);
        let test = ask(&mut lab);
        assert_eq!(result(&mut lab, test), None);
        lab.run(1, |_, _| ARRIVED);
        assert_eq!(
          lab.sent(),
          ["0 1 start a", "100 1 test", "100 1 start a", "100 1 start b"]
        );
        assert_eq!(lab.status(1).delivery, Delivery::Works);
      }

      #[test]
      fn it_keeps_the_next_try_when_it_fails() {
        let mut lab = Lab::new(1);
        lab.start("nas");
        lab.run(1, |_, _| OFF);
        ask(&mut lab);
        lab.run(20, |_, _| LOST_ANSWER);
        assert_eq!(lab.sent(), ["0 1 start nas", "1 1 test", "10 1 start nas"]);
        assert_eq!(lab.status(1).failure, Some(CallFailure::NoAnswer));
      }

      #[test]
      fn it_says_at_once_when_nothing_may_go_out() {
        let mut lab = Lab::new(2);
        lab.start("nas");
        let busy = lab.deliveries.take(lab.now);
        // This one waits for the message that is on its way, and the answer to that one asks for a pause.
        let test = ask(&mut lab);
        assert!(lab.deliveries.take(lab.now).is_empty());
        lab.deliveries.done(lab.now, busy[0].place, told(100, Scope::Service));
        assert_eq!(result(&mut lab, test), Some(TestResult::ToldToWait(1_100_000)));
        lab.pass(10);
        let other = lab.deliveries.test(lab.now, id(2)).unwrap();
        assert_eq!(result(&mut lab, other), Some(TestResult::ToldToWait(1_100_000)));
        lab.pass(100);
        let gone = Outcome {
          answer: Err(CallFailure::Status(404)),
          verdict: Verdict::Gone,
        };
        lab.deliveries.done(lab.now, busy[1].place, gone);
        let other = lab.deliveries.test(lab.now, id(2)).unwrap();
        assert_eq!(result(&mut lab, other), Some(TestResult::Gone));
        assert_eq!(lab.deliveries.test(lab.now, id(9)), None);
      }

      #[test]
      fn it_says_the_longer_of_two_waits_of_a_service() {
        for waits in [[100, 10], [10, 100]] {
          let mut lab = Lab::new(3);
          lab.name(&[1, 2]);
          lab.start("nas");
          let jobs = lab.deliveries.take(lab.now);
          assert_eq!(jobs.len(), 2);
          for (job, seconds) in jobs.iter().zip(waits) {
            lab.deliveries.done(lab.now, job.place, told(seconds, Scope::Service));
          }
          let test = lab.deliveries.test(lab.now, id(3)).unwrap();
          assert_eq!(result(&mut lab, test), Some(TestResult::ToldToWait(1_100_000)));
        }
      }

      #[test]
      fn it_sends_one_test_for_several_calls_within_five_seconds() {
        let mut lab = Lab::new(1);
        assert_eq!(lab.status(1).test, None);
        let first = ask(&mut lab);
        let mut state = TestState {
          is_shared: false,
          result: None,
          started: lab.now.wall,
        };
        assert_eq!(lab.status(1).test, Some(state));
        let job = lab.deliveries.take(lab.now).remove(0);
        lab.pass(9);
        assert_eq!(ask(&mut lab), first);
        state.is_shared = true;
        assert_eq!(lab.status(1).test, Some(state));
        lab.deliveries.done(lab.now, job.place, ARRIVED);
        state.result = Some(TestResult::Arrived(200));
        assert_eq!(lab.status(1).test, Some(state));
        lab.pass(4);
        assert_eq!(ask(&mut lab), first);
        assert!(lab.deliveries.take(lab.now).is_empty());
        lab.pass(1);
        assert_ne!(ask(&mut lab), first);
        assert!(!lab.status(1).test.unwrap().is_shared);
        assert_eq!(lab.deliveries.take(lab.now).len(), 1);
        // It is no alert.
        assert_eq!((lab.status(1).waiting, lab.status(1).lost), (0, None));
      }
    }
  }

  mod is_same_place {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_tells_the_regions_of_pagerduty_apart() {
      let pager = |region| Service::PagerDuty {
        key: None,
        region,
      };
      let results = [Region::Eu, Region::Us].map(|region| is_same_place(&pager(Region::Eu), &pager(region)));
      assert_eq!(results, [true, false]);
    }
  }
}
