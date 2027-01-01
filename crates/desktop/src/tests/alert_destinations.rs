use gpui_kit::Role;
use mako_model::{
  CallFailure, Condition, Delivery, Destination, DestinationHealth, EditRefusal, Header, Item, Lost, OldPlace, PlaceId,
  Region, Rule, RuleHosts, Secret, Service, ServiceKind, Setup, TestAnswer, TestResult, TestState, Watching,
};
use mako_monitor::{
  WatcherState,
  daemon::way::{Answer, stand_in::Reaction},
};
use pretty_assertions::assert_eq;

use super::{
  alert_forms::{Lab, asked, refused, saved_as},
  alerts::{id, watcher, watching},
  *,
};
use crate::screens::alerts::Page;

const MINUTE: i64 = 60_000;

impl Stage {
  fn destinations(&mut self, watching: Watching) {
    self.show_watcher(watcher(WatcherState::Watching, Some((watching, 0))));
  }

  fn moment(&mut self, at: i64, now: i64) -> String {
    self.read(|mako| crate::format::moment(at, now, mako.settings.clock()))
  }
}

fn discord() -> Service {
  Service::Discord {
    address: secret("https://discord.com/api/webhooks/1/SECRET"),
  }
}

/// One that got nothing through for five minutes, with two messages that wait.
fn failing(delivery: Delivery, failure: CallFailure) -> DestinationHealth {
  let now = mako_model::now();
  DestinationHealth {
    failing_since: Some(now - 5 * MINUTE),
    failure: Some(failure),
    next_try: Some(now + MINUTE),
    waiting: 2,
    waiting_since: Some(now - 6 * MINUTE),
    ..health(delivery)
  }
}

fn health(delivery: Delivery) -> DestinationHealth {
  DestinationHealth {
    delivery,
    ..watching().destinations[0]
  }
}

fn of(kind: &str, number: u8) -> String {
  format!("destination-{kind}{}", String::from(id(number)))
}

fn old_place(name: &str, service: ServiceKind, to_end: usize, may_be_open: usize, until: Option<i64>) -> OldPlace {
  OldPlace {
    id: PlaceId::random().unwrap(),
    may_be_open,
    name: name.into(),
    service,
    to_end,
    until,
  }
}

fn pager_duty(region: Region) -> Service {
  Service::PagerDuty {
    key: secret("SECRETSECRETSECRETSECRETSECRET00"),
    region,
  }
}

fn secret(text: &str) -> Option<Secret> {
  Some(Secret::new(text))
}

fn sentry() -> Service {
  Service::Sentry {
    dsn: secret("https://SECRET@o0.ingest.sentry.io/77"),
  }
}

fn tested(result: TestResult) -> Answer {
  Answer::Tested {
    answer: Some(TestAnswer::Tested {
      may_stay_open: false,
      result,
    }),
  }
}

/// How many tests went out.
fn tests(lab: &Lab) -> usize {
  asked(&lab.watcher, "\"type\":\"test\"")
}

fn webhook(address: &str) -> Service {
  Service::Webhook {
    address: secret(address),
    header: None,
  }
}

/// A watcher with these destinations, from number 40 on, and no rules.
fn with(destinations: Vec<(&str, Service, DestinationHealth)>) -> Watching {
  let mut watching = watching();
  let setup = Setup {
    destinations: (40..)
      .zip(&destinations)
      .map(|(number, (name, service, _))| Item::new(id(number), Destination::new(name, service.clone())))
      .collect(),
    ..Setup::default()
  };
  watching.setup.destinations = setup.shown().destinations;
  watching.setup.rules.clear();
  watching.destinations = (40..)
    .zip(destinations)
    .map(|(number, (.., health))| DestinationHealth {
      destination: id(number),
      ..health
    })
    .collect();
  watching
}

#[test]
fn it_dismisses_messages_that_never_arrived_for_every_mako() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  let mut list = watching();
  let last = list.now - MINUTE;
  for health in &mut list.destinations {
    health.lost = Some(Lost {
      count: 3,
      last,
    });
  }
  lab.show(list.clone());
  lab.pass("the box did not come", |stage| stage.find(of("lost-", 10)).is_some());
  let time = lab.stage.moment(last, list.now);
  let text = lab.stage.label(&of("lost-", 10)).unwrap();
  assert!(
    text.starts_with(&format!("3 messages never arrived, the last one {time}.")),
    "{text}"
  );
  lab.stage.save("destinations-lost");

  let dismiss = SharedString::from(of("dismiss-", 10));
  // A click does not move the focus, and a key does.
  while lab.stage.find(dismiss.to_string()).unwrap().focused() != Some(true) {
    lab.stage.press(&["tab"]);
  }
  lab.say(refused(EditRefusal::CannotWrite));
  lab.stage.click(dismiss.clone());
  lab.pass("the refusal did not come", |stage| {
    stage.label(&of("lost-note-", 10)).as_deref() == Some("Not dismissed: the watcher could not write its file.")
  });
  lab.say(saved_as(id(10), None));
  lab.stage.click(dismiss.clone());
  list.changes += 1;
  list.destinations[0].lost = None;
  lab.show(list.clone());
  lab.pass("the box stays", |stage| stage.find(of("lost-", 10)).is_none());
  assert_eq!(lab.sent(), 2);
  // Its button is gone, so the focus is on its row.
  assert_eq!(lab.stage.find(of("", 10)).unwrap().focused(), Some(true));

  // Another Mako removes it, and the focus goes to the next one.
  list.setup.destinations.remove(0);
  list.destinations.remove(0);
  lab.show(list);
  lab.pass("the row stays", |stage| stage.find(of("", 10)).is_none());
  assert_eq!(lab.stage.find(of("", 11)).unwrap().focused(), Some(true));
}

#[test]
fn it_has_words_for_each_reason() {
  let mut stage = Stage::with_size(1360.0, 2600.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Destinations);
  for (failure, words) in [
    (CallFailure::NoAnswer, "no answer in 10 seconds"),
    (CallFailure::NoConnection, "no connection"),
    (CallFailure::NoSuchAddress, "there is no such address"),
    (CallFailure::NoThread, "the thread in Discord is not there"),
    (CallFailure::NotTrusted, "its certificate is not trusted"),
    (CallFailure::Redirect, "it points to another address"),
    (
      CallFailure::Status(400),
      "the service did not accept this message (answer 400)",
    ),
    (CallFailure::Status(401), "the key was refused (answer 401)"),
    (CallFailure::Status(404), "nothing is at that address (answer 404)"),
    (
      CallFailure::Status(418),
      "an answer that the watcher does not know (answer 418)",
    ),
    (CallFailure::Status(429), "too many messages (answer 429)"),
    (CallFailure::Status(502), "an error at the service (answer 502)"),
  ] {
    stage.destinations(with(vec![(
      "Home",
      webhook("https://hooks.example.com/x"),
      failing(Delivery::Fails, failure),
    )]));
    let said = stage.label(&of("state-", 40)).unwrap();
    assert!(said.ends_with(&format!(": {words}")), "{said}");
  }
}

#[test]
fn it_lets_nobody_press_anything_in_an_old_list_or_one_that_cannot_be_saved() {
  let mut stage = Stage::with_size(1360.0, 2600.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Destinations);
  let lost = DestinationHealth {
    lost: Some(Lost {
      count: 3,
      last: mako_model::now(),
    }),
    ..health(Delivery::Works)
  };
  let mut list = with(vec![("Home", discord(), lost)]);
  let gone = WatcherState::NoAnswer {
    since: None,
  };
  stage.show_watcher(watcher(gone, Some((list.clone(), 5))));
  let summary = stage.label("destinations-summary").unwrap();
  assert_eq!(summary, "As of the last contact: 1 destination.");
  assert!(stage.label("destinations-lead").unwrap().contains("last knew them"));
  assert!(stage.find(of("lost-", 40)).is_some() && stage.find(of("dismiss-", 40)).is_none());
  list.can_write = false;
  stage.destinations(list.clone());
  assert!(stage.label("destinations-lead").unwrap().contains("cannot write"));
  assert!(stage.find(of("dismiss-", 40)).is_none());
  list.can_write = true;
  stage.destinations(list);
  assert!(stage.find(of("dismiss-", 40)).is_some());
}

#[test]
fn it_names_the_rules_that_use_one_and_asks_again_when_more_do() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  let mut list = watching();
  let down = Condition::HostDown {
    minutes: 5,
  };
  let rule = |name: &str, destinations| Rule::new(name, down, RuleHosts::Every, destinations, None);
  list.setup.rules = vec![
    Item::new(id(20), rule("Host down", vec![id(10)])),
    Item::new(id(22), rule("Both", vec![id(10), id(11)])),
    Item::new(id(23), rule("Only", vec![id(10)])),
  ];
  list.alerts = vec![super::alert_rules::alert(1, 1)];
  list.all_alerts = 1;
  list.destinations[0].waiting = 2;
  lab.show(list.clone());
  lab.pass("the rules did not come", |stage| {
    stage.label("Alerts-tab-Rules").as_deref() == Some("Rules, 3")
  });
  lab.stage.click(SharedString::from(of("remove-", 10)));
  assert_eq!(
    lab.stage.label("removal-question").as_deref(),
    Some(
      "Remove “Home”? 3 rules use it and lose it. Then “Host down” and “Only” send nothing. 2 messages that wait \
       there are dropped. For 10 minutes the watcher tries to send the end of its 1 open alert. Then it forgets the key."
    )
  );
  lab.stage.save("destinations-remove");
  let mut now = list.setup.rules.clone();
  now.push(Item::new(id(24), rule("New", vec![id(10)])));
  lab.say(refused(EditRefusal::StillUsed(now)));
  lab.stage.click("alert-form-save");
  lab.box_says("More rules use “Home” now");
  let question = lab.stage.label("removal-question").unwrap();
  assert!(
    question.starts_with("Remove “Home”? 4 rules use it and lose it. Then “Host down”, “Only” and “New”"),
    "{question}"
  );
}

#[test]
fn it_removes_one_that_no_rule_uses() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  let remove = SharedString::from(of("remove-", 11));
  lab.stage.click(remove);
  assert_eq!(
    lab.stage.label("removal-question").as_deref(),
    Some("Remove “Pager”? No rule uses it.")
  );
  lab.send(saved_as(id(11), None));
  let mut list = watching();
  list.setup.destinations.remove(1);
  list.destinations.remove(1);
  lab.show(list);
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  assert_eq!(asked(&lab.watcher, "\"remove\""), 1);
}

#[test]
fn it_says_how_each_does_and_what_to_do() {
  let now = mako_model::now();
  let works = DestinationHealth {
    arrived: Some(now - MINUTE),
    ..health(Delivery::Works)
  };
  let secret_header = Service::Webhook {
    address: secret("https://sam:SECRET@hooks.example.com:8443/SECRET?key=SECRET"),
    header: Some(Header {
      name: "x-token".into(),
      value: secret("SECRET"),
    }),
  };
  let list = with(vec![
    ("New", discord(), health(Delivery::NeverUsed)),
    ("Good", pager_duty(Region::Eu), works),
    (
      "Again",
      discord(),
      DestinationHealth {
        waiting: 40,
        waiting_since: Some(now - 9 * MINUTE),
        ..works
      },
    ),
    // This one is just on its way.
    (
      "Busy",
      discord(),
      DestinationHealth {
        waiting: 1,
        waiting_since: Some(now),
        ..works
      },
    ),
    (
      "Down",
      webhook("http://192.0.2.20:8123/SECRET"),
      failing(Delivery::Fails, CallFailure::NoConnection),
    ),
    ("Key", sentry(), failing(Delivery::Refused, CallFailure::Status(403))),
    (
      "Header",
      secret_header,
      failing(Delivery::Refused, CallFailure::Status(404)),
    ),
    ("Thread", discord(), failing(Delivery::Refused, CallFailure::NoThread)),
    (
      "Gone",
      discord(),
      DestinationHealth {
        next_try: None,
        waiting: 0,
        waiting_since: None,
        ..failing(Delivery::Gone, CallFailure::Status(404))
      },
    ),
  ]);
  for (width, theme) in [(1360.0, Mode::Dark), (560.0, Mode::Light)] {
    let mut stage = Stage::with_size(width, 4200.0, hosts());
    stage.turn_theme(theme);
    stage.open(Screen::Alerts);
    stage.turn_to(Page::Destinations);
    stage.destinations(list.clone());
    let (sent, since) = (
      stage.moment(now - MINUTE, list.now),
      stage.moment(now - 5 * MINUTE, list.now),
    );
    let (next, oldest) = (
      stage.moment(now + MINUTE, list.now),
      stage.moment(now - 6 * MINUTE, list.now),
    );
    let waits = format!("2 messages wait, the oldest since {oldest}.");
    let expected = [
      (
        "discord.com",
        "Never used".to_owned(),
        "Nothing was sent yet. Send a test to see that it arrives.".to_owned(),
      ),
      (
        "events.eu.pagerduty.com, EU",
        format!("Works, last sent {sent}"),
        String::new(),
      ),
      (
        "discord.com",
        "Works again".into(),
        "40 waiting messages go out now, oldest first. Each keeps the time at which its alert started or ended.".into(),
      ),
      ("discord.com", format!("Works, last sent {sent}"), String::new()),
      (
        "http://192.0.2.20:8123/…",
        format!("Fails since {since}: no connection"),
        format!(
          "The watcher tries again at {next}, with longer waits up to 15 minutes. {waits} They go out once this works. \
           The other destinations are not held up."
        ),
      ),
      (
        "o0.ingest.sentry.io",
        format!("Refused since {since}, answer 403"),
        format!(
          "The service does not accept the DSN. The watcher tries once an hour, next at {next}. Edit it and type a new \
           one. {waits}"
        ),
      ),
      (
        "https://hooks.example.com:8443/…",
        format!("Refused since {since}: nothing is at that address (answer 404)"),
        format!(
          "The service does not accept the address or its secret header. The watcher tries once an hour, next at {next}. \
           Edit it and type a new one. {waits}"
        ),
      ),
      (
        "discord.com",
        format!("Refused since {since}: the thread in Discord is not there"),
        format!(
          "The channel is there, but the thread in the address is not. The watcher tries once an hour, next at {next}. \
           Edit it and type an address with a thread that is there, or with none. {waits}"
        ),
      ),
      (
        "discord.com",
        "Gone".into(),
        "Discord says that this webhook does not exist, and asks not to call it again. The watcher stopped trying, and \
         a test is not possible. Edit it and give it a new address."
          .into(),
      ),
    ];
    assert_eq!(
      stage.label("destinations-summary").as_deref(),
      Some("9 destinations. 5 do not take messages now.")
    );
    for (number, (place, title, help)) in (40..).zip(expected) {
      let said = stage.label(&of("", number)).unwrap();
      assert!(said.contains(&format!(", {place}. ")), "{said}");
      assert!(said.contains(&title) && said.contains(&help), "{said}");
      assert!(!said.contains("SECRET") && !said.contains("sam"), "{said}");
      assert_eq!(said.contains("others on the network can read"), number == 44);
      let state = stage.find(of("state-", number)).unwrap();
      assert!(state.label().unwrap().ends_with(&format!(": {title}")));
      let is_quiet = title.starts_with("Works,");
      assert_eq!(state.role() == Some(Role::Label), is_quiet, "{title}");
      assert_eq!(stage.label(&of("help-", number)).unwrap_or_default(), help);
      assert!(stage.find(of("", number)).unwrap().bounds().right() <= px(width));
    }
    stage.save(&format!("destinations-{width}"));
  }
}

#[test]
fn it_says_when_discord_makes_all_its_destinations_wait() {
  let mut stage = Stage::with_size(1360.0, 2600.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Destinations);
  let told = failing(Delivery::ToldToWait, CallFailure::Status(429));
  let alone = with(vec![
    ("Home", discord(), told),
    ("Den", discord(), health(Delivery::Works)),
    ("Box", webhook("https://hooks.example.com/x"), told),
  ]);
  stage.destinations(alone);
  assert!(!stage.label(&of("help-", 40)).unwrap().contains("for all its webhooks"));
  let own = stage.label(&of("help-", 42)).unwrap();
  assert!(own.starts_with("Your server asked for this pause."), "{own}");
  let both = with(vec![("Home", discord(), told), ("Den", discord(), told)]);
  let until = stage.moment(told.next_try.unwrap(), both.now);
  stage.destinations(both);
  for number in [40, 41] {
    let state = stage.label(&of("state-", number)).unwrap();
    assert!(state.ends_with(&format!("Told to wait until {until}")), "{state}");
    let help = stage.label(&of("help-", number)).unwrap();
    assert!(help.contains("so each Discord destination waits. Nothing to do but wait. 2 messages wait"));
  }
}

#[test]
fn it_says_while_a_test_runs_and_when_no_answer_came() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  lab.watcher.script().reaction = Reaction::Silent;
  lab.stage.click(SharedString::from(of("test-", 10)));
  lab.pass("nothing says that it runs", |stage| {
    stage.find(of("testing-", 10)).is_some()
  });
  assert_eq!(lab.stage.label(&of("test-", 10)).as_deref(), Some("Sending…: Home"));
  lab.stage.save("destinations-testing");
  lab.watcher.leave();
  lab.pass("no result came", |stage| stage.find(of("result-", 10)).is_some());
  let result = lab.stage.label(&of("result-", 10)).unwrap();
  assert!(
    result.starts_with("Home: No answer from the watcher. Mako does not know"),
    "{result}"
  );
  assert!(lab.stage.find(of("testing-", 10)).is_none());
}

#[test]
fn it_sends_a_test_and_says_what_came_of_it() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  lab.watcher.script().answers = [tested(TestResult::Arrived(204))].into();
  let send = SharedString::from(of("test-", 11));
  lab.stage.click(send.clone());
  lab.pass("no result came", |stage| stage.find(of("result-", 11)).is_some());
  let result = lab.stage.label(&of("result-", 11)).unwrap();
  assert!(result.starts_with("Pager: Arrived at "), "{result}");
  assert!(
    result.contains(". It works again. Arrived means that the service took it."),
    "{result}"
  );
  assert!(result.contains("look in the channel of this webhook"), "{result}");
  assert_eq!(lab.stage.find(of("result-", 11)).unwrap().focused(), Some(true));
  assert_eq!(
    lab.stage.label(&of("test-", 11)).as_deref(),
    Some("Wait 5 seconds: Pager")
  );
  lab.stage.save("destinations-tested");
  // A press in the pause sends nothing.
  lab.stage.click(send);
  lab.stage.draw();
  assert_eq!(tests(&lab), 1);
  let sent = format!("\"destination\":\"{}\"", String::from(id(11)));
  assert_eq!(asked(&lab.watcher, &sent), 1);

  // A change to the destination ends what shows of its test.
  let mut list = watching();
  let changed = list.setup.destinations[1].changed(list.setup.destinations[1].value().clone());
  list.setup.destinations[1] = changed;
  lab.show(list);
  lab.pass("the result stays", |stage| stage.find(of("result-", 11)).is_none());
}

#[test]
fn it_sends_no_test_where_none_can_go() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  let mut list = watching();
  let until = list.now + 10 * MINUTE;
  list.destinations[0] = DestinationHealth {
    next_try: Some(until),
    ..health(Delivery::ToldToWait)
  };
  list.destinations[0].destination = id(10);
  list.destinations[1].delivery = Delivery::Gone;
  lab.show(list.clone());
  lab.pass("nothing says why", |stage| stage.find(of("no-test-", 10)).is_some());
  let time = lab.stage.moment(until, list.now);
  assert_eq!(
    lab.stage.label(&of("no-test-", 10)),
    Some(format!("No test now: Discord said to wait until {time}."))
  );
  assert_eq!(
    lab.stage.label(&of("no-test-", 11)).as_deref(),
    Some("No test: the webhook is gone.")
  );
  lab.stage.click(SharedString::from(of("test-", 10)));
  lab.stage.click(SharedString::from(of("test-", 11)));
  lab.stage.draw();
  assert_eq!(tests(&lab), 0);
}

#[test]
fn it_shows_none_one_five_and_twenty() {
  let mut stage = Stage::with_size(560.0, 6000.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Destinations);
  stage.destinations(with(Vec::new()));
  assert_eq!(
    stage.label("destinations-summary").as_deref(),
    Some("None yet. Without one, no alert leaves the watcher.")
  );
  for kind in ["PagerDuty", "Discord", "Sentry", "Webhook"] {
    let card = stage.label(&format!("destination-kind-{kind}")).unwrap();
    assert!(card.starts_with(kind), "{card}");
  }
  stage.save("destinations-none");
  let long = "n".repeat(100);
  for (count, summary) in [(1, "1 destination."), (5, "5 destinations."), (20, "20 destinations.")] {
    let list = (0..count).map(|_| (&*long, discord(), health(Delivery::NeverUsed)));
    let mut list = with(list.collect());
    let down = watching().setup.rules[0].value().condition();
    let rule = |name, to| Rule::new(name, down, RuleHosts::Every, to, None);
    list.setup.rules = vec![
      Item::new(id(20), rule("One", vec![id(40)])),
      Item::new(id(21), rule("Two", vec![id(40)])),
    ];
    stage.destinations(list);
    assert_eq!(stage.label("destinations-summary").as_deref(), Some(summary));
    assert!(!stage.shows("destination-kind-Discord"));
    assert_eq!(stage.shows("destinations-lead"), count == 20);
    assert!(stage.label(&of("", 40)).unwrap().contains("2 rules use it."));
    for number in (40..).take(count) {
      assert!(stage.find(of("", number)).unwrap().bounds().right() <= px(560.0));
    }
  }
  assert!(stage.label(&of("", 41)).unwrap().contains("no rule uses it."));
  stage.save("destinations-twenty");
}

#[test]
fn it_shows_the_test_of_another_mako() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  let mut list = watching();
  let started = mako_model::now();
  list.destinations[0].test = Some(TestState {
    is_shared: false,
    result: None,
    started,
  });
  lab.show(list.clone());
  lab.pass("its test does not show", |stage| {
    stage.find(of("testing-", 10)).is_some()
  });
  list.destinations[0].test = Some(TestState {
    is_shared: true,
    result: Some(TestResult::Failed(CallFailure::NoConnection)),
    started,
  });
  lab.show(list);
  lab.pass("its result does not show", |stage| {
    stage.find(of("result-", 10)).is_some()
  });
  let result = lab.stage.label(&of("result-", 10)).unwrap();
  assert!(
    result.starts_with("Home: The test did not arrive: no connection."),
    "{result}"
  );
  assert!(
    result.ends_with("One test went out, and this is its result."),
    "{result}"
  );
  assert_eq!(tests(&lab), 0);

  // Leaving Alerts forgets it.
  lab.stage.open(Screen::Overview);
  lab.stage.open(Screen::Alerts);
  lab.stage.turn_to(Page::Destinations);
  lab.stage.draw();
  assert!(lab.stage.find(of("result-", 10)).is_none());
}

#[test]
fn it_shows_where_alerts_may_still_be_open() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  let mut list = watching();
  let now = list.now;
  list.old_places = vec![
    old_place("Pager", ServiceKind::PagerDuty, 1, 1, Some(now + 9 * MINUTE - 1000)),
    old_place("Home", ServiceKind::Discord, 2, 2, Some(now + 4 * MINUTE)),
    old_place("Errors", ServiceKind::Sentry, 0, 0, Some(now + MINUTE)),
    old_place("Done", ServiceKind::Webhook, 0, 0, Some(now + MINUTE)),
  ];
  let ids: Vec<_> = list
    .old_places
    .iter()
    .map(|place| format!("old-place-{}", String::from(place.id)))
    .collect();
  lab.show(list.clone());
  lab.pass("the boxes did not come", |stage| stage.find(ids[0].clone()).is_some());
  let said = |lab: &mut Lab, index: usize| lab.stage.label(&ids[index]);
  assert_eq!(
    said(&mut lab, 0).as_deref(),
    Some("Pager (PagerDuty) is removed. The watcher still tries to end 1 alert there, for 9 more minutes.")
  );
  assert_eq!(
    said(&mut lab, 1).as_deref(),
    Some("Home (Discord) got a new key or address. The watcher still tries to end 2 alerts there, for 4 more minutes.")
  );
  assert_eq!(
    said(&mut lab, 2).as_deref(),
    Some("Errors (Sentry) is removed. Its issues stay open in any case: Mako cannot close an issue in Sentry.")
  );
  // All its alerts ended, so there is nothing to say.
  assert_eq!(said(&mut lab, 3), None);
  assert!(
    lab
      .stage
      .find(format!("old-place-dismiss-{}", String::from(list.old_places[0].id)))
      .is_none()
  );
  lab.stage.save("destinations-old-places");

  // Ten minutes on, Pager never answered.
  list.now += 10 * MINUTE;
  list.old_places.truncate(1);
  list.old_places[0].until = None;
  list.old_places[0].to_end = 0;
  lab.show(list.clone());
  let text =
    "1 alert may still be open at Pager (PagerDuty). The watcher forgot the old key, so close it there by hand.";
  lab.pass("the box did not change", |stage| {
    stage.label(&ids[0]).as_deref() == Some(text)
  });
  let dismiss = SharedString::from(format!("old-place-dismiss-{}", String::from(list.old_places[0].id)));
  lab.say(refused(EditRefusal::CannotWrite));
  lab.stage.click(dismiss.clone());
  lab.pass("the refusal did not come", |stage| {
    let note = format!("old-place-note-{}", String::from(list.old_places[0].id));
    stage.label(&note).as_deref() == Some("Not dismissed: the watcher could not write its file.")
  });
  lab.say(saved_as(id(10), None));
  lab.stage.click(dismiss);
  list.changes += 1;
  list.old_places.clear();
  lab.show(list);
  lab.pass("the box stays", |stage| stage.find(ids[0].clone()).is_none());
}
