use pretty_assertions::assert_eq;

use super::*;

impl Stage {
  fn change_apps(&mut self, snapshot: Snapshot) {
    self.change_host(0, &Event::Snapshot(Box::new(snapshot)));
  }

  fn counts(&mut self, name: &str) -> (Option<String>, Option<String>) {
    let mut count = |id: &str| self.label(&format!("{id}-{name}"));
    (count("app-updates"), count("app-actions"))
  }
}

/// This many apps with an update, with a need for action, and with both.
fn apps(updates: usize, actions: usize, both: usize) -> Snapshot {
  let app = |index: usize, has_update: bool, needs_action: bool| {
    App::default()
      .with_action_required(needs_action)
      .with_name(format!("app-{index}-{has_update}-{needs_action}"))
      .with_state(AppState::Running)
      .with_update(has_update.then(|| "2.0".into()))
  };
  let updates = (0..updates).map(|index| app(index, true, false));
  let actions = (0..actions).map(|index| app(index, false, true));
  let both = (0..both).map(|index| app(index, true, true));
  let current = [app(0, false, false)];
  let crashed = [app(1, false, false).with_state(AppState::Crashed)];
  let apps = updates.chain(actions).chain(both).chain(current).chain(crashed);
  Snapshot::default()
    .with_at(mako_model::now())
    .with_tasks(Tasks::Apps(apps.collect()))
}

fn nas(name: &str, snapshot: &Snapshot) -> HostState {
  host(name, SourceType::TrueNas, Gem::Blue, 38.0, snapshot)
}

#[test]
fn it_counts_the_apps_of_each_truenas_host() {
  let mut offline = nas("offline", &apps(3, 2, 0));
  offline.apply(&Event::Disconnected {
    cause: mako_model::Cause::NoAnswer,
    reason: "No route to host".into(),
    stop: None,
  });
  let waiting = Host::new("waiting", "nas.lan", SourceType::TrueNas).unwrap();
  let no_apps = Snapshot::default().with_tasks(Tasks::Apps(Vec::new()));
  let hosts = vec![
    nas("both", &apps(1, 0, 1)),
    nas("one", &apps(0, 1, 0)),
    nas("many", &apps(12, 10, 0)),
    nas("updates", &apps(1, 0, 0)),
    nas("current", &apps(0, 0, 0)),
    nas("no-apps", &no_apps),
    offline,
    HostState::new(waiting, None, Vec::new()),
    host("agent", SourceType::Agent, Gem::Green, 24.0, &Snapshot::default()),
    host("ssh", SourceType::Ssh, Gem::Teal, 24.0, &Snapshot::default()),
    host("local", SourceType::Local, Gem::Gold, 24.0, &Snapshot::default()),
  ];
  let mut stage = Stage::with_size(1360.0, 2000.0, hosts);
  let expected = [
    ("both", Some("2"), Some("1"), ", 2 app updates, 1 app needs action"),
    ("one", None, Some("1"), ", 1 app needs action"),
    ("many", Some("12"), Some("10"), ", 12 app updates, 10 apps need action"),
    ("updates", Some("1"), None, ", 1 app update"),
    ("current", None, None, ""),
    ("no-apps", None, None, ""),
    ("offline", None, None, ""),
    ("waiting", None, None, ""),
    ("agent", None, None, ""),
    ("ssh", None, None, ""),
    ("local", None, None, ""),
  ];
  for (name, updates, actions, words) in expected {
    let shown = stage.counts(name);
    assert_eq!((shown.0.as_deref(), shown.1.as_deref()), (updates, actions), "{name}");
    assert_eq!(
      stage.label(&format!("host-{name}")).unwrap(),
      format!("Open {name}{words}")
    );
  }
  stage.turn_theme(Mode::Dark);
  stage.save("app-counts-dark");
  stage.turn_theme(Mode::Light);
  stage.save("app-counts-light");
  for name in ["both", "one", "many", "updates", "current"] {
    stage.open(Screen::Overview);
    let shown = stage.counts(name);
    stage.click(SharedString::from(format!("host-{name}")));
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host(name.into()));
    let mut number = |id: &str| {
      stage
        .label(id)
        .and_then(|words| words.split(' ').next().map(ToOwned::to_owned))
    };
    let page = (number("task-updates"), number("task-actions"));
    assert_eq!(page, shown, "{name}");
  }
}

#[test]
fn it_follows_the_apps_of_a_host() {
  let mut stage = Stage::new(vec![nas("nas", &apps(0, 0, 0))]);
  assert_eq!(stage.counts("nas"), (None, None));
  stage.change_apps(apps(1, 2, 0));
  assert_eq!(stage.counts("nas"), (Some("1".into()), Some("2".into())));
  stage.change_apps(apps(0, 1, 0));
  assert_eq!(stage.counts("nas"), (None, Some("1".into())));
}

#[test]
fn it_keeps_the_counts_beside_a_long_name() {
  let name = "the-big-storage-box-in-the-hall-closet";
  let mut stage = Stage::with_size(560.0, 1330.0, vec![nas(name, &apps(12, 10, 0))]);
  let count = stage.find(format!("app-actions-{name}")).unwrap();
  assert!(count.bounds().right() < px(24.0 + 1.08 * 281.0), "{:?}", count.bounds());
  stage.save("app-counts-narrow");
}
