use gpui_kit::Role;
use mako_model::{
  CallFailure, Condition, Contact, Delivery, Destination, DestinationHealth, HostHealth, HostSource, Item, ItemId,
  Outside, Ping, Pings, Reports, Rule, RuleHosts, Secret, Service, Setup, Unusable, WatchedHealth, WatchedHost,
  Watching,
};
use mako_monitor::{Shown, Watcher, WatcherState};

use super::*;

const MINUTE: i64 = 60_000;

impl Stage {
  /// What a screen reader says for each fact in the panel of the watcher.
  fn facts(&mut self) -> Vec<String> {
    let names = ["Last contact", "Hosts", "Rules", "Destinations", "Outside address"];
    names
      .iter()
      .filter_map(|name| self.label(&format!("watcher-fact-{name}")))
      .collect()
  }

  /// Shows a watcher as if the monitor had heard this of it.
  fn show_watcher(&mut self, watcher: Watcher) {
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.alerts.watcher = watcher;
        cx.notify();
      });
    });
    self.draw();
  }
}

fn id(number: u8) -> ItemId {
  format!("{number:016x}").try_into().unwrap()
}

/// A watcher of three hosts with two rules, two destinations and an outside address.
fn watching() -> Watching {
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

/// A watcher in this state, with a setup from so many minutes ago if there is one.
fn watcher(state: WatcherState, shown: Option<(Watching, i64)>) -> Watcher {
  let is_old = state != WatcherState::Watching;
  let shown = shown.map(|(watching, minutes)| Shown {
    at: mako_model::now() - minutes * MINUTE,
    is_old,
    watching: Arc::new(watching),
  });
  Watcher::new(shown, state)
}

mod watcher_panel {
  use pretty_assertions::assert_eq;

  use super::*;

  #[test]
  fn it_counts_what_the_watcher_does() {
    let mut stage = Stage::new(hosts());
    stage.open(Screen::Alerts);
    let clock = Clock::TwentyFour;
    let time = crate::format::time(mako_model::now(), &clock);
    stage.show_watcher(watcher(WatcherState::Watching, Some((watching(), 0))));
    let facts = stage.facts();
    assert!(facts[0].starts_with(&format!("Last contact: {}", &time[..2])) || time.ends_with("00"));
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
}
