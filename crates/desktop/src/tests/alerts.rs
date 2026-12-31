use gpui_kit::Role;
use mako_model::{
  Alert, CallFailure, Condition, Contact, Delivery, Destination, DestinationHealth, DownReason, HostHealth, HostSource,
  Item, ItemId, Outside, Ping, Pings, Reports, Rule, RuleHosts, Secret, Service, Setup, Trouble, Unusable,
  WatchedHealth, WatchedHost, Watching,
};
use mako_monitor::{Shown, Watcher, WatcherState};

use super::*;

const MINUTE: i64 = 60_000;

impl Stage {
  /// Shows a watcher as if the monitor had heard this of it.
  pub(super) fn show_watcher(&mut self, watcher: Watcher) {
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.alerts.show(watcher, mako_model::now(), cx);
        cx.notify();
      });
    });
    self.draw();
  }

  /// What a screen reader says for each fact in the panel of the watcher.
  fn facts(&mut self) -> Vec<String> {
    let names = ["Last contact", "Hosts", "Rules", "Destinations", "Outside address"];
    names
      .iter()
      .filter_map(|name| self.label(&format!("watcher-fact-{name}")))
      .collect()
  }
}

pub(super) fn id(number: u8) -> ItemId {
  format!("{number:016x}").try_into().unwrap()
}

/// A watcher in this state, with a setup from so many minutes ago if there is one.
pub(super) fn watcher(state: WatcherState, shown: Option<(Watching, i64)>) -> Watcher {
  let is_old = state != WatcherState::Watching;
  let shown = shown.map(|(watching, minutes)| Shown {
    at: mako_model::now() - minutes * MINUTE,
    is_old,
    watching: Arc::new(watching),
  });
  Watcher::new(shown, state)
}

/// A watcher of three hosts with two rules, two destinations and an outside address.
pub(super) fn watching() -> Watching {
  let hosts = [("nas", "nas.lan"), ("pi", "pi.lan"), ("tower", "tower.lan")];
  let hosts = (1..)
    .zip(hosts)
    .map(|(number, (name, address))| Item::new(id(number), WatchedHost::new(name, address, HostSource::Agent)));
  let destinations = (10..).zip(["Home", "Pager"]).map(|(number, name)| {
    let service = Service::Discord {
      address: Some(Secret::new("https://discord.com/api/webhooks/1/a")),
    };
    Item::new(id(number), Destination::new(name, service))
  });
  let down = Condition::HostDown {
    minutes: 5,
  };
  let setup = Setup {
    destinations: destinations.collect(),
    hosts: hosts.collect(),
    outside: Some(Item::new(
      id(30),
      Outside {
        address: Secret::new("https://ping.example.com/x"),
      },
    )),
    rules: vec![
      Item::new(
        id(20),
        Rule::new("Host down", down, RuleHosts::Every, vec![id(10)], None),
      ),
      Item::new(id(21), Rule::new("Silent", down, RuleHosts::Every, Vec::new(), None)),
    ],
  };
  let now = mako_model::now();
  let health = |number, contact| WatchedHealth {
    health: HostHealth {
      contact,
      last_reading: Some(now),
      lost_since: None,
      reports: Reports::default(),
    },
    host: id(number),
  };
  let delivery = |number, delivery| DestinationHealth {
    arrived: None,
    delivery,
    destination: id(number),
    failing_since: None,
    failure: None,
    lost: None,
    may_have_open_test: false,
    next_try: None,
    test: None,
    waiting: 0,
    waiting_since: None,
  };
  Watching {
    alerts: Vec::new(),
    all_alerts: 0,
    can_write: true,
    changes: 0,
    destinations: vec![delivery(10, Delivery::Works), delivery(11, Delivery::Fails)],
    hosts: vec![
      health(1, Contact::Connected),
      health(2, Contact::NoAnswer),
      health(3, Contact::Connected),
    ],
    id: "00000000000000000000000000000001".to_owned().try_into().unwrap(),
    now,
    old_places: Vec::new(),
    pings: Pings {
      failing_since: None,
      last: Some(Ping {
        answer: Ok(200),
        at: now,
      }),
    },
    setup: setup.shown(),
  }
}

mod open_alerts {
  use pretty_assertions::assert_eq;

  use super::*;

  /// An open alert of the host with this number, from so many minutes ago.
  fn alert(number: u8, host: u8, minutes: i64, trouble: Trouble) -> Alert {
    Alert {
      host: id(host),
      host_name: ["nas", "pi", "tower"][usize::from(host) - 1].into(),
      id: format!("{number:032x}").try_into().unwrap(),
      rule: id(20),
      rule_name: "Busy".into(),
      started: mako_model::now() - minutes * MINUTE,
      trouble,
    }
  }

  fn crashed(app: &str) -> Trouble {
    Trouble::AppCrashed {
      app: app.into(),
    }
  }

  fn down() -> Trouble {
    Trouble::HostDown {
      reason: DownReason::NoAnswer,
    }
  }

  fn name(part: &str, number: u8) -> String {
    format!("{part}-{number:032x}")
  }

  fn with(alerts: Vec<Alert>) -> Watcher {
    let mut watching = watching();
    watching.all_alerts = alerts.len();
    watching.alerts = alerts;
    watcher(WatcherState::Watching, Some((watching, 0)))
  }

  #[test]
  fn it_cuts_a_long_name_until_somebody_presses_it() {
    let mut stage = Stage::with_size(560.0, 1400.0, hosts());
    stage.turn_theme(Mode::Light);
    stage.open(Screen::Alerts);
    let long = "photo-library-with-face-search-".repeat(6);
    let disk = Trouble::DiskFull {
      disk: "/srv".into(),
      limit: 90.0,
      value: None,
    };
    stage.show_watcher(with(vec![
      alert(1, 1, 1, crashed(&long)),
      alert(2, 2, 2, disk),
      alert(3, 3, 3, down()),
    ]));
    let height = |stage: &mut Stage| stage.find(name("alert-text", 1)).unwrap().bounds().size.height;
    let short = height(&mut stage);
    assert!(stage.label(&name("alert", 1)).unwrap().contains(&long));
    assert_eq!(stage.label(&name("alert-text", 1)).as_deref(), Some("Show all of it"));
    stage.save("alerts-long");
    stage.click(SharedString::from(name("alert-text", 1)));
    assert!(height(&mut stage) > short * 2.0);
    let right = stage.find(name("alert", 1)).unwrap().bounds().right();
    assert!(right <= px(560.0));
    stage.click(SharedString::from(name("alert-text", 1)));
    assert_eq!(height(&mut stage), short);
  }

  #[test]
  fn it_leads_only_to_a_host_of_this_mako() {
    let mut stage = Stage::new(hosts());
    let host = Host::new("my-nas", "other.lan:1", SourceType::Agent).unwrap();
    stage.monitor.add_host(host, "").unwrap();
    let settings = stage.monitor.settings();
    let mine = settings
      .hosts()
      .iter()
      .find(|host| host.name() == "my-nas")
      .unwrap()
      .id();
    stage.open(Screen::Alerts);
    let mut alerts: Vec<_> = (1..=3).map(|host| alert(host, host, 1, down())).collect();
    alerts[0].host = mine;
    stage.show_watcher(with(alerts));
    assert_eq!(stage.label(&name("alert-host", 1)).as_deref(), Some("Page of my-nas"));
    for other in [2, 3] {
      assert_eq!(stage.label(&name("alert-host", other)), None);
      stage.click(SharedString::from(name("alert", other)));
      assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Alerts);
    }
    stage.click(SharedString::from(name("alert-host", 1)));
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host("my-nas".into()));
  }

  #[test]
  fn it_marks_what_starts_and_ends_and_keeps_the_focus() {
    let mut stage = Stage::new(hosts());
    stage.open(Screen::Alerts);
    let (first, second) = (alert(1, 1, 5, down()), alert(2, 1, 9, crashed("plex")));
    stage.show_watcher(with(vec![first.clone(), second.clone()]));
    let spoken = stage.label(&name("alert", 1)).unwrap();
    assert!(
      spoken.starts_with("Host down on nas. nas is down: no answer. since "),
      "{spoken}"
    );
    assert!(spoken.ends_with(". Rule Busy."), "{spoken}");
    assert!(!spoken.contains("new"));
    let focused = |stage: &mut Stage| {
      [name("alert", 1), name("alert", 2), "open-alerts-title".to_owned()]
        .into_iter()
        .find(|id| {
          stage
            .find(id.clone())
            .is_some_and(|element| element.focused() == Some(true))
        })
    };
    stage.press(&["tab"]);
    assert_eq!(focused(&mut stage), Some(name("alert", 1)));
    let third = alert(3, 1, 0, crashed("photos"));
    stage.show_watcher(with(vec![third.clone(), second.clone()]));
    assert!(stage.label(&name("alert", 3)).unwrap().contains(", new. Rule"));
    assert!(stage.label(&name("alert", 1)).unwrap().contains(", ended at "));
    assert_eq!(focused(&mut stage), Some(name("alert", 2)));
    assert_eq!(stage.label("open-alerts-count").as_deref(), Some("Open now: 2 alerts"));
    stage.save("alerts-ended");
    stage.show_watcher(with(vec![third]));
    assert_eq!(focused(&mut stage).as_deref(), Some("open-alerts-title"));
    let mako = stage.mako.clone();
    let later = mako_model::now() + MINUTE;
    let has_changed = stage
      .cx
      .update(|cx| mako.update(cx, |mako, cx| mako.alerts.follow(Watcher::default(), later, cx)));
    assert!(has_changed);
    stage.cx.update(|cx| mako.update(cx, |_, cx| cx.notify()));
    stage.draw();
    assert_eq!(stage.label(&name("alert", 1)), None);
    assert!(!stage.label(&name("alert", 3)).unwrap().contains("new"));
    stage.show_watcher(watcher(WatcherState::Stopped, None));
    assert_eq!(stage.find("watcher-title".into()).unwrap().focused(), Some(true));
  }

  #[test]
  fn it_shows_20_at_a_time_and_narrows() {
    let mut stage = Stage::with_size(1360.0, 7000.0, hosts());
    stage.open(Screen::Alerts);
    let many = |count: u16| -> Vec<_> {
      let alerts = (0..count).map(|number| {
        let mut alert = alert(0, 1, number.into(), crashed(&format!("app-{number}")));
        alert.id = format!("{number:032x}").try_into().unwrap();
        alert
      });
      alerts.collect()
    };
    let shows = |stage: &mut Stage, number: u16| stage.label(&format!("alert-{number:032x}")).is_some();
    stage.show_watcher(with(many(1)));
    assert_eq!(stage.label("open-alerts-count").as_deref(), Some("Open now: 1 alert"));
    assert!(!stage.shows("open-alerts-filter"));
    stage.show_watcher(with(many(60)));
    assert!(shows(&mut stage, 19) && !shows(&mut stage, 20));
    assert_eq!(stage.label("more-open-alerts").as_deref(), Some("Show 20 more of 60"));
    for _ in 0..2 {
      stage.click("more-open-alerts");
    }
    assert!(shows(&mut stage, 59));
    assert!(!stage.shows("more-open-alerts"));
    stage.show_watcher(with(many(500)));
    assert_eq!(stage.label("more-open-alerts").as_deref(), Some("Show 20 more of 500"));
    let mut cut = watching();
    (cut.alerts, cut.all_alerts) = (many(1000), 1240);
    stage.show_watcher(watcher(WatcherState::Watching, Some((cut, 0))));
    assert_eq!(
      stage.label("open-alerts-count").as_deref(),
      Some("Open now: 1240 alerts, of which the newest 1000 are here")
    );
    let mako = stage.mako.clone();
    let window = stage.window;
    stage
      .cx
      .update_window(window, |_, window, cx| {
        mako.update(cx, |mako, cx| {
          mako.scroll.set_offset(gpui_kit::Point::default());
          let filter = mako.alerts.filter().clone();
          filter.update(cx, |filter, cx| filter.set_value("APP-77", window, cx));
        });
      })
      .unwrap();
    stage.draw();
    assert!(stage.label("open-alerts-count").unwrap().ends_with(", 11 shown"));
    assert!(shows(&mut stage, 77) && shows(&mut stage, 779) && !shows(&mut stage, 78));
    stage.save("alerts-many");
  }

  #[test]
  fn it_tells_nothing_wrong_from_nothing_watched() {
    let mut stage = Stage::new(hosts());
    stage.open(Screen::Alerts);
    stage.show_watcher(with(Vec::new()));
    assert_eq!(
      stage.label("no-open-alerts").as_deref(),
      Some("Nothing is wrong. The watcher watches 3 hosts and no rule is over its limit.")
    );
    assert_eq!(stage.label("open-alerts-count").as_deref(), Some("Open now: none"));
    let mut empty = watching();
    empty.setup.hosts.clear();
    stage.show_watcher(watcher(WatcherState::Watching, Some((empty, 0))));
    assert_eq!(
      stage.label("no-open-alerts").as_deref(),
      Some("Nothing is open, and nothing can open yet: no rule covers a host.")
    );
    stage.show_watcher(watcher(WatcherState::Connecting, None));
    assert!(!stage.shows("no-open-alerts"));
    assert!(!stage.shows("open-alerts-count"));
  }
}

mod tab {
  use pretty_assertions::assert_eq;

  use super::*;

  #[test]
  fn it_marks_the_tab_while_something_needs_a_look_and_drops_the_mark_by_itself() {
    let mut stage = Stage::with_size(560.0, 900.0, Vec::new());
    let mut fine = watching();
    for health in &mut fine.destinations {
      health.delivery = Delivery::Works;
    }
    stage.show_watcher(watcher(WatcherState::Watching, Some((fine.clone(), 0))));
    assert_eq!(stage.label("Alerts").as_deref(), Some("Alerts"));
    let mut failing = fine.clone();
    failing.destinations[0].delivery = Delivery::Fails;
    for (state, shown) in [
      (WatcherState::Watching, Some((failing, 0))),
      (
        WatcherState::NoAnswer {
          since: None,
        },
        Some((fine.clone(), 5)),
      ),
      (WatcherState::Stopped, None),
    ] {
      stage.show_watcher(watcher(state.clone(), shown));
      assert_eq!(
        stage.label("Alerts").as_deref(),
        Some("Alerts, needs a look"),
        "{state:?}"
      );
    }
    stage.save("alerts-tab-needs-a-look");
    stage.show_watcher(watcher(WatcherState::Watching, Some((fine, 0))));
    assert_eq!(stage.label("Alerts").as_deref(), Some("Alerts"));
  }

  #[test]
  fn it_opens_alerts_by_its_key_but_not_while_the_user_types() {
    let mut stage = Stage::new(Vec::new());
    stage.press(&["a"]);
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Alerts);
    stage.press(&["u"]);
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Lookup);
    stage.press(&["/"]);
    assert!(stage.is_typing());
    stage.write("a");
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Lookup);
    stage.press(&["escape", "escape", "?"]);
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Help);
  }
}

mod watcher_panel {
  use pretty_assertions::assert_eq;

  use super::*;

  #[test]
  fn it_counts_what_the_watcher_does() {
    let mut stage = Stage::new(hosts());
    stage.open(Screen::Alerts);
    // 14 Nov 2023 at 22:13 in UTC.
    let at = 1_700_000_000_000;
    let shown = Shown {
      at,
      is_old: false,
      watching: Arc::new(watching()),
    };
    stage.show_watcher(Watcher::new(Some(shown), WatcherState::Watching));
    let facts = stage.facts();
    let here = jiff::Timestamp::from_millisecond(at)
      .unwrap()
      .to_zoned_datetime(jiff::tz::TimeZone::system());
    assert_eq!(facts[0], here.strftime("Last contact: %b %-d %H:%M").to_string());
    assert_eq!(
      facts[1..4],
      [
        "Hosts: 3 watched, 2 reached now",
        "Rules: 2, of which 1 sends nothing",
        "Destinations: 2, of which 1 fails now",
      ]
    );
    assert!(facts[4].starts_with("Outside address: Answers, last call at "));
    let mut bad = watching();
    bad.pings = Pings {
      failing_since: Some(bad.now),
      last: Some(Ping {
        answer: Err(CallFailure::NoAnswer),
        at: bad.now,
      }),
    };
    stage.show_watcher(watcher(WatcherState::Watching, Some((bad, 0))));
    assert!(stage.facts()[4].starts_with("Outside address: Does not answer since "));
    let mut empty = watching();
    (empty.setup, empty.hosts, empty.destinations) = (Setup::default().shown(), Vec::new(), Vec::new());
    stage.show_watcher(watcher(WatcherState::Watching, Some((empty, 0))));
    assert_eq!(
      stage.facts()[1..],
      [
        "Hosts: None that a rule covers",
        "Rules: None yet",
        "Destinations: None yet",
        "Outside address: Not set"
      ]
    );
    stage.save("alerts-new");
  }

  #[test]
  fn it_fits_a_narrow_window_and_the_light_theme() {
    let mut stage = Stage::with_size(560.0, 900.0, hosts());
    stage.open(Screen::Alerts);
    let away = watcher(
      WatcherState::NoAnswer {
        since: Some(mako_model::now()),
      },
      Some((watching(), 0)),
    );
    stage.show_watcher(away);
    stage.turn_theme(Mode::Light);
    stage.save("alerts-narrow");
    for name in ["watcher-state", "watcher-fact-Hosts"] {
      let bounds = stage.find(name.into()).unwrap().bounds();
      assert!(bounds.right() <= px(560.0), "{name}");
    }
  }

  #[test]
  fn it_has_words_for_each_state() {
    let mut stage = Stage::new(hosts());
    stage.open(Screen::Alerts);
    let now = mako_model::now();
    let gone = |minutes| WatcherState::NoAnswer {
      since: Some(now - minutes * MINUTE),
    };
    let old = |minutes| Some((watching(), minutes));
    let mut full = watching();
    full.can_write = false;
    let mut empty = watching();
    empty.setup.rules = Vec::new();
    let cases = [
      (
        "connecting",
        WatcherState::Connecting,
        None,
        "Connecting. Starting the watcher…",
      ),
      (
        "watching",
        WatcherState::Watching,
        old(0),
        "Watching. The watcher is watching",
      ),
      (
        "no-rules",
        WatcherState::Watching,
        Some((empty, 0)),
        "Watching. The watcher is ready and has no rules yet",
      ),
      (
        "cannot-save",
        WatcherState::Watching,
        Some((full, 0)),
        "Watching. The watcher is watching, but cannot save",
      ),
      (
        "away",
        gone(2),
        old(2),
        "No answer. The watcher has not answered since ",
      ),
      (
        "away-long",
        gone(61),
        old(61),
        "No answer. The watcher has not answered since ",
      ),
      (
        "never",
        WatcherState::NoAnswer {
          since: None,
        },
        None,
        "No answer. Mako cannot start the watcher",
      ),
      (
        "damaged",
        WatcherState::CannotRead(Unusable::Damaged),
        None,
        "Cannot read its file. The watcher cannot read its setup",
      ),
      (
        "newer",
        WatcherState::CannotRead(Unusable::Newer),
        None,
        "Cannot read its file. The watcher cannot read its setup",
      ),
      (
        "stopped",
        WatcherState::Stopped,
        old(3),
        "Stopped. The watcher stopped by a fault",
      ),
      (
        "mako-old",
        WatcherState::MakoTooOld,
        None,
        "Mako too old. A newer Mako runs the watcher",
      ),
    ];
    for (shot, state, shown, words) in cases {
      let has_facts = shown.is_some();
      let is_watching = state == WatcherState::Watching;
      stage.show_watcher(watcher(state, shown));
      let badge = stage.find("watcher-state".into()).unwrap();
      assert_eq!(badge.role(), Some(Role::Status));
      let spoken = badge.label().unwrap().to_owned();
      assert!(spoken.starts_with(words), "{spoken}");
      assert_eq!(stage.facts().len(), if has_facts { 5 } else { 0 }, "{shot}");
      assert_eq!(stage.shows("watcher-side"), shot == "cannot-save");
      // Whenever the watcher runs, the page says that it stops while this computer sleeps.
      let lines: Vec<_> = (0..4)
        .filter_map(|at| stage.label(&format!("watcher-line-{at}")))
        .collect();
      let says_sleep = lines.iter().any(|line| line.contains("While this computer sleeps"));
      assert_eq!(says_sleep, is_watching, "{shot}");
      stage.save(&format!("alerts-{shot}"));
    }
  }
}
