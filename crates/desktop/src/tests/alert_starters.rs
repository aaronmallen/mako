use mako_config::Temperature;
use mako_model::{CheckError, Condition, EditRefusal, Field, Item, Problem, Rule, RuleHosts, Starter, Watching};
use mako_monitor::daemon::way::{Answer, stand_in::Reaction};
use pretty_assertions::assert_eq;

use super::{
  alert_forms::{Lab, asked, refused, saved_as},
  alerts::{id, watching},
  *,
};
use crate::screens::alerts::Page;

impl Lab {
  /// Shows a setup with one more starter, which the watcher calls by this number, once the watcher heard of it `times`.
  fn add(&mut self, mut before: Watching, number: u8, starter: Starter, name: &str, times: usize) {
    let (watcher, sent) = (&self.watcher, format!("\"name\":\"{name}\",\"starter\":"));
    self.stage.wait("nothing went out", |_| asked(watcher, &sent) == times);
    let destinations = before.setup.destinations.iter().map(Item::id).collect();
    let rule = Item::new(id(number), starter.rule(name, destinations));
    before.setup.rules.push(rule);
    self.show(before);
  }

  fn note(&mut self, key: &str) -> Option<String> {
    self.stage.label(&format!("starter-note-{key}"))
  }

  /// Shows a setup, and waits until the box says so.
  fn offer(&mut self, watching: Watching, title: Option<&str>) {
    self.show(watching);
    self.pass("the box did not change", |stage| {
      stage.label("starters-title").as_deref() == title
    });
    self.stage.draw();
  }

  /// Goes on to when the user has read "Added."
  fn read(&mut self) {
    let mako = self.stage.mako.clone();
    self.stage.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        let watcher = mako.monitor.watcher();
        mako.alerts.follow(watcher, mako_model::now() + 4000, cx);
        cx.notify();
      });
    });
    self.stage.draw();
  }
}

fn taken(field: Field) -> Answer {
  refused(EditRefusal::Check(CheckError::new(field, Problem::Taken)))
}

/// The setup of the watcher with the rules of these starters, and nothing of the user's own.
fn with(starters: &[Starter]) -> Watching {
  let mut watching = watching();
  let rules = (20..).zip(starters);
  let rules = rules.map(|(number, starter)| Item::new(id(number), starter.rule(starter.name(), vec![id(10)])));
  watching.setup.rules = rules.collect();
  watching
}

#[test]
fn it_adds_all_and_says_which_failed() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  lab.offer(with(&[]), Some("Start with these four rules"));
  assert!(!lab.stage.shows("starters-toggle"));
  let all = [
    Starter::HostDown,
    Starter::DiskFull,
    Starter::CpuTemperature,
    Starter::AppTrouble,
  ];
  assert_eq!(Starter::ALL, all);
  lab.stage.save("starters-none");
  lab.watcher.script().answers = [
    saved_as(id(20), Some(1)),
    refused(EditRefusal::CannotWrite),
    taken(Field::Starter),
    saved_as(id(21), Some(1)),
  ]
  .into();
  // A click in a test leaves the focus where it was, and the keyboard does not.
  let is_there = |lab: &mut Lab| lab.stage.find("starters-all".into()).unwrap().focused() == Some(true);
  for _ in 0..60 {
    if is_there(&mut lab) {
      break;
    }
    lab.stage.press(&["tab"]);
  }
  assert!(is_there(&mut lab));
  lab.stage.press(&["enter"]);
  // Mako waits for the setup that has what was saved.
  lab.show(with(&[Starter::HostDown]));
  let no_room = "Not added: the watcher could not write its file. Make room on this computer.";
  lab.pass("nothing says which one failed", |stage| {
    stage.label("starter-note-disk").as_deref() == Some(no_room)
  });
  let watcher = &lab.watcher;
  lab.stage.wait("the last one does not go out", |stage| {
    stage.cx.advance_clock(Duration::from_millis(500));
    asked(watcher, "\"starter\":\"app_trouble\"") == 1
  });
  lab.show(with(&[Starter::HostDown, Starter::AppTrouble]));
  lab.pass("the last one is not there", |stage| {
    stage.label("starter-note-app").as_deref() == Some("Added.")
  });
  assert_eq!(lab.note("disk").as_deref(), Some(no_room));
  for (name, key) in [
    ("Host down", "host_down"),
    ("Disk nearly full", "disk_full"),
    ("High CPU temperature", "cpu_temperature"),
    ("App trouble", "app_trouble"),
  ] {
    let sent = format!("\"name\":\"{name}\",\"starter\":\"{key}\"");
    assert_eq!(asked(&lab.watcher, &sent), 1, "{sent}");
  }
  let both = format!(
    "\"destinations\":[\"{}\",\"{}\"]",
    String::from(id(10)),
    String::from(id(11))
  );
  assert_eq!(asked(&lab.watcher, &both), 4);
  // The box stays open once there are rules, and the focus goes to what is left to do.
  lab.offer(
    with(&[Starter::HostDown, Starter::CpuTemperature, Starter::AppTrouble]),
    Some("1 starter rule is not added"),
  );
  lab.read();
  lab.pass("what was added stays", |stage| {
    stage.find("starter-add-down".into()).is_none() && stage.find("starters-all".into()).is_none()
  });
  assert_eq!(lab.stage.find("starter-add-disk".into()).unwrap().focused(), Some(true));
  assert_eq!(lab.note("disk").as_deref(), Some(no_room));
  lab.stage.save("starters-one-left");
  lab.watcher.script().answers = [saved_as(id(24), Some(1))].into();
  lab.stage.press(&["enter"]);
  let three = with(&[Starter::HostDown, Starter::CpuTemperature, Starter::AppTrouble]);
  lab.add(three, 24, Starter::DiskFull, "Disk nearly full", 2);
  lab.pass("it is not added", |stage| {
    stage.label("starter-note-disk").as_deref() == Some("Added.")
  });
  lab.read();
  lab.offer(with(&Starter::ALL), None);
  assert_eq!(lab.stage.find("rules-title".into()).unwrap().focused(), Some(true));
}

#[test]
fn it_folds_and_says_what_is_missing() {
  let mut lab = Lab::new(560.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.turn_theme(Mode::Light);
  let mut list = with(&[]);
  list.setup.destinations.clear();
  lab.offer(list.clone(), Some("Start with these four rules"));
  lab.pass("nothing says that there is no destination", |stage| {
    stage.label("starters-note").as_deref()
      == Some("There is no destination yet. A starter you add now sends nothing until it gets one.")
  });
  list.setup.hosts.clear();
  lab.show(list.clone());
  lab.pass("nothing says that there is no host", |stage| {
    stage
      .label("starters-note")
      .is_some_and(|note| note.starts_with("There is no host and no destination yet."))
  });
  let right = lab.stage.find("starters".into()).unwrap().bounds().right();
  assert!(right <= px(560.0));
  lab.stage.save("starters-narrow");
  lab.watcher.script().answers = [saved_as(id(20), Some(1))].into();
  lab.stage.click("starter-add-app");
  lab.add(list, 20, Starter::AppTrouble, "App trouble", 1);
  lab.pass("it is not added", |stage| {
    stage.label("starter-note-app").as_deref() == Some("Added.")
  });
  assert_eq!(asked(&lab.watcher, "\"destinations\":[]"), 1);

  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  lab.offer(
    with(&[Starter::HostDown, Starter::AppTrouble]),
    Some("2 starter rules are not added"),
  );
  assert!(lab.stage.find("starter-add-disk".into()).is_none());
  lab.stage.click("starters-toggle");
  let mako = lab.stage.mako.clone();
  let window = lab.stage.window;
  let set = lab.stage.cx.update_window(window, |_, window, cx| {
    mako.update(cx, |mako, cx| {
      mako.change_settings(
        |settings| settings.with_temperature(Temperature::Fahrenheit),
        window,
        cx,
      );
    });
  });
  set.unwrap();
  lab.stage.draw();
  assert_eq!(lab.stage.label("starters-all").as_deref(), Some("Add all 2"));
  lab.stage.save("starters-two-left");
  // A removed one is offered again.
  lab.offer(with(&[Starter::HostDown]), Some("3 starter rules are not added"));
  assert!(lab.stage.shows("starter-add-app"));
  // Nobody can add one while the watcher cannot write.
  let mut list = with(&[Starter::HostDown]);
  list.can_write = false;
  lab.offer(list, None);
}

#[test]
fn it_says_when_another_mako_was_first() {
  let mut lab = Lab::with_size(1360.0, 4000.0);
  lab.stage.turn_to(Page::Rules);
  lab.offer(with(&[]), Some("Start with these four rules"));
  lab.say(taken(Field::Starter));
  lab.stage.click("starter-add-down");
  lab.pass("nothing says that it was there", |stage| {
    stage.label("starter-note-down").as_deref() == Some("It was there already: another Mako added it a moment ago.")
  });
  lab.say(taken(Field::Name));
  lab.stage.click("starter-add-disk");
  lab.pass("nothing says that the name is taken", |stage| {
    stage
      .label("starter-note-disk")
      .is_some_and(|note| note.contains("another Mako took this name"))
  });
  // A starter with a new name still counts as taken, and the next free name shows before the press.
  let mut list = with(&[Starter::HostDown]);
  let renamed = Starter::HostDown.rule("Gone", Vec::new());
  let own = |name: &str| Rule::new(name, Condition::Update, RuleHosts::Every, Vec::new(), None);
  list.setup.rules = vec![
    Item::new(id(20), renamed),
    Item::new(id(21), own("disk nearly FULL")),
    Item::new(id(22), own("Disk nearly full 2")),
    Item::new(id(23), own("App trouble")),
  ];
  lab.offer(list, Some("3 starter rules are not added"));
  assert_eq!(
    lab.stage.label("starter-name-disk").as_deref(),
    Some("Disk nearly full 3")
  );
  let note = "A rule of yours is named “App trouble”, so this one will be “App trouble 2”.";
  assert_eq!(lab.note("app").as_deref(), Some(note));
  lab.say(saved_as(id(24), Some(1)));
  lab.stage.click("starter-add-disk");
  // The setup with the rule does not come, and Mako stops waiting for it.
  lab.pass("it is not added", |stage| {
    stage.label("starter-note-disk").as_deref() == Some("Added.")
  });
  assert_eq!(
    asked(
      &lab.watcher,
      "\"name\":\"Disk nearly full 3\",\"starter\":\"disk_full\""
    ),
    1
  );
}

#[test]
fn it_waits_for_a_lost_answer_and_holds_the_rest() {
  let mut lab = Lab::with_size(1360.0, 4000.0);
  lab.stage.turn_to(Page::Rules);
  lab.offer(with(&[]), Some("Start with these four rules"));
  lab.watcher.script().reaction = Reaction::Silent;
  lab.stage.click("starter-add-down");
  lab.stage.click("starter-add-disk");
  assert_eq!(lab.note("down").as_deref(), Some("Adding…"));
  assert_eq!(lab.note("disk").as_deref(), Some("Waits for the one before."));
  // A second press does nothing while it goes.
  lab.stage.click("starter-add-down");
  lab.pass("nothing says that the answer is lost", |stage| {
    stage
      .label("starter-note-down")
      .is_some_and(|note| note.starts_with("The watcher did not answer."))
  });
  assert_eq!(asked(&lab.watcher, "\"starter\":\"host_down\""), 1);
  assert_eq!(asked(&lab.watcher, "\"starter\":\"disk_full\""), 0);
}
