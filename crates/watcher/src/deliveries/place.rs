use std::{
  collections::{BTreeMap, HashMap},
  sync::Arc,
  time::Duration,
};

use getset::{CopyGetters, Getters};
use mako_model::{
  AlertId, CallFailure, Delivery, DestinationHealth, ItemId, Lost, OldPlace, PlaceId, Service, ServiceKind, TestResult,
  TestState,
};
use serde::{Deserialize, Serialize};

use super::{Job, timer::Timer};
use crate::{
  alerts::Now,
  destination,
  message::{Kind, Message, Outcome, Scope, Verdict, Wait},
};

/// The longest wait that a service can ask for.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// How long to wait after the first failure. It doubles with each one that follows.
const FIRST: Duration = Duration::from_secs(10);
/// How long to wait after a service refused the key or the address.
const HOUR: Duration = Duration::from_secs(60 * 60);
/// How long the watcher tries to end alerts at an address that the user took away.
const LEAVING: Duration = Duration::from_secs(10 * 60);
/// How many messages may wait.
pub(super) const LINE: usize = 10_000;
const LONGEST: Duration = Duration::from_secs(15 * 60);
/// How long after a test the next one can go out.
const PAUSE: Duration = Duration::from_secs(5);
/// The shortest time between two tries, also when a service asks for less.
const SHORTEST: Duration = Duration::from_secs(1);

/// Why nothing goes out for a while.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Hold {
  /// It did not work, and the watcher tries again by itself.
  Failed,
  /// The key or the address was refused.
  Refused,
  /// The service said how long.
  Told,
}

/// An alert that a destination heard of, or should hear of.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Known {
  /// The end of the alert, while it waits.
  end: Option<i64>,
  /// Whether the start arrived.
  has: bool,
  /// Its rule sends it here, or did when the alert ended. Otherwise this destination only has to hear that it is over.
  is_wanted: bool,
  /// It came back while its end was on its way, so a new start has to follow.
  returns: bool,
  /// The start of the alert, while it waits. A start that was given up does not come back.
  start: Option<i64>,
  /// What the start says.
  text: Arc<Message>,
}

impl Known {
  /// Whether this destination should no longer have it and no end waits yet.
  const fn is_left(&self) -> bool {
    !self.is_wanted && self.end.is_none()
  }
}

/// An address that the user took away, while the watcher ends what is open there.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
struct Leaving {
  /// How many alerts it has or may have.
  had: usize,
  /// The time is up. Each end that is left gets one last try.
  is_last: bool,
  /// How many ends it never got.
  missed: usize,
  until: Timer,
}

/// The line of messages that wait for one address, and what is known there.
#[derive(Clone, CopyGetters, Debug, Deserialize, Getters, Serialize)]
pub(super) struct Place {
  alerts: HashMap<AlertId, Known>,
  /// When a message last arrived.
  arrived: Option<i64>,
  #[getset(get_copy = "pub(super)")]
  destination: ItemId,
  /// Since when it fails, and why the last time.
  failing: Option<(i64, CallFailure)>,
  /// How often it failed in a row.
  failures: u32,
  hold: Option<(Hold, Timer)>,
  #[getset(get_copy = "pub(super)")]
  id: PlaceId,
  /// The service says that this address will never work again.
  is_gone: bool,
  /// The header changed while the message or the test was on its way that is there now.
  #[serde(skip)]
  is_outdated: bool,
  leaving: Option<Leaving>,
  /// What waits, the oldest first.
  line: BTreeMap<i64, Step>,
  lost: Option<Lost>,
  /// What the user calls it.
  name: String,
  /// The message that is on its way, and whether an earlier try of it may have arrived.
  #[serde(skip)]
  sending: Option<(i64, bool)>,
  #[getset(get = "pub(super)")]
  service: Service,
  #[serde(skip)]
  test: Option<Test>,
}

impl Place {
  pub(super) fn new(destination: ItemId, name: &str, service: Service) -> Self {
    Self {
      alerts: HashMap::new(),
      arrived: None,
      destination,
      failing: None,
      failures: 0,
      hold: None,
      id: PlaceId::random().expect("the system gives random numbers"),
      is_gone: false,
      is_outdated: false,
      leaving: None,
      line: BTreeMap::new(),
      lost: None,
      name: name.to_owned(),
      sending: None,
      service,
      test: None,
    }
  }

  /// Forgets how many messages never arrived.
  pub(super) fn dismiss_lost(&mut self) {
    self.lost = None;
  }

  /// Takes in what came of the message that was on its way. It gives a wait that holds for the whole service.
  pub(super) fn done(&mut self, now: Now, outcome: Outcome) -> Option<Timer> {
    let Some((at, was_unsure)) = self.sending.take() else {
      return self.done_test(now, outcome);
    };
    let alert = self.line[&at].alert;
    let told = self.judge(now, outcome);
    match outcome.verdict {
      Verdict::Arrived(_) => self.arrive(at, now),
      Verdict::MessageRefused => self.give_up(at, was_unsure, now),
      Verdict::Gone | Verdict::KeyRefused | Verdict::TryLater(_) => {
        let step = self.line.get_mut(&at).expect("a message on its way stays in the line");
        // An answer that was lost once stays lost, whatever the next try brings.
        step.is_unsure = was_unsure || is_unsure(outcome);
      }
    }
    // The last try leaves nothing behind, however it went.
    if self.leaving.is_some_and(|leaving| leaving.is_last) {
      self.hold = None;
      if self.line.contains_key(&at) {
        self.give_up(at, false, now);
      }
    }
    if self.is_leaving() {
      self.settle(now);
    } else {
      // The answer changed nothing for the other alerts, and there can be thousands.
      self.settle_alert(alert, now);
    }
    told
  }

  /// Puts the end of an alert in the line, if its start is there or before it in the line.
  pub(super) fn end(&mut self, message: &Arc<Message>, now: Now) {
    let Some(known) = self.alerts.get_mut(&message.id()) else {
      return;
    };
    known.returns = false;
    if known.end.is_some() {
      return;
    }
    if known.start.is_none() && !known.has {
      self.alerts.remove(&message.id());
      return;
    }
    known.is_wanted = true;
    known.end = Some(push(&mut self.line, message.id(), What::End(message.clone())));
    self.limit(now);
  }

  pub(super) fn has_latency(&self) -> bool {
    // Each queued end keeps the corresponding start until delivery.
    self
      .alerts
      .values()
      .any(|known| known.text.facts().is_some_and(|facts| facts.kind() == Kind::Latency))
  }

  /// Whether the time is up at an address that the user took away.
  pub(super) fn is_last(&self, now: Now) -> bool {
    self.leaving.is_some_and(|leaving| leaving.until.is_over(now))
  }

  /// Whether the user took this address away.
  pub(super) const fn is_leaving(&self) -> bool {
    self.leaving.is_some()
  }

  /// Whether each alert and the messages about it in the line point at one another, as the rest of the code expects of
  /// what it reads from the file.
  pub(super) fn is_linked(&self) -> bool {
    let has = |at: Option<i64>, id: AlertId, is_start: bool| {
      at.is_none_or(|at| {
        self
          .line
          .get(&at)
          .is_some_and(|step| step.alert == id && matches!(step.what, What::Start) == is_start)
      })
    };
    let mut alerts = self.alerts.iter();
    let are_alerts_linked =
      alerts.all(|(id, known)| known.text.id() == *id && has(known.start, *id, true) && has(known.end, *id, false));
    are_alerts_linked
      && self.line.iter().all(|(at, step)| {
        let known = self.alerts.get(&step.alert);
        match &step.what {
          What::End(message) => message.id() == step.alert && known.is_some_and(|known| known.end == Some(*at)),
          What::Start => known.is_some_and(|known| known.start == Some(*at)),
          What::TestEnd(_) => true,
        }
      })
  }

  /// Follows an address no more that the user took away, but for the ends of what it has or may have.
  pub(super) fn leave(&mut self, now: Now) {
    for known in self.alerts.values_mut() {
      known.is_wanted = false;
      known.returns = false;
    }
    self.leaving = Some(Leaving {
      had: 0,
      is_last: false,
      missed: 0,
      until: Timer::new(now, LEAVING),
    });
    self.settle(now);
  }

  /// What is left to do at an address that the user took away, or what stays open there once that is over.
  pub(super) fn old(&self, now: Now) -> Option<OldPlace> {
    let leaving = self.leaving?;
    // The last tries can take a while when many ends are left and nobody answers.
    let is_late = now.steady > leaving.until.until() + LEAVING;
    let is_over = self.is_gone || is_late || self.line.is_empty() && !self.is_busy();
    let may_be_open = match self.service.kind() {
      // Nothing that the watcher sends can close an issue.
      ServiceKind::Sentry => leaving.had,
      _ => leaving.missed + self.line.len(),
    };
    Some(OldPlace {
      id: self.id,
      may_be_open,
      name: self.name.clone(),
      service: self.service.kind(),
      to_end: if is_over { 0 } else { self.line.len() },
      until: (!is_over).then(|| leaving.until.wall(now)),
    })
  }

  /// Answers a test that may not go out. `told` is a wait that holds for the whole service.
  pub(super) fn refuse_test(&mut self, now: Now, told: Option<Timer>) {
    let own = self
      .hold
      .filter(|(hold, _)| *hold == Hold::Told)
      .map(|(_, timer)| timer);
    let waits = [own, told].into_iter().flatten().filter(|timer| !timer.is_over(now));
    let wait = waits.max_by_key(|timer| timer.until());
    let Some(test) = &mut self.test else {
      return;
    };
    if !matches!(test.stage, Stage::Waits) {
      return;
    }
    if self.is_gone || self.leaving.is_some() {
      test.stage = Stage::Done(TestResult::Gone, now.steady);
    } else if let Some(wait) = wait {
      test.stage = Stage::Done(TestResult::ToldToWait(wait.wall(now)), now.steady);
    }
  }

  /// Goes on after a restart.
  pub(super) fn resume(&mut self, now: Now) {
    if let Some((_, timer)) = &mut self.hold {
      timer.resume(now);
    }
    if let Some(leaving) = &mut self.leaving {
      leaving.until.resume(now);
      // Nobody hears any more what came of a start that was on its way, so its end follows and not another try.
      self.settle(now);
    }
  }

  /// Brings what this destination knows in line with the alerts that it should know, by the text of their starts.
  pub(super) fn set_alerts(&mut self, open: &HashMap<AlertId, Arc<Message>>, now: Now) {
    let mut texts: Vec<_> = open.iter().collect();
    texts.sort_unstable_by_key(|(_, text)| text.time());
    for (id, text) in texts {
      let Some(known) = self.alerts.get_mut(id) else {
        self.start(text, now);
        continue;
      };
      let Some(end) = known.end else {
        known.is_wanted = true;
        continue;
      };
      if self.sending.is_some_and(|(at, _)| at == end) || self.line[&end].is_unsure {
        known.returns = true;
      } else {
        known.is_wanted = true;
        known.end = None;
        self.line.remove(&end);
      }
    }
    for (id, known) in &mut self.alerts {
      if !open.contains_key(id) {
        known.returns = false;
        // An alert with its end in the line is over already.
        known.is_wanted = known.end.is_some();
      }
    }
    self.settle(now);
  }

  /// Takes a change that leaves the address as it is, such as another name or header.
  pub(super) fn set_service(&mut self, name: &str, service: &Service) {
    name.clone_into(&mut self.name);
    if self.service == *service {
      return;
    }
    self.service = service.clone();
    self.is_outdated = self.is_busy();
    if matches!(self.hold, Some((Hold::Refused, _))) {
      self.hold = None;
    }
  }

  /// Puts the start of an alert in the line.
  pub(super) fn start(&mut self, text: &Arc<Message>, now: Now) {
    let known = Known {
      end: None,
      has: false,
      is_wanted: true,
      returns: false,
      start: Some(push(&mut self.line, text.id(), What::Start)),
      text: text.clone(),
    };
    self.alerts.insert(text.id(), known);
    self.limit(now);
  }

  /// Whether the next `take` begins with the last tries at an address that the user took away.
  pub(super) fn starts_last(&self, now: Now) -> bool {
    self.is_last(now) && self.leaving.is_some_and(|leaving| !leaving.is_last)
  }

  /// How it does. `told` is a wait that holds for its whole service.
  pub(super) fn status(&self, now: Now, told: Option<Timer>) -> DestinationHealth {
    let told = told.filter(|timer| !timer.is_over(now));
    let hold = self.hold.filter(|(_, timer)| !timer.is_over(now));
    let delivery = match (self.hold, self.failing) {
      _ if self.is_gone => Delivery::Gone,
      (Some((Hold::Refused, _)), _) => Delivery::Refused,
      _ if told.is_some() || matches!(hold, Some((Hold::Told, _))) => Delivery::ToldToWait,
      (_, Some(_)) => Delivery::Fails,
      _ if self.arrived.is_some() => Delivery::Works,
      _ => Delivery::NeverUsed,
    };
    let until = hold.map(|(_, timer)| timer).into_iter().chain(told);
    let until = until.max_by_key(|timer| timer.until());
    DestinationHealth {
      arrived: self.arrived,
      delivery,
      destination: self.destination,
      failing_since: self.failing.map(|(since, _)| since),
      failure: self.failing.map(|(_, failure)| failure),
      lost: self.lost,
      may_have_open_test: self.line.values().any(|step| matches!(step.what, What::TestEnd(_))),
      next_try: until.filter(|_| !self.is_gone).map(|timer| timer.wall(now)),
      test: self.test.as_ref().map(Test::state),
      waiting: self.line.len(),
      waiting_since: self.line.values().next().map(|step| self.message(step).time()),
    }
  }

  /// Gives the next message to send, if one may go out now.
  pub(super) fn take(&mut self, now: Now) -> Option<Job> {
    if self.starts_last(now)
      && let Some(leaving) = &mut self.leaving
    {
      leaving.is_last = true;
      self.hold = None;
    }
    if self.is_busy() {
      return None;
    }
    self.is_outdated = false;
    if let Some(job) = self.take_test() {
      return Some(job);
    }
    let is_held = self.hold.is_some_and(|(_, timer)| !timer.is_over(now));
    if self.is_gone || is_held {
      return None;
    }
    let (&at, step) = self.line.first_key_value()?;
    let message = self.message(step).clone();
    let step = self.line.get_mut(&at)?;
    self.sending = Some((at, step.is_unsure));
    // If the watcher stops from here on, it never hears the answer. The file has to say so before the message goes out.
    step.is_unsure = true;
    Some(Job {
      is_test_end: matches!(step.what, What::TestEnd(_)),
      message,
      place: self.id,
      service: self.service.clone(),
    })
  }

  /// Takes over how many messages never arrived at the last address of the same destination.
  pub(super) fn take_lost(&mut self, other: &mut Self) {
    self.lost = other.lost.take();
  }

  /// Asks for a test, which goes out before all that waits, and gives its ID. While one is under way and shortly after
  /// it, that is the ID of the same one.
  pub(super) fn test(&mut self, now: Now) -> AlertId {
    if let Some(test) = &mut self.test {
      let is_over = matches!(test.stage, Stage::Done(_, at) if now.steady >= at + PAUSE);
      if !is_over {
        test.is_shared = true;
        return test.message.id();
      }
    }
    let message = Arc::new(Message::test(now.wall));
    let id = message.id();
    self.test = Some(Test {
      is_shared: false,
      message,
      stage: Stage::Waits,
    });
    id
  }

  /// What came of a test, or nothing while it is under way.
  pub(super) fn test_result(&self, test: AlertId) -> Option<Option<TestResult>> {
    let known = self.test.as_ref().filter(|known| known.message.id() == test)?;
    Some(known.result())
  }

  /// A message arrived.
  fn arrive(&mut self, at: i64, now: Now) {
    self.arrived = Some(now.wall);
    let step = self.line.remove(&at).expect("a message on its way stays in the line");
    match step.what {
      What::End(_) => self.forget(step.alert, now),
      What::TestEnd(_) => {}
      What::Start => {
        if let Some(known) = self.alerts.get_mut(&step.alert) {
          known.has = true;
          known.start = None;
        }
      }
    }
  }

  /// Takes in what came of a test.
  fn done_test(&mut self, now: Now, outcome: Outcome) -> Option<Timer> {
    let test = self.test.as_mut()?;
    let Stage::Sent(closing) = test.stage else {
      return None;
    };
    let result = match (outcome.verdict, outcome.answer) {
      (Verdict::Gone, _) => TestResult::Gone,
      (_, Ok(status)) => TestResult::Arrived(status),
      (_, Err(failure)) => TestResult::Failed(failure),
    };
    test.stage = Stage::Done(result, now.steady);
    if let Some(closing) = closing
      && !matches!(outcome.verdict, Verdict::Arrived(_))
      && !is_unsure(outcome)
    {
      self.line.remove(&closing);
    }
    match (outcome.verdict, outcome.answer) {
      // The service works. It has something against this one message.
      (Verdict::MessageRefused, _) => None,
      // The messages that wait keep the times of their next tries.
      (Verdict::TryLater(None), Err(failure)) => {
        let since = self.failing.map_or(now.wall, |(since, _)| since);
        self.failing = Some((since, failure));
        None
      }
      (verdict, _) => {
        if let Verdict::Arrived(_) = verdict {
          self.arrived = Some(now.wall);
        }
        self.judge(now, outcome)
      }
    }
  }

  /// Takes the starts out of the line of an address that the user took away. It only gets the ends of those that it may
  /// have.
  fn drop_starts(&mut self) {
    let Some(leaving) = &mut self.leaving else {
      return;
    };
    self.alerts.retain(|_, known| {
      if let Some(start) = known.start {
        if self.sending.is_some_and(|(at, _)| at == start) {
          return true;
        }
        known.start = None;
        known.has = self.line.remove(&start).is_some_and(|step| step.is_unsure);
      }
      if !known.has
        && let Some(end) = known.end
      {
        self.line.remove(&end);
      }
      known.has
    });
    leaving.had = leaving.had.max(self.alerts.len());
  }

  /// The end of an alert went out, or never will.
  fn forget(&mut self, alert: AlertId, now: Now) {
    if let Some(known) = self.alerts.remove(&alert)
      && known.returns
    {
      self.start(&Arc::new(known.text.again()), now);
    }
  }

  /// Takes a message out of the line that will never arrive.
  fn give_up(&mut self, at: i64, was_unsure: bool, now: Now) {
    let step = self
      .line
      .remove(&at)
      .expect("a message that is given up is in the line");
    if let Some(leaving) = &mut self.leaving {
      leaving.missed += usize::from(!matches!(step.what, What::Start));
    }
    let lost = self.lost.map_or(0, |lost| lost.count);
    self.lost = Some(Lost {
      count: lost + 1,
      last: now.wall,
    });
    let Some(known) = self.alerts.get_mut(&step.alert) else {
      return;
    };
    match step.what {
      What::End(_) => self.forget(step.alert, now),
      What::TestEnd(_) => {}
      What::Start => {
        known.start = None;
        // An earlier try may be there, and then its end has to follow.
        known.has = was_unsure;
        if let (false, Some(end)) = (was_unsure, known.end) {
          self.line.remove(&end);
          self.alerts.remove(&step.alert);
        }
      }
    }
  }

  /// Whether a message is on its way.
  const fn is_busy(&self) -> bool {
    let is_testing = matches!(
      self.test,
      Some(Test {
        stage: Stage::Sent(_),
        ..
      })
    );
    self.sending.is_some() || is_testing
  }

  /// Sets when the next message goes out, and gives a wait that holds for the whole service.
  fn judge(&mut self, now: Now, outcome: Outcome) -> Option<Timer> {
    let asked = match outcome.verdict {
      Verdict::Arrived(asked) | Verdict::TryLater(asked) => asked,
      Verdict::Gone | Verdict::KeyRefused | Verdict::MessageRefused => None,
    };
    let failure = outcome.answer.err();
    self.hold = None;
    match outcome.verdict {
      Verdict::Arrived(_) | Verdict::MessageRefused => {
        self.failing = None;
        self.failures = 0;
      }
      Verdict::Gone | Verdict::KeyRefused | Verdict::TryLater(_) => {
        let since = self.failing.map_or(now.wall, |(since, _)| since);
        self.failing = failure.map(|failure| (since, failure));
        self.failures += 1;
      }
    }
    let pause = match outcome.verdict {
      Verdict::Arrived(_) | Verdict::MessageRefused => Duration::ZERO,
      Verdict::Gone => {
        self.is_gone = true;
        return None;
      }
      Verdict::KeyRefused => {
        // The service refused a header that is gone, and nobody knows yet what it says of the new one.
        self.hold = (!self.is_outdated).then(|| (Hold::Refused, Timer::new(now, HOUR)));
        return None;
      }
      Verdict::TryLater(_) => FIRST.saturating_mul(1 << (self.failures - 1).min(10)).min(LONGEST),
    };
    let Some(Wait {
      scope,
      time,
    }) = asked
    else {
      self.hold = (!pause.is_zero()).then(|| (Hold::Failed, Timer::new(now, pause)));
      return None;
    };
    // The time of the service counts, unless it asks again and again for less than it needs.
    let least = if self.failures > 1 { pause } else { SHORTEST };
    let timer = Timer::new(now, time.clamp(least, DAY));
    self.hold = Some((Hold::Told, timer));
    (scope == Scope::Service).then_some(timer)
  }

  /// Makes room when too many messages wait: the oldest start that was never tried goes, with its end.
  fn limit(&mut self, now: Now) {
    while self.line.len() > LINE {
      let is_untried = |step: &Step| matches!(step.what, What::Start) && !step.is_unsure;
      let Some((&oldest, _)) = self.line.iter().find(|(_, step)| is_untried(step)) else {
        return;
      };
      self.give_up(oldest, false, now);
    }
  }

  fn message<'a>(&'a self, step: &'a Step) -> &'a Arc<Message> {
    match &step.what {
      What::End(message) | What::TestEnd(message) => message,
      What::Start => &self.alerts[&step.alert].text,
    }
  }

  /// Ends the alerts here that this destination should no longer have.
  fn settle(&mut self, now: Now) {
    self.drop_starts();
    let left = self.alerts.values().filter(|known| known.is_left());
    let mut left: Vec<_> = left.map(|known| (known.text.time(), known.text.id())).collect();
    left.sort_unstable_by_key(|(time, _)| *time);
    for (_, id) in left {
      self.settle_alert(id, now);
    }
  }

  /// Ends one alert, if this destination should no longer have it.
  fn settle_alert(&mut self, id: AlertId, now: Now) {
    let Some(known) = self.alerts.get(&id).filter(|known| known.is_left()) else {
      return;
    };
    match known.start {
      // Its answer says whether an end has to follow.
      Some(at) if self.sending.is_some_and(|(sending, _)| sending == at) => {}
      Some(at) if !self.line[&at].is_unsure => {
        self.line.remove(&at);
        self.alerts.remove(&id);
      }
      None if !known.has => {
        self.alerts.remove(&id);
      }
      _ => {
        let end = Arc::new(known.text.ended(now.wall));
        let at = push(&mut self.line, id, What::End(end));
        self.alerts.get_mut(&id).expect("it was there").end = Some(at);
      }
    }
  }

  /// Gives the test that waits, if there is one.
  fn take_test(&mut self) -> Option<Job> {
    let test = self.test.as_mut()?;
    if !matches!(test.stage, Stage::Waits) {
      return None;
    }
    // The end is in the line before the test goes out, so that nothing stays open if the watcher stops in between.
    let closing = destination::test_stays_open(&self.service).then(|| {
      let at = self.line.first_key_value().map_or(0, |(at, _)| at - 1);
      let step = Step {
        alert: test.message.id(),
        is_unsure: false,
        what: What::TestEnd(test.message.clone()),
      };
      self.line.insert(at, step);
      at
    });
    test.stage = Stage::Sent(closing);
    Some(Job {
      is_test_end: false,
      message: test.message.clone(),
      place: self.id,
      service: self.service.clone(),
    })
  }
}

#[derive(Clone, Copy, Debug)]
enum Stage {
  Done(TestResult, Duration),
  /// It is on its way. Its end has this place in the line, where the service needs one.
  Sent(Option<i64>),
  Waits,
}

/// One message in the line.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Step {
  alert: AlertId,
  /// A try went out whose answer never came, so the message may be there.
  is_unsure: bool,
  what: What,
}

/// The last test that somebody asked for. It does not outlive the watcher, but its end in the line does.
#[derive(Clone, Debug)]
struct Test {
  /// Somebody else asked too, and got this one.
  is_shared: bool,
  message: Arc<Message>,
  stage: Stage,
}

impl Test {
  const fn result(&self) -> Option<TestResult> {
    match self.stage {
      Stage::Done(result, _) => Some(result),
      Stage::Sent(_) | Stage::Waits => None,
    }
  }

  fn state(&self) -> TestState {
    TestState {
      is_shared: self.is_shared,
      result: self.result(),
      started: self.message.time(),
    }
  }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum What {
  End(Arc<Message>),
  /// `Known` has its text.
  Start,
  /// It closes a test.
  TestEnd(Arc<Message>),
}

/// Whether the service may have taken a message without a word that says so.
fn is_unsure(outcome: Outcome) -> bool {
  let has_answer = matches!(outcome.answer, Err(CallFailure::Redirect | CallFailure::Status(429)));
  matches!(outcome.verdict, Verdict::TryLater(_)) && outcome.may_have_arrived() && !has_answer
}

/// Puts a message at the end of the line, and gives its place there.
fn push(line: &mut BTreeMap<i64, Step>, alert: AlertId, what: What) -> i64 {
  let at = line.last_key_value().map_or(0, |(at, _)| at + 1);
  let step = Step {
    alert,
    is_unsure: false,
    what,
  };
  line.insert(at, step);
  at
}

#[cfg(test)]
impl Place {
  /// When the time is up at an address that the user took away, by the steady clock.
  pub(super) fn last_try(&self) -> Option<Duration> {
    self.leaving.map(|leaving| leaving.until.until())
  }

  /// When something may go out, by the steady clock. It is nothing when nothing can.
  pub(super) fn next_try(&self) -> Option<Duration> {
    if self.is_busy() {
      return None;
    }
    if matches!(
      self.test,
      Some(Test {
        stage: Stage::Waits,
        ..
      })
    ) {
      return Some(Duration::ZERO);
    }
    let is_waiting = !self.is_gone && !self.line.is_empty();
    is_waiting.then(|| self.hold.map_or(Duration::ZERO, |(_, timer)| timer.until()))
  }
}
