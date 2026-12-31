use mako_model::{CallFailure, Ping, Pings, Watching};
use mako_monitor::{WatcherState, daemon::way::stand_in::Reaction};
use pretty_assertions::assert_eq;

use super::{
  alert_forms::{Lab, MARK, asked, refused, saved_as},
  alerts::{id, watcher, watching},
  *,
};
use crate::screens::alerts::Page;

impl Lab {
  fn says(&mut self, id: &str) -> String {
    self.stage.label(id).unwrap_or_default()
  }

  /// Shows a setup, and waits until the summary of the part starts with these words.
  fn show_until(&mut self, watching: Watching, words: &str) {
    self.show(watching);
    self.pass("the part did not change", |stage| {
      let summary = stage.label("outside-summary");
      summary.is_some_and(|summary| summary.starts_with(words))
    });
  }
}

/// A setup with nothing to call.
fn bare() -> Watching {
  let mut watching = watching();
  watching.setup.outside = None;
  watching.pings = Pings::default();
  watching
}

fn failing(failure: CallFailure, minutes: i64) -> Watching {
  let mut watching = watching();
  watching.pings = Pings {
    failing_since: Some(watching.now - minutes * 60_000),
    last: Some(Ping {
      answer: Err(failure),
      at: watching.now,
    }),
  };
  watching
}

#[test]
fn it_says_at_the_field_what_is_wrong() {
  let mut lab = Lab::new(560.0);
  lab.stage.turn_to(Page::Watcher);
  lab.stage.turn_theme(Mode::Light);
  lab.show_until(bare(), "Not set.");
  lab.stage.click("outside-main");
  let long = format!("https://a.example/{}", "x".repeat(2100));
  for (typed, words) in [
    ("ftp://a.example", "The address must start with http:// or https://."),
    ("https://a.example/a b", "An address cannot hold a space."),
    (&long, "This address is 2,118 characters long. The most is 2,000."),
  ] {
    lab.paste(typed);
    lab.stage.click("alert-form-save");
    assert_eq!(lab.says("outside-error"), words);
    assert!(lab.stage.shows("alert-form"));
  }
  assert!(lab.says("outside-hint").contains("(2,118 now)"));
  lab.paste(&long[..2000]);
  assert!(!lab.stage.shows("outside-error"));
  lab.stage.save("outside-long");
  assert!(lab.says("outside-hint").contains("(2,000 now)"));
  assert_eq!(lab.sent(), 0);
  lab.watcher.script().reaction = Reaction::Silent;
  lab.stage.click("alert-form-save");
  assert!(lab.status().starts_with("Saving."));
  assert!(!lab.stage.shows("outside-error"));
}

#[test]
fn it_says_how_the_calls_go() {
  let mut stage = Stage::with_size(1360.0, 2600.0, hosts());
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Watcher);
  let mut new = watching();
  new.pings = Pings::default();
  let running = WatcherState::Watching;
  for (state, watching, summary, line) in [
    (&running, new, "Set. The first call goes out now.", "starting now"),
    (&running, watching(), "Answers. Last call at ", "was answered."),
    (
      &running,
      failing(CallFailure::NoConnection, 1),
      "Fails since ",
      "One miss can be chance.",
    ),
    (
      &running,
      failing(CallFailure::NoAnswer, 4 * 24 * 60),
      "Fails since ",
      "failed: no answer in 10 seconds. The service behind it",
    ),
    (
      &running,
      failing(CallFailure::NoSuchAddress, 1),
      "Fails since ",
      "failed: there is no such address.",
    ),
    (
      &running,
      failing(CallFailure::Redirect, 1),
      "Fails since ",
      "failed: it points to another address, which the watcher does not follow.",
    ),
    (
      &running,
      failing(CallFailure::Status(404), 1),
      "Fails since ",
      "failed: it answered 404.",
    ),
    (
      &WatcherState::Stopped,
      watching(),
      "Not called now: the watcher does not run.",
      "nothing calls this address",
    ),
  ] {
    stage.show_watcher(watcher(state.clone(), Some((watching, 0))));
    let said = stage.label("outside-summary").unwrap();
    assert!(said.contains(summary), "{said}");
    let said = stage.label("outside-call").unwrap();
    assert!(said.contains(line), "{said}");
  }
  let button = stage.find("outside-main".into()).unwrap();
  assert_eq!(button.disabled(), Some(true));
  stage.click("outside-main");
  assert!(!stage.shows("alert-form"));
}

#[test]
fn it_says_when_another_mako_was_first() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Watcher);
  lab.show_until(bare(), "Not set.");
  lab.stage.click("outside-main");
  lab.paste("https://a.example");
  let theirs = watching().setup.item(id(30)).unwrap();
  lab.say(refused(mako_model::EditRefusal::Moved(Some(theirs))));
  lab.stage.click("alert-form-save");
  let said = lab.box_says("Another Mako set the outside address first.");
  assert!(said.ends_with("It cannot be shown."), "{said}");
}

#[test]
fn it_sets_replaces_and_removes_the_address() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Watcher);
  lab.show_until(bare(), "Not set.");
  assert_eq!(lab.says("outside-main"), "Add an address");
  assert!(!lab.stage.shows("outside-remove"));
  lab.stage.save("outside-none");

  lab.stage.click("outside-main");
  assert_eq!(lab.status(), "No changes");
  assert!(!lab.stage.shows("outside-plain"));
  // The focus starts in the field.
  lab.paste(&format!("  http://ann:{MARK}@10.0.0.5:8080/{MARK}  "));
  assert!(
    lab
      .says("outside-plain")
      .starts_with("This address starts with http://.")
  );
  lab.stage.save("outside-form");
  let set = watching();
  lab.say(saved_as(set.setup.outside.as_ref().unwrap().id(), Some(1)));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  let sent = format!("http://ann:{MARK}@10.0.0.5:8080/{MARK}\"");
  lab.stage.wait("the spaces went along", |_| asked(watcher, &sent) == 1);
  lab.show(set);
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  assert_eq!(lab.says("alert-saved"), "Saved");
  assert_eq!(lab.stage.find("outside-main".into()).unwrap().focused(), Some(true));
  assert_eq!(lab.says("outside-origin"), "https://ping.example.com/…");
  assert!(lab.says("outside-summary").starts_with("Answers. Last call at "));
  lab.stage.save("outside-saved");
  let saved_at = lab.stage.read(|mako| mako.alerts.saved_at()).unwrap();
  for (after, is_shown) in [(3999, true), (4000, false)] {
    let mako = lab.stage.mako.clone();
    lab.stage.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        let watcher = mako.monitor.watcher();
        mako.alerts.follow(watcher, saved_at + after, cx);
        cx.notify();
      })
    });
    lab.stage.draw();
    assert_eq!(lab.stage.shows("alert-saved"), is_shown, "after {after} ms");
  }

  lab.stage.click("outside-main");
  assert!(!lab.stage.shows("outside-origin"));
  lab.stage.save("outside-replace");
  lab.stage.click("alert-form-cancel");

  lab.stage.click("outside-remove");
  assert!(lab.says("removal-question").starts_with("Remove the outside address?"));
  lab.stage.save("outside-remove");
  lab.stage.click("alert-form-cancel");
  assert_eq!(lab.stage.find("outside-remove".into()).unwrap().focused(), Some(true));
  lab.stage.click("outside-remove");
  lab.say(saved_as(id(30), None));
  lab.stage.click("alert-form-save");
  let watcher = &lab.watcher;
  lab
    .stage
    .wait("nothing went out", |_| asked(watcher, "\"remove\"") == 1);
  lab.show(bare());
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  assert_eq!(lab.says("outside-main"), "Add an address");
  assert_eq!(lab.stage.find("outside-main".into()).unwrap().focused(), Some(true));
}
