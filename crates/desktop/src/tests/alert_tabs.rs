use gpui_kit::Role;
use mako_model::{Destination, Item, RuleHosts, Service};
use mako_monitor::{Shown, Watcher, WatcherState};
use pretty_assertions::assert_eq;

use super::{
  alert_forms::{Lab, MARK},
  alert_rules::alert,
  alerts::{id, watcher, watching},
  *,
};
use crate::screens::alerts::Page;

const NAMES: [&str; 5] = ["Open now", "Rules", "Destinations", "Hosts", "Watcher"];
/// Something that only this tab shows.
const PARTS: [(Page, &str); 5] = [
  (Page::Open, "open-alerts-title"),
  (Page::Rules, "rules-title"),
  (Page::Destinations, "destinations-title"),
  (Page::Hosts, "hosts-summary"),
  (Page::Watcher, "watcher-title"),
];

fn said(stage: &mut Stage) -> [String; 5] {
  NAMES.map(|name| stage.label(&format!("Alerts-tab-{name}")).unwrap())
}

#[test]
fn it_shows_one_part_at_a_time_and_keeps_the_last_tab() {
  let mut lab = Lab::new(1360.0);
  let stage = &mut lab.stage;
  assert_eq!(stage.read(|mako| mako.alerts.tabs.chosen()), Page::Open);
  for (at, (page, part)) in PARTS.into_iter().enumerate() {
    stage.click(SharedString::from(format!("Alerts-tab-{}", NAMES[at])));
    assert_eq!(stage.read(|mako| mako.alerts.tabs.chosen()), page);
    let shown: Vec<_> = PARTS.iter().filter(|(_, part)| stage.shows(part)).collect();
    assert_eq!(shown, [&(page, part)]);
  }
  stage.press(&["left"]);
  assert!(stage.shows("hosts-summary"));
  stage.open(Screen::Servers);
  stage.open(Screen::Alerts);
  assert!(stage.shows("hosts-summary"));
}

#[test]
fn it_counts_and_marks_what_is_behind_each_tab() {
  let mut lab = Lab::new(1360.0);
  let mut list = watching();
  list.alerts = vec![alert(1, 1)];
  list.all_alerts = 1;
  list.setup.rules.truncate(1);
  list.destinations.clear();
  lab.show(list.clone());
  lab.pass("the alert did not come", |stage| said(stage)[0] == "Open now, 1");
  let calm = said(&mut lab.stage);
  assert_eq!(calm[1], "Rules, 1");
  assert_eq!(calm[2], "Destinations, 2");
  // A rule without a destination sends nothing.
  let condition = list.setup.rules[0].value().condition();
  let silent = mako_model::Rule::new("Quiet", condition, RuleHosts::Every, Vec::new(), None);
  list.setup.rules.push(Item::new(id(33), silent));
  list.can_write = false;
  lab.show(list);
  lab.pass("the rule did not come", |stage| {
    said(stage)[1] == "Rules, 2, needs a look"
  });
  assert_eq!(said(&mut lab.stage)[4], "Watcher, needs a look");
}

#[test]
fn it_keeps_a_typed_secret_behind_another_tab() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Destinations);
  lab.stage.click("destinations-add");
  lab.stage.click("destination-form-secret");
  lab.paste(MARK);
  let is_unsaved = |stage: &mut Stage| said(stage)[2].ends_with(", not saved yet");
  assert!(is_unsaved(&mut lab.stage));
  for name in ["Rules", "Watcher", "Open now"] {
    lab.stage.click(SharedString::from(format!("Alerts-tab-{name}")));
    assert!(!lab.stage.shows("alert-form") && is_unsaved(&mut lab.stage), "{name}");
  }
  // The page still asks before it lets the text go, and shows the form that it asks about.
  lab.stage.click("Servers");
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Alerts);
  assert!(lab.stage.shows("alert-form-notice"));
  assert_eq!(lab.stage.read(|mako| mako.alerts.tabs.chosen()), Page::Destinations);
  lab.stage.click("notice-Discard");
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Servers);
}

#[test]
fn it_goes_to_destinations_from_a_rule_and_back() {
  let mut lab = Lab::new(1360.0);
  lab.stage.turn_to(Page::Rules);
  lab.stage.click("rules-add");
  lab.stage.click("rule-name");
  lab.paste("Mine");
  lab.stage.click("rule-add-destination");
  assert_eq!(lab.stage.read(|mako| mako.alerts.tabs.chosen()), Page::Destinations);
  // The rule waits under the form of the destination, still not saved.
  assert_eq!(said(&mut lab.stage)[1].split(", ").last(), Some("not saved yet"));
  lab.stage.click("alert-form-cancel");
  assert_eq!(lab.stage.read(|mako| mako.alerts.tabs.chosen()), Page::Rules);
  assert!(lab.stage.shows("rule-back"));
}

#[test]
fn it_fits_each_tab_in_both_themes() {
  let mut lab = Lab::new(1000.0);
  let mut list = watching();
  list.alerts = vec![alert(1, 1)];
  list.all_alerts = 1;
  let service = Service::Discord {
    address: None,
  };
  let long = Destination::new("a-destination-with-a-long-name", service);
  list
    .setup
    .destinations
    .push(Item::new(id(12), long).map(Destination::shown));
  lab.show(list);
  lab.pass("the alert did not come", |stage| said(stage)[0] == "Open now, 1");
  for mode in [Mode::Dark, Mode::Light] {
    lab.stage.turn_theme(mode);
    for width in [1000.0, 560.0] {
      lab.stage.resize(width, 1000.0);
      for ((page, part), name) in PARTS.into_iter().zip(NAMES) {
        lab.stage.turn_to(page);
        for id in ["Alerts-tabs", part] {
          assert!(lab.stage.area(id).right() <= px(width), "{id} {width}");
        }
        lab.stage.save(&format!("alert-tabs-{mode:?}-{width}-{name}"));
      }
    }
  }
}

#[test]
fn it_says_how_the_watcher_is_above_the_other_tabs() {
  let now = mako_model::now();
  let gone = |minutes: i64| WatcherState::NoAnswer {
    since: Some(now - minutes * 60_000),
  };
  let mut new = watching();
  new.setup.rules.clear();
  let mut full = watching();
  full.can_write = false;
  let cases = [
    (
      "well",
      WatcherState::Watching,
      watching(),
      "Watching. The watcher is watching",
      "About the watcher",
    ),
    (
      "new",
      WatcherState::Watching,
      new,
      "Watching. The watcher is ready and has no rules yet. Add a destination first, so alerts have a place to go. Then \
       add rules.",
      "Add a destination",
    ),
    (
      "full",
      WatcherState::Watching,
      full,
      "Watching. The watcher is watching, but cannot save",
      "What to do",
    ),
    (
      "warning",
      gone(5),
      watching(),
      "No answer. The watcher has not answered since",
      "What to do",
    ),
    (
      "bad",
      WatcherState::Stopped,
      watching(),
      "Stopped. The watcher stopped by a fault. What shows below is from the last contact.",
      "What to do",
    ),
  ];
  for mode in [Mode::Dark, Mode::Light] {
    for width in [1000.0, 560.0] {
      let mut stage = Stage::with_size(width, 900.0, hosts());
      stage.open(Screen::Alerts);
      stage.turn_theme(mode);
      for (name, state, list, words, label) in cases.clone() {
        stage.turn_to(Page::Open);
        let is_old = state != WatcherState::Watching;
        let shown = watcher(state.clone(), Some((list, 5)))
          .shown()
          .clone()
          .map(|shown| Shown {
            is_old,
            ..shown
          });
        stage.show_watcher(Watcher::new(shown, state));
        let strip = stage.find("watcher-strip".into()).unwrap();
        assert_eq!(strip.role(), Some(Role::Status));
        let said = strip.label().unwrap();
        assert!(said.starts_with(words), "{said}");
        assert_eq!(
          said.contains(". Below is what Mako knew at "),
          name == "warning",
          "{said}"
        );
        assert_eq!(stage.label("watcher-strip-open").as_deref(), Some(label));
        let (strip, button) = (strip.bounds(), stage.area("watcher-strip-open"));
        assert!(strip.right() <= px(width) && button.right() <= strip.right(), "{name}");
        assert!(strip.bottom() <= stage.area("Alerts-tabs").top());
        stage.save(&format!("alert-strip-{name}-{mode:?}-{width}"));
        stage.click("watcher-strip-open");
        if name == "new" {
          assert_eq!(stage.read(|mako| mako.alerts.tabs.chosen()), Page::Destinations);
          assert_eq!(stage.find("destinations-title".into()).unwrap().focused(), Some(true));
          assert_eq!(stage.label("watcher-strip-open").as_deref(), Some("About the watcher"));
          stage.click("watcher-strip-open");
        }
        assert_eq!(stage.find("watcher-title".into()).unwrap().focused(), Some(true));
        assert!(!stage.shows("watcher-strip"));
      }
      stage.show_watcher(watcher(WatcherState::Connecting, None));
      stage.turn_to(Page::Open);
      assert!(!stage.shows("watcher-strip"));
    }
  }
}
