use mako_config::Temperature;
use mako_model::{
  Alert, Condition, DownReason, EditRefusal, Item, Rule, RuleHosts, Sensor, ShownItem, Trouble, Watching,
};
use pretty_assertions::assert_eq;

use super::{
  alert_forms::{Lab, asked, refused, saved_as},
  alerts::{id, watching},
  *,
};

const UNITS: [Temperature; 4] = [
  Temperature::Celsius,
  Temperature::Fahrenheit,
  Temperature::Kelvin,
  Temperature::Rankine,
];

impl Lab {
  fn alerts_on(&mut self, kind: &str) {
    self.pick("What it alerts on", kind);
  }

  /// Opens the form of a rule.
  fn edit(&mut self, number: u8) {
    let id = format!("rule-edit-{}", String::from(id(number)));
    self.stage.click(SharedString::from(id));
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

  fn pick(&mut self, title: &str, label: &str) {
    self.stage.click(SharedString::from(format!("{title}: {label}")));
  }

  /// Saves a new rule, and waits until the form is gone.
  fn save_rule(&mut self) {
    self.say(saved_as(id(40), Some(1)));
    self.stage.click("alert-form-save");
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
}

fn with_rule(name: &str, condition: Condition) -> Watching {
  let mut watching = watching();
  let rule = Rule::new(name, condition, RuleHosts::Every, vec![id(10)], None);
  watching.setup.rules = vec![Item::new(id(20), rule)];
  watching
}

#[test]
fn it_adds_a_rule_of_each_condition() {
  let mut lab = Lab::new(1360.0);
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
fn it_goes_to_the_saved_rule_and_asks_nothing_about_an_untouched_one() {
  let mut lab = Lab::new(1360.0);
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
  lab.save_rule();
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
fn it_keeps_what_the_next_condition_counts_too() {
  let mut lab = Lab::new(1360.0);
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
fn it_says_at_each_field_what_is_wrong() {
  let mut lab = Lab::new(560.0);
  lab.stage.turn_theme(Mode::Light);
  lab.stage.click("rules-add");
  let long = "n".repeat(101);
  for (kind, field, text, words) in [
    ("CPU", "rule-limit", "", "Type a limit."),
    ("CPU", "rule-limit", "abc", "“abc” is not a number."),
    ("CPU", "rule-limit", "95.5", "Only whole numbers work here, such as 96."),
    ("CPU", "rule-limit", "0", "The lowest is 1 %."),
    ("CPU", "rule-limit", "100", "The highest is 99 %."),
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
fn it_keeps_the_exact_temperature_in_every_unit() {
  let mut lab = Lab::new(1360.0);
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
      // The unit can change while the form is open.
      for other in UNITS.into_iter().filter(|_| step == number) {
        lab.set_unit(other);
        assert!(lab.sentence().contains(&words(other, other.limit(limit))));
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
fn it_says_in_which_unit_a_temperature_was_typed() {
  let mut lab = Lab::new(1360.0);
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
fn it_says_which_alerts_end_and_settles_a_clash() {
  let mut lab = Lab::new(1360.0);
  let down = Condition::HostDown {
    minutes: 5,
  };
  let mut list = with_rule("Down", down);
  list.alerts = vec![Alert {
    host: id(2),
    host_name: "pi".into(),
    id: "00000000000000000000000000000009".to_owned().try_into().unwrap(),
    rule: id(20),
    rule_name: "Down".into(),
    started: list.now,
    trouble: Trouble::HostDown {
      reason: DownReason::NoAnswer,
    },
  }];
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
  lab.say(refused(EditRefusal::Moved(Some(ShownItem::Rule(theirs)))));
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
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  assert_eq!(asked(&lab.watcher, "\"version\":2"), 1);
}

#[test]
fn it_adds_no_rule_to_100() {
  let mut lab = Lab::new(1360.0);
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
