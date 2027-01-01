use mako_model::{
  CheckError, Destination, EditRefusal, Field, Header, Item, Problem, Region, Secret, Service, ShownDestination,
  ShownItem,
};
use pretty_assertions::assert_eq;

use super::{
  alert_forms::{Lab, MARK, asked, refused, saved_as},
  alerts::{id, watching},
  *,
};
use crate::screens::alerts::Page;

const ADDRESS: &str = "https://discord.com/api/webhooks/123/";

impl Lab {
  fn field_error(&mut self, field: &str) -> Option<String> {
    self.stage.label(&format!("destination-form-{field}-error"))
  }

  fn fill_destination_name(&mut self, text: &str) {
    self.stage.click("destination-form-name");
    if text.is_empty() {
      self.stage.press(&["ctrl-a", "backspace"]);
    } else {
      self.paste(text);
    }
  }

  fn fill_secret(&mut self, text: &str) {
    self.stage.click("destination-form-secret");
    self.paste(text);
  }
}

impl Lab {
  fn fill_header(&mut self, name: &str, value: &str) {
    self.stage.click("destination-form-header-name");
    if name.is_empty() {
      self.stage.press(&["ctrl-a", "backspace"]);
    } else {
      self.paste(name);
    }
    self.stage.click("destination-form-header-value");
    if value.is_empty() {
      self.stage.press(&["ctrl-a", "backspace"]);
    } else {
      self.paste(value);
    }
  }

  /// Opens the form of a saved webhook, with a secret header or without.
  fn open_hook(&mut self, has_header: bool) {
    let mut list = watching();
    list.setup.destinations.push(hook("Hook", has_header));
    self.show(list);
    let edit = format!("destination-edit-{}", String::from(id(12)));
    self.pass("the hook did not come", |stage| stage.find(edit.clone()).is_some());
    self.stage.click(edit);
  }
}

fn hook(name: &str, has_header: bool) -> Item<ShownDestination> {
  let service = Service::Webhook {
    address: Some(Secret::new("https://hooks.example.com/zq")),
    header: has_header.then(|| Header {
      name: "X-Token".into(),
      value: Some(Secret::new("zq-value")),
    }),
  };
  Item::new(id(12), Destination::new(name, service)).map(Destination::shown)
}

#[test]
fn it_adds_a_destination_from_a_rule_and_goes_back_to_it() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.click("rules-add");
  lab.stage.click("rule-name");
  lab.paste("High CPU");
  lab.stage.click("rule-add-destination");
  // No question about the rule comes.
  assert!(!lab.stage.shows("alert-form-notice"));
  assert_eq!(
    lab.stage.label("destination-form-waits").as_deref(),
    Some(
      "The rule “High CPU” waits for this destination. What you typed there is kept. Save and Cancel both lead back \
       to it."
    )
  );
  lab.stage.save("destination-form-from-rule");
  // Cancel goes back with nothing changed, and asks nothing.
  lab.stage.click("alert-form-cancel");
  assert_eq!(
    lab.stage.label("rule-back").as_deref(),
    Some("You are back from Destinations. Nothing changed.")
  );
  assert_eq!(
    lab.stage.find("rule-add-destination".into()).unwrap().focused(),
    Some(true)
  );
  // A failed save keeps the user there, and Cancel says so in the rule.
  lab.stage.click("rule-add-destination");
  lab.fill_destination_name("Phone");
  lab.fill_secret(&format!("{ADDRESS}{MARK}"));
  lab.say(refused(EditRefusal::CannotWrite));
  lab.stage.click("alert-form-save");
  lab.box_says("");
  assert!(lab.stage.shows("destination-form-waits"));
  lab.stage.click("alert-form-cancel");
  if lab.stage.shows("notice-Discard") {
    lab.stage.click("notice-Discard");
  }
  lab.pass("the rule did not come back", |stage| stage.shows("rule-back"));
  assert_eq!(
    lab.stage.label("rule-back").as_deref(),
    Some("The destination could not be saved, so it is not here. What you typed in this rule is as you left it.")
  );
  // Save goes back, and the rule chooses the new one once the watcher shows it.
  lab.stage.click("rule-add-destination");
  lab.fill_destination_name("Phone");
  lab.fill_secret(&format!("{ADDRESS}{MARK}"));
  lab.say(saved_as(id(12), Some(1)));
  lab.stage.click("alert-form-save");
  lab.pass("the rule did not come back", |stage| {
    stage.label("rule-back").as_deref()
      == Some("“Phone” was saved. Mako chooses it for this rule once the watcher shows it.")
  });
  // A report from before the save changes nothing.
  let mut list = watching();
  list.changes += 1;
  lab.show(list.clone());
  lab.pass("the old report did not come", |stage| {
    let shown = stage
      .monitor
      .watcher()
      .shown()
      .as_ref()
      .map(|shown| shown.watching.changes);
    shown == Some(list.changes)
  });
  let service = Service::Discord {
    address: Some(Secret::new(format!("{ADDRESS}{MARK}"))),
  };
  list
    .setup
    .destinations
    .push(Item::new(id(12), Destination::new("Phone", service)).map(Destination::shown));
  lab.show(list);
  let row = format!("rule-destination-{}", String::from(id(12)));
  lab.pass("the destination did not come", |stage| {
    stage.find(row.clone()).is_some()
  });
  assert_eq!(lab.stage.find(row).unwrap().checked(), Some(true));
  assert_eq!(
    lab.stage.label("rule-back").as_deref(),
    Some("“Phone” was saved and is chosen for this rule.")
  );
  // What was typed in the rule is still there, with the new destination.
  lab.say(saved_as(id(40), Some(2)));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  let chosen = format!("\"destinations\":[\"{}\"]", String::from(id(12)));
  lab.stage.wait("the rule did not go out", |_| {
    asked(watcher, "\"name\":\"High CPU\"") == 1 && asked(watcher, &chosen) == 1
  });
}

#[test]
fn it_adds_a_discord_destination_and_says_what_is_wrong() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  lab.stage.click("destinations-add");
  assert!(lab.stage.shows("destination-form-no-test"));
  lab.stage.save("destination-form-new");
  lab.stage.click("alert-form-save");
  assert_eq!(lab.field_error("name").as_deref(), Some("A destination needs a name."));
  assert_eq!(lab.field_error("secret").as_deref(), Some("Paste the webhook address."));
  assert_eq!(lab.sent(), 0);

  lab.fill_destination_name("home");
  lab.fill_secret(&format!("{ADDRESS}{MARK}"));
  lab.stage.click("alert-form-save");
  assert_eq!(
    lab.field_error("name").as_deref(),
    Some("Another destination is named “home”. Pick another name.")
  );
  lab.fill_destination_name(&"n".repeat(101));
  lab.stage.click("alert-form-save");
  assert_eq!(
    lab.field_error("name").as_deref(),
    Some("A name has 100 characters at most. This one has 101.")
  );
  lab.fill_destination_name("Alerts");
  for (typed, words) in [
    (
      "https://example.com/api/webhooks/1/a",
      "This is not a Discord webhook address. It starts with https://discord.com/api/webhooks/.",
    ),
    (
      "http://discord.com/api/webhooks/1/a",
      "A Discord webhook address starts with https://, not http://.",
    ),
    (
      "https://discord.com/api/webhooks/123",
      "The address is cut short: the number or the code after it is missing. Copy it again with “Copy Webhook URL”.",
    ),
  ] {
    lab.fill_secret(typed);
    lab.stage.click("alert-form-save");
    assert_eq!(lab.field_error("secret").as_deref(), Some(words), "{typed}");
  }
  assert_eq!(lab.sent(), 0);
  lab.fill_secret(&format!("{ADDRESS}{MARK}?thread_id=77"));
  lab.say(saved_as(id(12), Some(1)));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  lab.stage.wait("it did not go out", |_| asked(watcher, MARK) == 1);
  assert_eq!(asked(&lab.watcher, "\"name\":\"Alerts\""), 1);
  assert_eq!(asked(&lab.watcher, "thread_id=77"), 1);
}

#[test]
fn it_adds_a_webhook_with_a_secret_header() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  lab.stage.click("destinations-add");
  lab.fill_destination_name("Hook");
  lab.fill_secret(&format!("{ADDRESS}{MARK}"));
  lab.stage.click("destination-form-kind-Webhook");
  assert_eq!(
    lab.stage.label("destination-form-kind-note").as_deref(),
    Some("What you typed for Discord is dropped. The name stays.")
  );
  for (typed, words) in [
    ("ftp://a.example", "The address must start with http:// or https://."),
    ("https://a.example/a b", "An address cannot hold a space."),
  ] {
    lab.fill_secret(typed);
    lab.stage.click("alert-form-save");
    assert_eq!(lab.field_error("secret").as_deref(), Some(words), "{typed}");
  }
  lab.fill_secret(&format!("http://ann:{MARK}@192.0.2.20:8123/hook"));
  let plain = lab.stage.label("destination-form-plain").unwrap();
  assert!(
    plain.ends_with("all that Mako sends there. Mako does not stop you."),
    "{plain}"
  );
  for (name, value, field, words) in [
    ("", MARK, "header-name", "A header value needs a header name."),
    ("X-Token", "", "header-value", "The header needs a value."),
    (
      "a b",
      MARK,
      "header-name",
      "A header name holds only letters, digits and these signs: ! # $ % & ' * + - . ^ _ ` | ~",
    ),
    (
      "Host",
      MARK,
      "header-name",
      "Mako sets “Host” itself, so it cannot be the secret header. The same holds for Host, Content-Length, \
       Content-Type, Transfer-Encoding, Connection and User-Agent.",
    ),
    (
      "X-Token",
      "é",
      "header-value",
      "A header value holds only letters, digits, signs and spaces of plain ASCII.",
    ),
  ] {
    lab.fill_header(name, value);
    lab.stage.click("alert-form-save");
    assert_eq!(lab.field_error(field).as_deref(), Some(words), "{name}");
  }
  assert_eq!(lab.sent(), 0);
  lab.fill_header("Authorization", &format!("Bearer {MARK}"));
  let plain = lab.stage.label("destination-form-plain").unwrap();
  assert!(plain.contains("the secret header included"), "{plain}");
  assert!(lab.stage.shows("destination-form-authorization"));
  assert!(lab.stage.shows("destination-form-readme"));
  lab.stage.save("destination-form-webhook");
  lab.say(saved_as(id(12), Some(1)));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  lab.stage.wait("it did not go out", |_| {
    asked(watcher, "\"name\":\"Authorization\"") == 1
  });
  assert_eq!(asked(&lab.watcher, MARK), 1);
}

#[test]
fn it_adds_pager_duty_and_asks_for_the_key_again_in_another_region() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  lab.stage.click("destinations-add");
  lab.stage.click("destination-form-kind-PagerDuty");
  lab.fill_destination_name("Pager duty");
  let key = "0".repeat(32);
  for (typed, words) in [
    ("", "Paste the integration key."),
    (
      "00000000000000000000",
      "An integration key has 32 letters and digits. This one has 20.",
    ),
    (
      "0000000000000000-000000000000000",
      "An integration key holds only letters and digits.",
    ),
  ] {
    if typed.is_empty() {
      lab.stage.click("destination-form-secret");
      lab.stage.press(&["ctrl-a", "backspace"]);
    } else {
      lab.fill_secret(typed);
    }
    lab.stage.click("alert-form-save");
    assert_eq!(lab.field_error("secret").as_deref(), Some(words), "{typed}");
  }
  lab.fill_secret(&key);
  lab.stage.click("destination-form-region-EU");
  lab.stage.save("destination-form-pager-duty");
  lab.say(saved_as(id(12), Some(1)));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  lab
    .stage
    .wait("it did not go out", |_| asked(watcher, "\"region\":\"eu\"") == 1);

  let mut list = watching();
  let service = Service::PagerDuty {
    key: Some(Secret::new(&key)),
    region: Region::Us,
  };
  list
    .setup
    .destinations
    .push(Item::new(id(12), Destination::new("Pager duty", service)).map(Destination::shown));
  lab.show(list);
  // The next click opens a form only once this one is closed.
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  let edit = format!("destination-edit-{}", String::from(id(12)));
  lab.pass("it did not come", |stage| stage.find(edit.clone()).is_some());
  lab.stage.click(edit);
  assert_eq!(
    lab.stage.label("destination-form-saved").as_deref(),
    Some("A key is saved. It cannot be shown.")
  );
  lab.stage.click("destination-form-region-EU");
  lab.stage.click("alert-form-save");
  assert_eq!(
    lab.field_error("secret").as_deref(),
    Some("The region changed, so paste the integration key again. Mako does not send a saved key to a new place.")
  );
  lab.stage.click("destination-form-region-US");
  lab.fill_destination_name("On call");
  lab.say(saved_as(id(12), Some(2)));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  lab
    .stage
    .wait("it did not go out", |_| asked(watcher, "\"key\":null") == 1);
}

#[test]
fn it_adds_sentry_and_says_that_mako_cannot_close_its_issues() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  lab.stage.click("destinations-add");
  lab.stage.click("destination-form-kind-Sentry");
  lab.fill_destination_name("Errors");
  let does = lab.stage.label("destination-form-does").unwrap();
  assert!(does.contains("Mako cannot close the issue"), "{does}");
  for (typed, words) in [
    (
      "https://example.com/x",
      "This is not a DSN. A DSN looks like https://key@o0.ingest.sentry.io/0.",
    ),
    (
      "https://00000000000000000000000000000000@o0.ingest.sentry.io/",
      "This DSN has no project number at its end.",
    ),
  ] {
    lab.fill_secret(typed);
    lab.stage.click("alert-form-save");
    assert_eq!(lab.field_error("secret").as_deref(), Some(words), "{typed}");
  }
  lab.fill_secret("http://00000000000000000000000000000000@o0.ingest.sentry.io/7");
  assert!(!lab.stage.shows("destination-form-plain"));
  lab.fill_secret("http://key@notsentry.io/7");
  assert!(lab.stage.shows("destination-form-plain"));
  lab.fill_secret(&format!("http://{MARK}@192.168.1.5:9000/7"));
  let plain = lab.stage.label("destination-form-plain").unwrap();
  assert!(plain.contains("the key included"), "{plain}");
  lab.stage.save("destination-form-sentry");
  lab.say(saved_as(id(12), Some(1)));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  lab
    .stage
    .wait("it did not go out", |_| asked(watcher, "\"sentry\":{\"dsn\":") == 1);

  let mut list = watching();
  let service = Service::Sentry {
    dsn: Some(Secret::new(
      "https://00000000000000000000000000000000@o0.ingest.sentry.io/7",
    )),
  };
  list
    .setup
    .destinations
    .push(Item::new(id(12), Destination::new("Errors", service)).map(Destination::shown));
  lab.show(list);
  // The next click opens a form only once this one is closed.
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  let edit = format!("destination-edit-{}", String::from(id(12)));
  lab.pass("it did not come", |stage| stage.find(edit.clone()).is_some());
  lab.stage.click(edit);
  assert_eq!(
    lab.stage.label("destination-form-saved").as_deref(),
    Some("A DSN is saved for o0.ingest.sentry.io. The rest cannot be shown.")
  );
}

#[test]
fn it_asks_once_and_names_both_when_the_user_leaves_from_a_rule() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.click("rules-add");
  lab.stage.click("rule-name");
  lab.paste("High CPU");
  lab.stage.click("rule-add-destination");
  lab.fill_destination_name("Phone");
  lab.stage.click("Servers");
  let said = lab.box_says("This change is not saved");
  assert!(
    said.contains("Neither the destination nor the rule that waits for it is saved."),
    "{said}"
  );
  lab.stage.click("notice-Discard");
  lab.pass("Mako did not leave", |stage| !stage.shows("alert-form"));
  assert!(!lab.stage.shows("alert-form-notice"));
}

#[test]
fn it_completes_or_removes_each_imported_kind() {
  use mako_config::setup::{Destination as Place, Service as Kind, Waiting};
  for (kind, need, secret) in [
    (Kind::Discord, "webhook address", format!("{ADDRESS}{MARK}")),
    (
      Kind::PagerDuty {
        region: Region::Eu,
      },
      "integration key",
      "0".repeat(32),
    ),
    (Kind::Sentry, "DSN", format!("https://{MARK}@example.org/7")),
    (
      Kind::Webhook {
        header: Some("X-Test".into()),
      },
      "value of its header",
      "https://example.org/send".into(),
    ),
  ] {
    let mut lab = Lab::new(1360.0);
    lab.stage.turn_to(Page::Destinations);
    let settings = lab
      .stage
      .monitor
      .update_settings(|s| {
        s.with_waiting(Waiting {
          destinations: vec![Item::new(
            id(12),
            Place {
              name: "Pending".into(),
              service: kind.clone(),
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
    let key = String::from(id(12));
    lab.pass("row", |stage| {
      stage
        .label(&format!("incomplete-{key}"))
        .is_some_and(|s| s.contains(need))
    });
    assert_eq!(
      lab.stage.label("Alerts").as_deref(),
      Some("Alerts, 1 destination is not complete")
    );
    lab.stage.click(format!("omit-{key}"));
    assert!(
      lab
        .stage
        .label(&format!("incomplete-{key}"))
        .unwrap()
        .contains("Remove “Pending”")
    );
    // The keyboard is on Cancel, and goes back to the button that asked.
    for label in ["Cancel: Pending", "Remove: Pending"] {
      let button = lab.stage.find(format!("omit-{key}")).unwrap();
      assert_eq!((button.label(), button.focused()), (Some(label), Some(true)));
      lab.stage.click(format!("omit-{key}"));
    }
    lab.stage.click(format!("complete-{key}"));
    lab.pass("remove", |stage| stage.find(format!("incomplete-{key}")).is_none());
    let settings = lab
      .stage
      .monitor
      .update_settings(|s| {
        s.with_waiting(Waiting {
          destinations: vec![Item::new(
            id(12),
            Place {
              name: "Pending".into(),
              service: kind.clone(),
            },
          )],
          ..Default::default()
        })
      })
      .unwrap();
    lab.stage.cx.update(|cx| {
      mako.update(cx, |this, cx| {
        this.settings = settings;
        cx.notify();
      })
    });
    lab.pass("back", |stage| stage.find(format!("incomplete-{key}")).is_some());
    lab.stage.click(format!("complete-{key}"));
    lab.stage.click("alert-form-save");
    assert_eq!(lab.sent(), 0);
    lab.fill_secret(&secret);
    if matches!(kind, Kind::Webhook { .. }) {
      lab.stage.click("destination-form-header-value");
      lab.paste(MARK);
      lab.stage.save("setup-complete");
    }
    lab.say(saved_as(id(12), Some(1)));
    lab.stage.click("alert-form-save");
    let watcher = &lab.watcher;
    lab.stage.wait("completion", |_| asked(watcher, "\"version\":0") == 1);
    assert_eq!(asked(watcher, &key), 1);
    let sent: serde_json::Value = serde_json::from_str(watcher.script().heard.last().unwrap()).unwrap();
    let value = &sent["instruction"]["edit"]["destination"]["replace"]["value"];
    let complete: Destination = serde_json::from_value(value.clone()).unwrap();
    let mut list = watching();
    list.setup.destinations.push(Item::new(id(12), complete.shown()));
    lab.show(list);
    lab.pass("saved", |stage| {
      stage
        .label("alert-saved")
        .is_some_and(|s| s.contains("Pending is complete"))
    });
  }
}

#[test]
fn it_counts_no_header_that_it_does_not_show() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  lab.open_hook(true);
  let is_save_off = |lab: &mut Lab| lab.stage.find("alert-form-save".into()).unwrap().disabled();
  assert_eq!(is_save_off(&mut lab), Some(true));
  lab.stage.click("destination-form-header-replace-it");
  lab.fill_header("X-Other", MARK);
  assert_ne!(is_save_off(&mut lab), Some(true));
  lab.stage.click("destination-form-header-keep-it");
  assert_eq!(is_save_off(&mut lab), Some(true));
  lab.stage.click("alert-form-cancel");
  assert!(!lab.stage.shows("alert-form"));
}

#[test]
fn it_edits_the_name_without_the_secret_and_replaces_the_secret() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  let mut list = watching();
  // An open alert sends to Home.
  list.alerts = vec![super::alert_rules::alert(1, 1)];
  list.all_alerts = 1;
  lab.show(list.clone());
  lab.pass("the alert did not come", |stage| {
    stage.label("Alerts-tab-Open now").as_deref() == Some("Open now, 1")
  });
  lab.stage.click(format!("destination-edit-{}", String::from(id(10))));
  assert_eq!(
    lab.stage.label("destination-form-saved").as_deref(),
    Some("Saved: discord.com. The rest cannot be shown.")
  );
  assert_eq!(
    lab.stage.label("destination-form-kind-note").as_deref(),
    Some("The kind cannot change once saved. Add a new destination for another kind.")
  );
  lab.fill_destination_name("House");
  assert!(!lab.stage.shows("destination-form-moves"));
  lab.send(saved_as(id(10), Some(2)));
  let service = Service::Discord {
    address: Some(Secret::new(ADDRESS)),
  };
  let house = Destination::new("House", service).shown();
  list.setup.destinations[0] = list.setup.destinations[0].changed(house);
  lab.show(list);
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  let sent = lab.watcher.script().heard.last().cloned().unwrap();
  assert!(
    sent.contains("\"name\":\"House\"") && sent.contains("\"address\":null"),
    "{sent}"
  );

  lab.stage.click(format!("destination-edit-{}", String::from(id(10))));
  lab.fill_secret(&format!("{ADDRESS}{MARK}"));
  let moves = lab.stage.label("destination-form-moves").unwrap();
  assert!(
    moves.starts_with("Saving moves this destination to a new place while 1 alert is open.")
      && moves.contains("The old channel gets the end messages."),
    "{moves}"
  );
  lab.stage.save("destination-form-edit");
  lab.say(refused(EditRefusal::Check(CheckError::new(
    Field::Address,
    Problem::CutShort,
  ))));
  lab.stage.click("alert-form-save");
  lab.pass("the error did not come", |stage| {
    stage.shows("destination-form-secret-error")
  });
  lab.say(saved_as(id(10), Some(3)));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  lab.stage.wait("it did not go out", |_| asked(watcher, MARK) == 2);
}

#[test]
fn it_keeps_replaces_and_removes_a_saved_header() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  lab.open_hook(true);
  assert_eq!(
    lab.stage.label("destination-form-saved").as_deref(),
    Some("Saved: https://hooks.example.com/… The rest cannot be shown, also not a user name and password in it.")
  );
  assert_eq!(
    lab.stage.label("destination-form-header-saved").as_deref(),
    Some("A header named “X-Token” is saved. Its value cannot be shown.")
  );
  assert!(!lab.stage.shows("destination-form-header-name"));
  lab.stage.save("destination-form-webhook-edit");
  // A saved value does not go to a new address.
  lab.fill_secret("https://other.example.com/zq");
  lab.stage.click("alert-form-save");
  let error = lab.field_error("header-value").unwrap();
  assert!(
    error.starts_with("The address changed, so type the header value again"),
    "{error}"
  );
  lab.stage.click("destination-form-header-replace-it");
  lab.fill_header("X-Other", "");
  lab.stage.click("alert-form-save");
  assert_eq!(
    lab.field_error("header-value").as_deref(),
    Some("The header name changed, so type its value again.")
  );
  assert_eq!(lab.sent(), 0);
  lab.stage.click("destination-form-header-remove-it");
  lab.say(saved_as(id(12), Some(2)));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  lab
    .stage
    .wait("it did not go out", |_| asked(watcher, "\"header\":null") == 1);
}

#[test]
fn it_opens_the_form_on_the_kind_of_a_card() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  let mut list = watching();
  list.setup.destinations.clear();
  list.destinations.clear();
  list.setup.rules.clear();
  lab.show(list);
  lab.pass("the cards did not come", |stage| {
    stage.shows("destination-kind-Webhook")
  });
  lab.stage.click("destination-kind-Webhook");
  let find = lab.stage.label("destination-form-find").unwrap();
  assert!(find.starts_with("Any http:// or https:// address"), "{find}");
}

#[test]
fn it_says_why_add_is_off_with_twenty() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  let mut list = watching();
  let value = list.setup.destinations[0].value().clone();
  list.setup.destinations = (40..60).map(|number| Item::new(id(number), value.clone())).collect();
  lab.show(list);
  lab.pass("the list did not come", |stage| {
    stage
      .label("destinations-add")
      .is_some_and(|label| label.contains("which is the most"))
  });
  lab.stage.click("destinations-add");
  assert!(!lab.stage.shows("alert-form"));
}

#[test]
fn it_shows_no_two_sides_that_hide_an_edit_of_the_header() {
  for has_header in [true, false] {
    let mut lab = Lab::new(1360.0);
    lab.stage.turn_to(Page::Destinations);
    lab.open_hook(has_header);
    if has_header {
      lab.stage.click("destination-form-header-remove-it");
    } else {
      lab.fill_header("X-Token", MARK);
    }
    let theirs = ShownItem::Destination(hook("House", has_header));
    lab.say(refused(EditRefusal::Moved(Some(theirs))));
    lab.stage.click("alert-form-save");
    let said = lab.box_says("Another Mako changed the destination while this form was open.");
    assert!(said.ends_with("cannot be shown, since it can hold a secret."), "{said}");
    let pane = gpui_kit::ElementId::from(("notice-pane", 0_usize));
    let pane = lab
      .stage
      .cx
      .update_window(lab.stage.window, |_, window, _| window.try_find(pane).is_some());
    assert!(!pane.unwrap());
  }
}
