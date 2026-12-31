use mako_model::{
  Alert, AlertId, Condition, Delivery, Destination, DownReason, EditRefusal, HostSource, Item, Reported, Rule,
  RuleHosts, RuleMetric, Sensor, Service, Setup, ShownItem, Trouble, WatchedHost, Watching,
};
use mako_monitor::{Shown, Watcher, WatcherState};
use pretty_assertions::assert_eq;

use super::{
  alert_forms::{Lab, refused, saved_as},
  alerts::{id, watcher, watching},
  *,
};
use crate::screens::alerts::Page;

const DOWN: Condition = Condition::HostDown {
  minutes: 5,
};

impl Stage {
  fn rules(&mut self, watching: Watching) {
    self.show_watcher(watcher(WatcherState::Watching, Some((watching, 0))));
  }
}

/// An open alert of the first rule.
pub(super) fn alert(number: u8, minutes: i64) -> Alert {
  Alert {
    host: id(2),
    host_name: "pi".into(),
    id: alert_id(number),
    rule: id(20),
    rule_name: "Host down".into(),
    started: mako_model::now() - minutes * 60_000,
    trouble: Trouble::HostDown {
      reason: DownReason::NoAnswer,
    },
  }
}

fn alert_id(number: u8) -> AlertId {
  format!("{number:032x}").try_into().unwrap()
}

const fn gpu() -> Condition {
  Condition::Metric {
    limit: 95.0,
    metric: RuleMetric::Gpu,
    minutes: 10,
  }
}

const fn load(minutes: u32) -> Condition {
  Condition::Metric {
    limit: 12.5,
    metric: RuleMetric::Load,
    minutes,
  }
}

fn of(kind: &str, number: u8) -> String {
  let kind = if kind.is_empty() {
    String::new()
  } else {
    format!("{kind}-")
  };
  format!("rule-{kind}{}", String::from(id(number)))
}

fn row(number: u8) -> String {
  of("", number)
}

fn rule(name: &str, condition: Condition, hosts: RuleHosts, destinations: Vec<mako_model::ItemId>) -> Rule {
  Rule::new(name, condition, hosts, destinations, None)
}

/// The watcher with these rules, from number 20 on.
fn with(rules: Vec<Rule>) -> Watching {
  let mut watching = watching();
  let rules = (20..).zip(rules);
  watching.setup.rules = rules.map(|(number, rule)| Item::new(id(number), rule)).collect();
  watching
}

#[test]
fn it_explains_why_a_latency_rule_for_this_computer_sends_nothing() {
  let condition = Condition::Metric {
    limit: 100.0,
    metric: RuleMetric::Latency,
    minutes: 5,
  };
  let mut list = with(vec![rule(
    "High latency",
    condition,
    RuleHosts::Some(vec![id(1)]),
    vec![id(10)],
  )]);
  list.setup.hosts[0] = Item::new(id(1), WatchedHost::new("desk", "", HostSource::Local).shown());
  list.hosts[0].health.reports.latency = Reported::No;
  let mut stage = Stage::new(hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Rules);
  stage.rules(list);
  let said = stage.label(&row(20)).unwrap();
  assert!(
    said.contains(
      "It sends nothing: none of its hosts can report this. desk cannot report this: the watcher runs on it."
    ),
    "{said}"
  );
  stage.save("latency-local-rule");
}

#[test]
fn it_folds_many_rules_and_long_lists() {
  let mut stage = Stage::with_size(1360.0, 8000.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Rules);
  stage.rules(with(Vec::new()));
  assert_eq!(
    stage.label("rules-summary").as_deref(),
    Some("None yet. Nothing is worth an alert until there is a rule.")
  );
  stage.rules(with(vec![rule("One", DOWN, RuleHosts::Every, vec![id(10)])]));
  assert_eq!(stage.label("rules-summary").as_deref(), Some("1 rule."));

  let rules = (0..100).map(|number| rule(&format!("Rule {number}"), DOWN, RuleHosts::Every, vec![id(10)]));
  let mut list = with(rules.collect());
  let service = || Service::Discord {
    address: None,
  };
  let setup = Setup {
    destinations: (150..170)
      .map(|number| Item::new(id(number), Destination::new(&format!("Place {number}"), service())))
      .collect(),
    hosts: (180..220)
      .map(|number| {
        let host = WatchedHost::new(&format!("node-{number}"), "node.lan", HostSource::Agent);
        Item::new(id(number), host)
      })
      .collect(),
    ..Setup::default()
  }
  .shown();
  list.setup.destinations = setup.destinations;
  list.setup.hosts = setup.hosts;
  let many = rule(
    &"n".repeat(100),
    DOWN,
    RuleHosts::Some((180..220).map(id).collect()),
    (150..170).map(id).collect(),
  );
  list.setup.rules[0] = Item::new(id(20), many);
  stage.rules(list);
  let label = stage.label(&row(20)).unwrap();
  assert!(label.contains("On 40 hosts. To 20 destinations."), "{label}");
  assert!(stage.find(row(31)).is_some() && stage.find(row(32)).is_none());
  let hosts = of("hosts", 20);
  assert!(stage.label(&hosts).unwrap().starts_with("and 37 more"));
  stage.save("rules-many");
  stage.click(SharedString::from(hosts.clone()));
  assert!(stage.label(&hosts).unwrap().starts_with("Show fewer"));
  stage.click(SharedString::from(of("destinations", 20)));
  stage.save("rules-whole");
  assert_eq!(stage.label("rules-more").as_deref(), Some("Show all 100 rules"));
  stage.click("rules-more");
  assert!(stage.find(row(119)).is_some());
  assert_eq!(stage.find(row(32)).unwrap().focused(), Some(true));
}

#[test]
fn it_leads_from_an_alert_to_its_rule_and_back() {
  let mut stage = Stage::with_size(1360.0, 900.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Rules);
  let mut rules: Vec<_> = (0..14)
    .map(|number| rule(&format!("Rule {number}"), DOWN, RuleHosts::Every, vec![id(10)]))
    .collect();
  rules.push(rule("Host down", DOWN, RuleHosts::Every, vec![id(10)]));
  let mut list = with(rules);
  list.alerts = vec![alert(1, 1), alert(2, 2)];
  list.alerts[0].rule = id(34);
  list.all_alerts = 2;
  let alert_row = format!("alert-{}", alert_id(1));
  let to_rule = format!("alert-rule-{}", alert_id(1));
  stage.turn_to(Page::Open);
  stage.rules(list.clone());
  // The rule is folded away and below the window, and the way there shows it.
  assert!(stage.find(row(34)).is_none());
  stage.click(SharedString::from(to_rule.clone()));
  stage.draw();
  assert_eq!(stage.read(|mako| mako.alerts.tabs.chosen()), Page::Rules);
  let shown = stage.find(row(34)).unwrap();
  assert_eq!(shown.focused(), Some(true));
  assert!(shown.bounds().bottom() <= px(900.0), "{:?}", shown.bounds());
  stage.click(SharedString::from(of("alerts", 34)));
  stage.draw();
  assert!(stage.find(to_rule.clone()).is_some());
  let shown = stage.find(alert_row).unwrap();
  assert_eq!(shown.focused(), Some(true));
  assert!(shown.bounds().top() >= px(0.0));

  // Another Mako removes the rule, and the alert is still in the list for a moment.
  list.setup.rules.pop();
  stage.rules(list);
  assert!(stage.find(to_rule).is_none());
}

#[test]
fn it_lets_nobody_change_an_old_list_or_one_that_cannot_be_saved() {
  let mut stage = Stage::with_size(1360.0, 2600.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Rules);
  let lost = WatcherState::NoAnswer {
    since: None,
  };
  let old = watcher(lost.clone(), Some((watching(), 5)));
  let shown = old.shown().clone().map(|shown| Shown {
    is_old: true,
    ..shown
  });
  stage.show_watcher(Watcher::new(shown, lost));
  let summary = stage.label("rules-summary").unwrap();
  assert!(summary.starts_with("As of the last contact: 2 rules."), "{summary}");
  assert!(stage.label("rules-lead").unwrap().starts_with("Mako cannot reach"));
  assert!(stage.find(row(20)).is_some() && stage.find(of("remove", 20)).is_none());
  let mut full = watching();
  full.can_write = false;
  stage.rules(full);
  assert!(
    stage
      .label("rules-lead")
      .unwrap()
      .starts_with("The watcher cannot write")
  );
  assert!(stage.find(of("remove", 20)).is_none());
}

#[test]
fn it_removes_a_rule_after_a_question_and_keeps_the_focus() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let mut list = watching();
  list.alerts = vec![alert(1, 1)];
  list.all_alerts = 1;
  lab.show(list.clone());
  lab.pass("the alert did not come", |stage| stage.find(of("alerts", 20)).is_some());
  let remove = SharedString::from(of("remove", 20));
  lab.stage.click(remove.clone());
  assert_eq!(
    lab.stage.label("removal-question").as_deref(),
    Some("Remove the rule “Host down”? Its 1 open alert ends, and each destination hears that.")
  );
  lab.stage.save("rules-remove");
  lab.stage.click("alert-form-cancel");
  assert_eq!(lab.stage.find(remove.to_string()).unwrap().focused(), Some(true));

  // Another Mako changed it meanwhile.
  lab.stage.click(remove);
  let theirs = rule("Host is down", DOWN, RuleHosts::Every, vec![id(10)]);
  let theirs = list.setup.rules[0].changed(theirs);
  lab.say(refused(EditRefusal::Moved(Some(ShownItem::Rule(theirs)))));
  lab.stage.click("alert-form-save");
  lab.box_says("Another Mako changed the rule “Host down” while this form was open");
  lab.say(saved_as(id(20), None));
  lab.stage.click("notice-Remove it anyway");
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  assert_eq!(lab.stage.find(of("remove", 21)).unwrap().focused(), Some(true));
  list.setup.rules.remove(0);
  list.alerts.clear();
  list.all_alerts = 0;
  lab.show(list);
  lab.pass("the rule stays", |stage| stage.find(row(20)).is_none());
  assert_eq!(lab.stage.find(of("remove", 21)).unwrap().focused(), Some(true));
}

#[test]
fn it_says_that_a_destination_that_was_told_to_wait_fails() {
  let mut stage = Stage::with_size(1360.0, 2600.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Rules);
  for (delivery, fails) in [
    (Delivery::NeverUsed, false),
    (Delivery::Works, false),
    (Delivery::ToldToWait, true),
    (Delivery::Gone, true),
  ] {
    let mut list = watching();
    list.destinations[0].delivery = delivery;
    stage.rules(list);
    let said = stage.label(&row(20)).unwrap();
    assert_eq!(said.contains("fails now"), fails, "{delivery:?}: {said}");
  }
}

#[test]
fn it_says_what_each_rule_does_and_which_send_nothing() {
  let to = || vec![id(10)];
  let some = |numbers: &[u8]| RuleHosts::Some(numbers.iter().map(|number| id(*number)).collect());
  let heat = Condition::Temperature {
    limit: 85.0,
    minutes: 1,
    sensor: Sensor::Cpu,
  };
  let rules = [
    (
      rule("Host down", DOWN, RuleHosts::Every, vec![id(10), id(11)]),
      "Host down for 5 minutes. On every host, also those added later. To 2 destinations.",
      "",
    ),
    (
      rule("Heat", heat, some(&[1]), to()),
      "CPU temperature over 85 °C for 1 minute. On nas. To Home (Discord).",
      "",
    ),
    (
      rule("Load", load(30), some(&[]), to()),
      "Load over 12.5 for 30 minutes. On no host. To Home (Discord).",
      "It sends nothing: it covers no host. Edit it",
    ),
    (
      rule(
        "Disk",
        Condition::Disk {
          limit: 90.0,
        },
        some(&[1, 2]),
        Vec::new(),
      ),
      "A disk or pool over 90% full. On 2 hosts. To no destination.",
      "It sends nothing: it has no destination.",
    ),
    (
      rule("Nobody", Condition::Update, some(&[]), Vec::new()),
      "An update is available for an agent or a TrueNAS app. On no host. To no destination.",
      "It sends nothing: it covers no host and has no destination.",
    ),
    (
      rule("Apps", Condition::AppTrouble, some(&[2, 3]), to()),
      "A TrueNAS app crashed or needs action.",
      "It sends nothing: none of its hosts can report this. pi and tower cannot report this: not a TrueNAS host.",
    ),
    (
      rule("GPU", gpu(), RuleHosts::Every, to()),
      "GPU over 95% for 10 minutes.",
      "pi cannot report this: no GPU that the watcher can read. The rule works for the others.",
    ),
    (
      rule("Only", DOWN, RuleHosts::Every, vec![id(11)]),
      "To Pager (Discord).",
      "Its only destination, Pager, fails now.",
    ),
  ];
  let mut list = with(rules.iter().map(|(rule, ..)| rule.clone()).collect());
  list.hosts[1].health.reports.apps = Reported::No;
  list.hosts[1].health.reports.needs_action = Reported::No;
  list.hosts[1].health.reports.gpu = Reported::No;
  list.hosts[2].health.reports.apps = Reported::No;
  list.hosts[2].health.reports.needs_action = Reported::No;
  for (width, theme) in [(1360.0, Mode::Dark), (560.0, Mode::Light)] {
    let mut stage = Stage::with_size(width, 3200.0, hosts());
    stage.turn_theme(theme);
    stage.open(Screen::Alerts);
    stage.turn_to(Page::Rules);
    stage.rules(list.clone());
    assert_eq!(
      stage.label("rules-summary").as_deref(),
      Some("8 rules. 4 send nothing.")
    );
    for (number, (_, words, note)) in (20..).zip(&rules) {
      let said = stage.label(&row(number)).unwrap();
      assert!(said.contains(words) && said.contains(note), "{said}");
      let is_silent = said.contains("It sends nothing");
      assert_eq!(is_silent, note.starts_with("It sends nothing"), "{said}");
      let right = stage.find(row(number)).unwrap().bounds().right();
      assert!(right <= px(width));
    }
    stage.save(&format!("rules-{width}"));
  }
}

#[test]
fn it_shows_a_temperature_in_the_unit_from_options() {
  let heat = Condition::Temperature {
    limit: 85.0,
    minutes: 5,
    sensor: Sensor::Gpu,
  };
  let mut stage = Stage::with_size(1360.0, 2600.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Rules);
  stage.rules(with(vec![rule("Heat", heat, RuleHosts::Every, vec![id(10)])]));
  for (unit, limit) in [
    (mako_config::Temperature::Celsius, "85 °C"),
    (mako_config::Temperature::Fahrenheit, "185 °F"),
    (mako_config::Temperature::Kelvin, "358 K"),
    (mako_config::Temperature::Rankine, "645 °R"),
  ] {
    let mako = stage.mako.clone();
    let changed = stage.cx.update_window(stage.window, |_, window, cx| {
      mako.update(cx, |mako, cx| {
        mako.change_settings(|settings| settings.with_temperature(unit), window, cx);
      });
    });
    changed.unwrap();
    stage.draw();
    let said = stage.label(&row(20)).unwrap();
    assert!(said.contains(&format!("GPU temperature over {limit} for")), "{said}");
  }
}
