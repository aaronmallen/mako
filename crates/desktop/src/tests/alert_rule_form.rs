use mako_config::Temperature;
use mako_model::{
  Alert, Condition, DownReason, EditRefusal, HostSource, Item, ListKind, Reported, Rule, RuleHosts, Sensor, ShownItem,
  Trouble, WatchedHost, Watching,
};
use pretty_assertions::assert_eq;

use super::{
  alert_forms::{Lab, asked, refused, saved_as},
  alerts::{id, watching},
  *,
};
use crate::screens::alerts::Page;

const UNITS: [Temperature; 4] = [
  Temperature::Celsius,
  Temperature::Fahrenheit,
  Temperature::Kelvin,
  Temperature::Rankine,
];

impl Lab {
  pub(super) fn pick(&mut self, title: &str, label: &str) {
    self.stage.click(SharedString::from(format!("{title}: {label}")));
  }

  fn alerts_on(&mut self, kind: &str) {
    self.pick("What it alerts on", kind);
  }

  /// Opens the form of a rule.
  fn edit(&mut self, number: u8) {
    let id = format!("rule-edit-{}", String::from(id(number)));
    self.stage.click(SharedString::from(id));
  }

  /// Copies what is in a field.
  fn copy(&mut self, field: &'static str) -> String {
    self.stage.click(field);
    self.stage.press(&["ctrl-a", "ctrl-c"]);
    let copied = self.stage.cx.update(|cx| cx.read_from_clipboard());
    copied.unwrap().text().unwrap()
  }

  /// Types in a field.
  fn fill(&mut self, field: &'static str, text: &str) {
    self.stage.click(field);
    if text.is_empty() {
      self.stage.press(&["ctrl-a", "backspace"]);
    } else {
      self.paste(text);
    }
  }

  fn last_sent(&self) -> String {
    let script = self.watcher.script();
    let mut changes = script.heard.iter().rev();
    changes
      .find(|heard| heard.contains("\"type\":\"change\""))
      .unwrap()
      .clone()
  }

  /// Saves the rule, shows the setup with it as a watcher does, and waits until the form is gone. The watcher calls each
  /// rule that it saves 40.
  fn save_rule(&mut self) {
    self.send(saved_as(id(40), Some(1)));
    let sent: serde_json::Value = serde_json::from_str(&self.last_sent()).unwrap();
    let edit = &sent["instruction"]["edit"]["rule"];
    let rule = edit.get("add").unwrap_or_else(|| &edit["replace"]["value"]);
    let mut shown = (*self.stage.monitor.watcher().shown().as_ref().unwrap().watching).clone();
    shown.setup.rules.retain(|rule| rule.id() != id(40));
    let rule = serde_json::from_value(rule.clone()).unwrap();
    shown.setup.rules.push(Item::new(id(40), rule));
    self.show(shown);
    self.pass("the form stays", |stage| !stage.shows("alert-form"));
  }

  fn sentence(&mut self) -> String {
    self.stage.label("rule-sentence").unwrap()
  }

  fn set_unit(&mut self, unit: Temperature) {
    let (mako, window) = (self.stage.mako.clone(), self.stage.window);
    let set = self.stage.cx.update_window(window, |_, window, cx| {
      mako.update(cx, |mako, cx| {
        mako.change_settings(|settings| settings.with_temperature(unit), window, cx);
      });
    });
    set.unwrap();
    self.stage.draw();
  }

  /// What a tick row says and whether it is ticked.
  fn tick(&mut self, what: &str, number: u8) -> (String, bool) {
    let row = format!("rule-{what}-{}", String::from(id(number)));
    let row = self.stage.find(row).unwrap();
    let is_ticked = row.checked() == Some(true);
    (row.label().unwrap().to_owned(), is_ticked)
  }

  fn toggle(&mut self, what: &str, number: u8) {
    let row = format!("rule-{what}-{}", String::from(id(number)));
    self.stage.click(SharedString::from(row));
  }
}

/// An alert of the rule 20 on `pi`.
fn down_alert(started: i64) -> Alert {
  Alert {
    host: id(2),
    host_name: "pi".into(),
    id: "00000000000000000000000000000009".to_owned().try_into().unwrap(),
    rule: id(20),
    rule_name: "Down".into(),
    started,
    trouble: Trouble::HostDown {
      reason: DownReason::NoAnswer,
    },
  }
}

fn with_rule(name: &str, condition: Condition) -> Watching {
  let mut watching = watching();
  let rule = Rule::new(name, condition, RuleHosts::Every, vec![id(10)], None);
  watching.setup.rules = vec![Item::new(id(20), rule)];
  watching
}

/// A temperature as a sentence has it.
fn words(unit: Temperature, limit: u16) -> String {
  let sign = match unit {
    Temperature::Celsius => "°C",
    Temperature::Fahrenheit => "°F",
    Temperature::Kelvin => "K",
    Temperature::Rankine => "°R",
  };
  format!("over {limit} {sign}")
}

#[test]
fn it_adds_a_rule_of_each_condition() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let on = ", on every host, to no destination.";
  for (picks, fields, says, name, sent) in [
    (
      vec![("What it alerts on", "Host down")],
      vec![],
      "Host down for 5 minutes",
      "Host down 2",
      r#"{"host_down":{"minutes":5}}"#,
    ),
    (
      vec![],
      vec![("rule-limit", "80"), ("rule-minutes", "10")],
      "CPU over 80% for 10 minutes",
      "High CPU",
      r#"{"metric":{"limit":80.0,"metric":"cpu","minutes":10}}"#,
    ),
    (
      vec![("Which metric", "Load")],
      vec![("rule-limit", "8.5")],
      "Load over 8.5 for 5 minutes",
      "High load",
      r#"{"metric":{"limit":8.5,"metric":"load","minutes":5}}"#,
    ),
    (
      vec![("Which metric", "Upload")],
      vec![("rule-limit", "40")],
      "Upload over 40 Mbit/s for 5 minutes",
      "High upload",
      r#"{"metric":{"limit":40.0,"metric":"upload","minutes":5}}"#,
    ),
    (
      vec![("Which metric", "Latency")],
      vec![("rule-limit", "100")],
      "Latency over 100 ms for 5 minutes",
      "High latency",
      r#"{"metric":{"limit":100.0,"metric":"latency","minutes":5}}"#,
    ),
    (
      vec![("What it alerts on", "Disk nearly full")],
      vec![],
      "A disk or pool over 90% full",
      "Disk nearly full",
      r#"{"disk":{"limit":90.0}}"#,
    ),
    (
      vec![("What it alerts on", "Temperature"), ("Whose temperature", "GPU")],
      vec![],
      "GPU temperature over 85 °C for 5 minutes",
      "High GPU temperature",
      r#"{"temperature":{"limit":85.0,"minutes":5,"sensor":"gpu"}}"#,
    ),
    (
      vec![("What it alerts on", "App trouble")],
      vec![],
      "A TrueNAS app crashed or needs action",
      "App trouble",
      r#""condition":"app_trouble""#,
    ),
    (
      vec![("What it alerts on", "Update")],
      vec![],
      "An update is available for an agent or a TrueNAS app",
      "Updates",
      r#""condition":"update""#,
    ),
  ] {
    lab.stage.click("rules-add");
    assert_eq!(
      lab.sentence(),
      format!("This rule says: CPU over 90% for 5 minutes{on}")
    );
    for (title, label) in picks {
      lab.pick(title, label);
    }
    for (field, text) in fields {
      lab.fill(field, text);
    }
    assert_eq!(lab.sentence(), format!("This rule says: {says}{on}"));
    lab
      .stage
      .save(&format!("rule-form-{}", name.to_lowercase().replace(' ', "-")));
    lab.save_rule();
    let watcher = &lab.watcher;
    assert_eq!(asked(watcher, sent), 1, "{sent}");
    assert_eq!(asked(watcher, &format!("\"name\":\"{name}\"")), 1, "{name}");
  }
}

#[test]
fn it_adds_no_rule_to_100() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let mut list = watching();
  let rules = (100..200).map(|number: u8| {
    let name = format!("Rule {number}");
    Item::new(
      id(number),
      Rule::new(&name, Condition::Update, RuleHosts::Every, Vec::new(), None),
    )
  });
  list.setup.rules = rules.collect();
  lab.show(list);
  lab.pass("nothing says why", |stage| {
    stage
      .label("rules-lead")
      .is_some_and(|label| label.starts_with("The watcher holds 100 rules"))
  });
  lab.stage.click("rules-add");
  assert!(!lab.stage.shows("alert-form"));
}

#[test]
fn it_changes_a_latency_rule_after_the_watcher_returns_it() {
  let mut lab = Lab::with_size(560.0, 3200.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.click("rules-add");
  lab.fill("rule-minutes", "12");
  lab.pick("Which metric", "Latency");
  assert_eq!(
    lab.sentence(),
    "This rule says: Latency over … ms for 12 minutes, on every host, to no destination."
  );
  assert!(lab.stage.label("rule-hint").unwrap().contains("the watcher runs on"));
  lab.stage.save("latency-rule-empty");
  lab.fill("rule-limit", "123");
  lab.pick("Which metric", "CPU");
  assert!(lab.sentence().contains("CPU over 90% for 12 minutes"));
  lab.pick("Which metric", "Latency");
  assert!(lab.sentence().contains("Latency over … ms for 12 minutes"));
  lab.fill("rule-limit", "5000");
  lab.save_rule();
  let sent: serde_json::Value = serde_json::from_str(&lab.last_sent()).unwrap();
  let rule: Rule = serde_json::from_value(sent["instruction"]["edit"]["rule"]["add"].clone()).unwrap();
  assert_eq!(rule.name(), "High latency");
  let mut list = watching();
  list.setup.rules.push(Item::new(id(40), rule));
  lab.show(list.clone());
  let row = format!("rule-{}", String::from(id(40)));
  lab.pass("the rule did not come", |stage| stage.find(row.clone()).is_some());
  lab.edit(40);
  assert!(lab.sentence().contains("Latency over 5,000 ms for 12 minutes"));
  lab.fill("rule-name", "Mine");
  lab.fill("rule-limit", "99");
  assert!(lab.sentence().contains("Latency over 99 ms for 12 minutes"));
  lab.send(saved_as(id(40), Some(2)));
  assert!(lab.last_sent().contains(r#""limit":99.0,"metric":"latency""#));
  let sent: serde_json::Value = serde_json::from_str(&lab.last_sent()).unwrap();
  let changed: Rule = serde_json::from_value(sent["instruction"]["edit"]["rule"]["replace"]["value"].clone()).unwrap();
  list.setup.rules[2] = list.setup.rules[2].changed(changed);
  lab.show(list);
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  lab.pass("the edit did not come", |stage| {
    stage.label(&row).is_some_and(|s| s.contains("Mine"))
  });
  lab.edit(40);
  assert!(lab.sentence().contains("Latency over 99 ms for 12 minutes"));
  lab.alerts_on("Host down");
  lab.save_rule();
  assert!(lab.last_sent().contains(r#""host_down":{"minutes":12}"#));
  assert!(lab.last_sent().contains(r#""name":"Mine""#));
  lab
    .stage
    .click(SharedString::from(format!("rule-remove-{}", String::from(id(40)))));
  lab.send(saved_as(id(40), None));
  lab.show(watching());
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  assert!(lab.last_sent().contains(r#""rule":{"remove""#));
}

#[test]
fn it_chooses_hosts_and_destinations() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.click("rules-add");
  assert!(
    lab
      .stage
      .label("rule-hosts-later")
      .unwrap()
      .contains("added on Servers later")
  );
  assert_eq!(lab.tick("destination", 10), ("Home, Discord".into(), false));
  assert_eq!(lab.tick("destination", 11), ("Pager, Discord, fails now".into(), false));
  let nowhere = "No destination is chosen, so this rule sends nothing. It still saves.";
  assert_eq!(lab.stage.label("rule-destinations-note").as_deref(), Some(nowhere));
  lab.pick("Hosts", "Some hosts");
  let none = "No host is chosen, so this rule sends nothing. It still saves.";
  assert_eq!(lab.stage.label("rule-hosts-note").as_deref(), Some(none));
  let says = "This rule says: CPU over 90% for 5 minutes, on no host, to no destination.";
  assert_eq!(lab.sentence(), says);
  lab.save_rule();
  assert!(
    lab.last_sent().contains("\"destinations\":[],\"hosts\":{\"some\":[]}"),
    "{}",
    lab.last_sent()
  );

  lab.stage.click("rules-add");
  lab.pick("Hosts", "Some hosts");
  for number in [1, 2, 3, 2] {
    lab.toggle("host", number);
  }
  lab.toggle("destination", 10);
  lab.toggle("destination", 11);
  assert!(
    lab.sentence().ends_with("on nas and tower, to Home and Pager."),
    "{}",
    lab.sentence()
  );
  assert!(lab.stage.find("rule-destinations-note".into()).is_none());
  // What is ticked waits while the rule covers every host.
  lab.pick("Hosts", "Every host");
  assert!(lab.sentence().contains("on every host"));
  lab.pick("Hosts", "Some hosts");
  assert!(lab.tick("host", 1).1);
  lab.stage.save("rule-form-lists");
  lab.save_rule();
  let [nas, tower, home, pager] = [1, 3, 10, 11].map(|number| String::from(id(number)));
  let sent = format!(r#""destinations":["{home}","{pager}"],"hosts":{{"some":["{nas}","{tower}"]}}"#);
  assert!(lab.last_sent().contains(&sent), "{}", lab.last_sent());
}

#[test]
fn it_goes_to_the_saved_rule_and_asks_nothing_about_an_untouched_one() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.click("rules-add");
  // Nobody typed anything, so there is nothing to lose.
  lab.stage.click("alert-form-cancel");
  assert!(!lab.stage.shows("alert-form"));
  assert_eq!(lab.stage.find("rules-add".into()).unwrap().focused(), Some(true));
  lab.stage.click("rules-add");
  lab.alerts_on("Update");
  lab.stage.click("alert-form-cancel");
  lab.box_says("Discard what you typed?");
  lab.stage.click("notice-Keep editing");
  // The setup with the rule comes only after Mako stopped waiting for it.
  lab.say(saved_as(id(40), Some(1)));
  lab.stage.click("alert-form-save");
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  let mut list = watching();
  let rule = Rule::new("Updates", Condition::Update, RuleHosts::Every, Vec::new(), None);
  list.setup.rules.push(Item::new(id(40), rule));
  lab.show(list);
  let row = format!("rule-{}", String::from(id(40)));
  lab.pass("the rule did not come", |stage| stage.find(row.clone()).is_some());
  lab.stage.draw();
  assert_eq!(lab.stage.find(row).unwrap().focused(), Some(true));
}

#[test]
fn it_keeps_a_host_that_only_the_rule_knows() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let mut list = watching();
  let rule = Rule::new(
    "Both",
    Condition::Update,
    RuleHosts::Some(vec![id(1), id(9)]),
    vec![id(10)],
    None,
  );
  list.setup.rules = vec![Item::new(id(20), rule)];
  lab.show(list.clone());
  lab.pass("the rule did not come", |stage| {
    stage.label("rules-summary").as_deref() == Some("1 rule.")
  });
  lab.edit(20);
  list.setup.hosts.remove(0);
  lab.show(list);
  lab.pass("the host stays", |stage| {
    stage.find(format!("rule-host-{}", String::from(id(1)))).is_none()
  });
  lab.fill("rule-name", "Mine");
  lab.save_rule();
  assert!(lab.last_sent().contains(&format!(
    r#""some":["{}","{}"]"#,
    String::from(id(1)),
    String::from(id(9))
  )));
}

#[test]
fn it_keeps_a_waiting_destination_only_on_its_rule() {
  use mako_config::setup::{Destination, Service, Waiting};
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let settings = lab
    .stage
    .monitor
    .update_settings(|s| {
      s.with_waiting(Waiting {
        destinations: vec![Item::new(
          id(12),
          Destination {
            name: "Pending".into(),
            service: Service::Discord,
          },
        )],
        ..Default::default()
      })
    })
    .unwrap();
  let mako = lab.stage.mako.clone();
  lab.stage.cx.update(|cx| {
    mako.update(cx, |this, cx| {
      this.settings = settings;
      cx.notify();
    })
  });
  let mut list = watching();
  list.setup.destinations.clear();
  list.setup.rules.clear();
  lab.show(list.clone());
  lab.pass("starter", |stage| {
    stage
      .label("starters-note")
      .is_some_and(|s| s.contains("No destination is complete yet"))
  });
  list.setup.rules = vec![Item::new(
    id(20),
    Rule::new("Waiting", Condition::Update, RuleHosts::Every, vec![id(12)], None),
  )];
  lab.show(list);
  lab.pass("rule", |stage| {
    stage
      .label(&format!("rule-{}", String::from(id(20))))
      .is_some_and(|s| s.contains("its only destination, Pending, is not complete"))
  });
  lab.edit(20);
  assert_eq!(
    lab.tick("destination", 12),
    ("Pending, Discord, not complete".into(), true)
  );
  assert!(lab.sentence().contains("to Pending"));
  lab.fill("rule-name", "Renamed");
  lab.save_rule();
  assert!(lab.last_sent().contains(&String::from(id(12))));
  lab.stage.click("rules-add");
  assert!(
    lab
      .stage
      .find(format!("rule-destination-{}", String::from(id(12))))
      .is_none()
  );
}

#[test]
fn it_keeps_a_waiting_host_on_a_rule_and_says_why_it_sends_nothing() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let host = mako_config::Host::new("waiting", "test.example", mako_config::SourceType::TrueNas).unwrap();
  let key = host.id();
  let settings = lab
    .stage
    .monitor
    .update_settings(|s| {
      s.with_host(host).unwrap().with_waiting(mako_config::setup::Waiting {
        keys: vec![key],
        ..Default::default()
      })
    })
    .unwrap();
  let mako = lab.stage.mako.clone();
  lab
    .stage
    .cx
    .update(|cx| mako.update(cx, |this, _| this.settings = settings));
  let mut list = watching();
  list.setup.rules = vec![Item::new(
    id(20),
    Rule::new(
      "Waiting",
      Condition::Update,
      RuleHosts::Some(vec![key]),
      vec![id(10)],
      None,
    ),
  )];
  lab.show(list);
  lab.pass("waiting host", |stage| {
    stage
      .label(&format!("rule-{}", String::from(id(20))))
      .is_some_and(|s| s.contains("until waiting has its key"))
  });
  lab.edit(20);
  let tick = lab.stage.find(format!("rule-host-{}", String::from(key))).unwrap();
  assert_eq!(tick.checked(), Some(true));
  assert!(tick.label().unwrap().contains("waits for its key"));
  lab.stage.save("setup-waiting");
  assert!(lab.sentence().contains("on waiting"));
  lab.fill("rule-name", "Renamed");
  lab.save_rule();
  assert!(lab.last_sent().contains(&String::from(key)));
  lab.stage.click("rules-add");
  lab.pick("Hosts", "Some hosts");
  assert!(lab.stage.find(format!("rule-host-{}", String::from(key))).is_none());
}

#[test]
fn it_keeps_the_exact_temperature_in_every_unit() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  for (number, unit) in (0_u32..).zip(UNITS) {
    lab.stage.click("rules-add");
    lab.set_unit(unit);
    lab.alerts_on("Temperature");
    let start = words(unit, unit.starting_limit());
    assert!(lab.sentence().contains(&start), "{}", lab.sentence());
    let range = unit.limits();
    for (typed, error) in [
      (range.start() - 1, "The lowest is "),
      (range.end() + 1, "The highest is "),
    ] {
      lab.fill("rule-limit", &typed.to_string());
      lab.stage.click("alert-form-save");
      let said = lab.stage.label("rule-limit-error").unwrap();
      assert!(said.starts_with(error), "{said}");
    }
    lab.stage.click("alert-form-cancel");
    lab.stage.click("notice-Discard");

    // A limit that somebody typed in one unit, seen in another.
    let limit = unit.limit_to_celsius(unit.starting_limit() + 1);
    let heat = Condition::Temperature {
      limit,
      minutes: 1,
      sensor: Sensor::Cpu,
    };
    for (step, shown) in (0_u32..).zip(UNITS) {
      let name = format!("Heat {number}{step}");
      lab.set_unit(shown);
      lab.show(with_rule(&name, heat));
      let row = format!("rule-{}", String::from(id(20)));
      lab.pass("the rule did not come", |stage| {
        stage.label(&row).is_some_and(|label| label.contains(&name))
      });
      lab.edit(20);
      assert!(
        lab.sentence().contains(&words(shown, shown.limit(limit))),
        "{unit:?} {shown:?}"
      );
      assert_eq!(lab.copy("rule-limit"), shown.limit(limit).to_string());
      // The unit can change while the form is open.
      for other in UNITS.into_iter().filter(|_| step == number) {
        lab.set_unit(other);
        assert!(lab.sentence().contains(&words(other, other.limit(limit))));
        assert_eq!(lab.copy("rule-limit"), other.limit(limit).to_string());
      }
      lab.fill("rule-name", &format!("{name} new"));
      lab.save_rule();
      let sent = format!("\"limit\":{limit:?}");
      let script = lab.watcher.script();
      let last = script
        .heard
        .iter()
        .rfind(|heard| heard.contains("\"type\":\"change\""))
        .unwrap();
      assert!(last.contains(&sent) && last.contains(&format!("{name} new")), "{last}");
    }
  }
}

#[test]
fn it_keeps_what_the_next_condition_counts_too() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.click("rules-add");
  lab.fill("rule-limit", "70");
  lab.fill("rule-minutes", "12");
  lab.pick("Which metric", "Memory");
  assert!(lab.sentence().contains("Memory over 70% for 12 minutes"));
  lab.alerts_on("Host down");
  assert!(lab.sentence().contains("Host down for 12 minutes"));
  lab.alerts_on("Disk nearly full");
  assert!(lab.sentence().contains("over 70% full"));
  lab.alerts_on("Temperature");
  assert!(lab.sentence().contains("CPU temperature over 85 °C for 12 minutes"));
  // A load has no start value, since it follows from how many cores a host has.
  lab.alerts_on("A metric");
  lab.pick("Which metric", "Load");
  assert_eq!(lab.sentence(), "This rule is not complete yet. Type each number.");
  // The name follows until the user types one.
  assert!(lab.stage.shows("rule-name-hint"));
  lab.fill("rule-name", "Mine");
  assert!(!lab.stage.shows("rule-name-hint"));
  lab.alerts_on("Update");
  lab.save_rule();
  assert_eq!(asked(&lab.watcher, "\"name\":\"Mine\""), 1);
}

#[test]
fn it_lets_go_of_what_another_mako_removes() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let mut list = watching();
  let rule = Rule::new(
    "Both",
    Condition::Update,
    RuleHosts::Some(vec![id(1), id(2)]),
    vec![id(10), id(11)],
    None,
  );
  list.setup.rules = vec![Item::new(id(20), rule)];
  lab.show(list.clone());
  lab.pass("the rule did not come", |stage| {
    stage.label("rules-summary").as_deref() == Some("1 rule.")
  });
  lab.edit(20);
  assert_eq!(lab.status(), "No changes");
  // The watcher takes both out of the rule, which gives the rule a new version.
  list.setup.hosts.remove(1);
  list.setup.destinations.remove(1);
  let less = Rule::new(
    "Both",
    Condition::Update,
    RuleHosts::Some(vec![id(1)]),
    vec![id(10)],
    None,
  );
  list.setup.rules[0] = list.setup.rules[0].changed(less);
  let version = list.setup.rules[0].version();
  let new = list.setup.hosts[1].clone();
  list.setup.hosts[1] = Item::new(id(4), new.value().clone());
  lab.show(list);
  lab.pass("nothing says that it is gone", |stage| stage.shows("rule-host-gone-0"));
  let gone = " is gone from the watcher since this form opened. It is no longer part of the rule.";
  assert_eq!(lab.stage.label("rule-host-gone-0").unwrap(), format!("“pi”{gone}"));
  assert_eq!(
    lab.stage.label("rule-destination-gone-0").unwrap(),
    format!("“Pager”{gone}")
  );
  assert!(!lab.tick("host", 4).1);
  assert_eq!(lab.status(), "No changes");

  // One goes between the check and the save.
  lab.toggle("host", 4);
  lab.say(refused(EditRefusal::Gone {
    id: id(4),
    list: ListKind::Hosts,
  }));
  lab.stage.click("alert-form-save");
  lab.pass("the list does not say it", |stage| stage.shows("rule-host-error"));
  assert!(
    lab.last_sent().contains(&format!("\"version\":{version}")),
    "{}",
    lab.last_sent()
  );
  assert!(!lab.tick("host", 4).1);
  lab.stage.save("rule-form-gone");
}

#[test]
fn it_says_at_each_field_what_is_wrong() {
  let mut lab = Lab::new(560.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.turn_theme(Mode::Light);
  lab.stage.click("rules-add");
  let long = "n".repeat(101);
  for (kind, field, text, words) in [
    ("CPU", "rule-limit", "", "Type a limit."),
    ("CPU", "rule-limit", "abc", "“abc” is not a number."),
    ("CPU", "rule-limit", "95.5", "Only whole numbers work here, such as 96."),
    ("CPU", "rule-limit", "0", "The lowest is 1 %."),
    ("CPU", "rule-limit", "100", "The highest is 99 %."),
    ("Latency", "rule-limit", "", "Type a limit."),
    ("Latency", "rule-limit", "fast", "“fast” is not a number."),
    (
      "Latency",
      "rule-limit",
      "12.5",
      "Only whole numbers work here, such as 13.",
    ),
    ("Latency", "rule-limit", "0", "The lowest is 1 ms."),
    ("Latency", "rule-limit", "5001", "The highest is 5,000 ms."),
    (
      "Load",
      "rule-limit",
      "8.55",
      "A load takes one decimal at most, such as 8.5.",
    ),
    ("Load", "rule-limit", "0", "The lowest is 0.1."),
    ("Load", "rule-limit", "1001", "The highest is 1,000."),
    ("Download", "rule-limit", "100001", "The highest is 100,000 Mbit/s."),
    ("CPU", "rule-minutes", "", "Type how many minutes."),
    ("CPU", "rule-minutes", "1.5", "Only whole minutes work here."),
    ("CPU", "rule-minutes", "0", "The shortest is 1 minute."),
    (
      "CPU",
      "rule-minutes",
      "1441",
      "The longest is 1,440 minutes, which is a day.",
    ),
    ("CPU", "rule-name", "", "A rule needs a name."),
    (
      "CPU",
      "rule-name",
      &long,
      "A name has 100 characters at most. This one has 101.",
    ),
    (
      "CPU",
      "rule-name",
      "host DOWN",
      "Another rule is named “host DOWN”. Pick another name.",
    ),
  ] {
    lab.pick("Which metric", kind);
    for (other, good) in [("rule-limit", "50"), ("rule-minutes", "5"), ("rule-name", "Mine")] {
      lab.fill(other, if other == field { text } else { good });
    }
    lab.stage.click("alert-form-save");
    let error = format!("{field}-error");
    assert_eq!(lab.stage.label(&error).as_deref(), Some(words), "{text}");
  }
  let right = lab.stage.find("alert-form".into()).unwrap().bounds().right();
  assert!(right <= px(560.0));
  lab.stage.save("rule-form-error");
  // It goes as soon as the field changes, and nothing went out meanwhile.
  lab.fill("rule-name", "Mine");
  assert!(lab.stage.find("rule-name-error".into()).is_none());
  assert_eq!(lab.sent(), 0);
}

#[test]
fn it_says_in_which_unit_a_temperature_was_typed() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  lab.set_unit(Temperature::Celsius);
  let heat = Condition::Temperature {
    limit: Temperature::Fahrenheit.limit_to_celsius(184),
    minutes: 5,
    sensor: Sensor::Cpu,
  };
  lab.show(with_rule("Heat", heat));
  lab.pass("the rule did not come", |stage| {
    stage.label("rules-summary").as_deref() == Some("1 rule.")
  });
  lab.edit(20);
  assert_eq!(
    lab.stage.label("rule-typed").as_deref(),
    Some(
      "This limit was typed as 184 °F and shows as the nearest whole number. Saving does not change it unless you \
       type a new one."
    )
  );
  assert_eq!(lab.status(), "No changes");
  lab.stage.save("rule-form-typed");
  lab.fill("rule-limit", "80");
  assert!(!lab.stage.shows("rule-typed"));
}

#[test]
fn it_says_what_a_rule_with_open_alerts_does_next() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let down = Condition::HostDown {
    minutes: 5,
  };
  let mut list = with_rule("Down", down);
  list.alerts = vec![down_alert(list.now)];
  list.all_alerts = 1;
  lab.show(list.clone());
  lab.pass("the rule did not come", |stage| {
    stage.label("rules-summary").as_deref() == Some("1 rule.")
  });
  lab.edit(20);
  lab.toggle("destination", 11);
  assert_eq!(
    lab.stage.label("rule-destinations-note").as_deref(),
    Some("A destination that joins this rule hears about its 1 open alert at once.")
  );
  lab.pick("Hosts", "Some hosts");
  lab.toggle("host", 1);
  assert_eq!(
    lab.stage.label("rule-ends").as_deref(),
    Some("Saving ends 1 open alert, since the rule will no longer cover pi. Each destination hears that.")
  );
}

#[test]
fn it_says_which_alerts_end_and_settles_a_clash() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let down = Condition::HostDown {
    minutes: 5,
  };
  let mut list = with_rule("Down", down);
  list.alerts = vec![down_alert(list.now)];
  list.all_alerts = 1;
  lab.show(list.clone());
  lab.pass("the rule did not come", |stage| {
    stage.label("rules-summary").as_deref() == Some("1 rule.")
  });
  lab.edit(20);
  lab.fill("rule-minutes", "7");
  assert!(!lab.stage.shows("rule-ends"));
  lab.alerts_on("Update");
  assert_eq!(
    lab.stage.label("rule-ends").as_deref(),
    Some("Saving ends 1 open alert, since the rule will alert on something else. Each destination hears that.")
  );
  lab.alerts_on("Host down");
  let theirs = Rule::new("Theirs", down, RuleHosts::Some(vec![id(1)]), Vec::new(), None);
  let theirs = list.setup.rules[0].changed(theirs);
  lab.say(refused(EditRefusal::Moved(Some(ShownItem::Rule(theirs.clone())))));
  lab.stage.click("alert-form-save");
  lab.box_says("Another Mako changed the rule while this form was open");
  let pane = |stage: &mut Stage, index: usize| {
    let id = gpui_kit::ElementId::from(("notice-pane", index));
    let pane = stage.cx.update_window(stage.window, |_, window, _| window.try_find(id));
    pane.unwrap().unwrap().label().unwrap().to_owned()
  };
  assert_eq!(
    pane(&mut lab.stage, 0),
    "Yours, not saved: Down\nHost down for 7 minutes\nOn every host\nTo Home"
  );
  assert_eq!(
    pane(&mut lab.stage, 1),
    "On the watcher now: Theirs\nHost down for 5 minutes\nOn nas\nTo no destination"
  );
  lab.stage.save("rule-form-clash");
  lab.say(saved_as(id(20), Some(3)));
  lab.stage.click("notice-Keep mine");
  let watcher = &lab.watcher;
  lab
    .stage
    .wait("nothing went out", |_| asked(watcher, "\"version\":2") == 1);
  let longer = Condition::HostDown {
    minutes: 7,
  };
  let mine = Rule::new("Down", longer, RuleHosts::Every, vec![id(10)], None);
  list.setup.rules = vec![theirs.changed(mine)];
  lab.show(list);
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
}

#[test]
fn it_says_which_hosts_can_report_latency() {
  let mut lab = Lab::with_size(560.0, 3200.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.turn_theme(Mode::Light);
  let mut list = watching();
  list.setup.hosts[0] = Item::new(id(1), WatchedHost::new("desk", "", HostSource::Local).shown());
  list.hosts[0].health.reports.latency = Reported::No;
  list.hosts[1].health.reports.latency = Reported::Yes;
  lab.show(list);
  lab.stage.click("rules-add");
  lab.stage.click("rule-limit");
  lab.stage.press(&["shift-tab", "enter"]);
  assert!(lab.sentence().contains("Latency over … ms for 5 minutes"));
  lab.fill("rule-limit", "100");
  lab.pick("Hosts", "Some hosts");
  lab.pass("the reports did not come", |stage| {
    stage
      .label(&format!("rule-host-{}", String::from(id(1))))
      .is_some_and(|s| s.contains("desk"))
  });
  assert_eq!(
    lab.tick("host", 1).0,
    "desk, This computer, cannot report this: the watcher runs on it"
  );
  assert_eq!(lab.tick("host", 2).0, "pi, Agent");
  assert_eq!(lab.tick("host", 3).0, "tower, Agent, not known yet");
  lab.toggle("host", 1);
  assert!(
    lab
      .stage
      .label("rule-hosts-note")
      .unwrap()
      .contains("the watcher runs on it")
  );
  lab.stage.save("latency-rule-local");
  lab.save_rule();
}

#[test]
fn it_says_which_hosts_cannot_report() {
  let mut lab = Lab::with_size(560.0, 4000.0);
  lab.stage.turn_to(Page::Rules);
  let long = "h".repeat(100);
  let mut list = watching();
  let old = list.setup.hosts[1].value().clone();
  let mut value = serde_json::to_value(&old).unwrap();
  value["name"] = long.clone().into();
  let host = serde_json::from_value(value).unwrap();
  list.setup.hosts[1] = list.setup.hosts[1].changed(host);
  for (health, can) in list
    .hosts
    .iter_mut()
    .zip([Reported::Yes, Reported::No, Reported::Unknown])
  {
    health.health.reports.gpu = can;
  }
  lab.show(list);
  lab.pass("the hosts did not come", |stage| {
    stage.label("hosts-summary").is_some() || stage.shows("rules-add")
  });
  lab.stage.click("rules-add");
  lab.pick("Which metric", "GPU");
  lab.pass("the new reports did not come", |stage| {
    stage.label("rule-hosts-note").is_some_and(|note| note.contains(&long))
  });
  let note = lab.stage.label("rule-hosts-note").unwrap();
  assert_eq!(
    note,
    format!("1 host cannot report this: {long}. The rule works for the others.")
  );
  lab.pick("Hosts", "Some hosts");
  assert_eq!(lab.tick("host", 1).0, "nas, Agent");
  assert!(
    lab
      .tick("host", 2)
      .0
      .starts_with(&format!("{long}, Agent, cannot report this: "))
  );
  assert_eq!(lab.tick("host", 3).0, "tower, Agent, not known yet");
  lab.toggle("host", 2);
  let note = lab.stage.label("rule-hosts-note").unwrap();
  assert!(note.starts_with("None of the chosen hosts can report this"), "{note}");
  let right = lab.stage.find("alert-form".into()).unwrap().bounds().right();
  assert!(right <= px(560.0));
  lab.stage.save("rule-form-cannot");
  lab.save_rule();
}

#[test]
fn it_starts_with_the_only_destination() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  let mut list = watching();
  list.setup.destinations.truncate(1);
  list.setup.hosts.clear();
  list.setup.rules.clear();
  lab.show(list.clone());
  let row = format!("rule-{}", String::from(id(21)));
  lab.pass("the setup did not come", |stage| stage.find(row.clone()).is_none());
  lab.stage.click("rules-add");
  assert!(lab.tick("destination", 10).1);
  assert!(
    lab
      .stage
      .label("rule-hosts-note")
      .unwrap()
      .starts_with("This Mako has no host yet.")
  );
  lab.stage.click("alert-form-cancel");
  assert!(!lab.stage.shows("alert-form"));
  list.setup.destinations.clear();
  lab.show(list);
  lab.stage.click("rules-add");
  lab.pass("nothing says that there is none", |stage| {
    stage
      .label("rule-destinations-note")
      .is_some_and(|note| note.starts_with("There is no destination yet"))
  });
}

#[test]
fn it_ticks_among_200_hosts_with_the_keyboard() {
  let mut lab = Lab::with_size(1360.0, 6000.0);
  lab.stage.turn_to(Page::Rules);
  let mut list = watching();
  let host = list.setup.hosts[0].value().clone();
  let named = |number: usize| {
    let mut value = serde_json::to_value(&host).unwrap();
    value["name"] = format!("host-{number:03}").into();
    Item::new(
      id(u8::try_from(number).unwrap()),
      serde_json::from_value(value).unwrap(),
    )
  };
  list.setup.hosts = (1..=200).map(named).collect();
  let pager = list.setup.destinations[0].value().clone();
  let named = |number: u8| {
    let mut value = serde_json::to_value(&pager).unwrap();
    value["name"] = format!("place-{number}").into();
    Item::new(id(number), serde_json::from_value(value).unwrap())
  };
  list.setup.destinations = (221..=240).map(named).collect();
  lab.show(list);
  lab.stage.click("rules-add");
  lab.pick("Hosts", "Some hosts");
  let last = format!("rule-host-{}", String::from(id(200)));
  lab.pass("the hosts did not come", |stage| stage.find(last.clone()).is_some());
  // A click leaves the focus in the limit. From there it is minutes, name, two buttons, the filter, and the rows.
  for _ in 0..5 + 30 {
    lab.stage.press(&["tab"]);
  }
  let at = (1..=200).find(|number| {
    let row = format!("rule-host-{}", String::from(id(*number)));
    lab.stage.find(row).and_then(|row| row.focused()) == Some(true)
  });
  assert_eq!(at, Some(30));
  lab.stage.press(&["space"]);
  assert!(lab.tick("host", 30).1);
  lab.stage.draw();
  let row = format!("rule-host-{}", String::from(id(30)));
  let row = lab.stage.find(row).unwrap().bounds();
  let frame = lab.stage.find("rule-host-list".into()).unwrap().bounds();
  assert!(
    row.top() >= frame.top() && row.bottom() <= frame.bottom(),
    "{row:?} {frame:?}"
  );
  lab.stage.save("rule-form-many");
  lab.fill("rule-host-filter", "HOST-19");
  let gone = format!("rule-host-{}", String::from(id(30)));
  assert!(lab.stage.find(gone).is_none());
  lab.toggle("host", 195);
  lab.fill("rule-host-filter", "nothing");
  assert!(lab.sentence().contains("on host-030 and host-195"));
  for number in 221..=240 {
    lab.fill("rule-destination-filter", &format!("place-{number}"));
    lab.toggle("destination", number);
  }
  lab.save_rule();
  let sent = lab.last_sent();
  assert!((221..=240).all(|number| sent.contains(&String::from(id(number)))));
}
