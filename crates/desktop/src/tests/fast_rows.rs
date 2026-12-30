use pretty_assertions::assert_eq;

use super::*;

fn advance(stage: &mut Stage, ms: i64) {
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.captured_at += ms;
      cx.notify();
    })
  });
  stage.draw();
}

fn apps(a: Option<f64>) -> Snapshot {
  let app = |name: &str, cpu| {
    App::default()
      .with_name(name.into())
      .with_cpu(cpu)
      .with_state(AppState::Running)
  };
  let rows = a.into_iter().map(|cpu| app("first", cpu)).chain([app("second", 50.0)]);
  Snapshot::default()
    .with_at(mako_model::now())
    .with_tasks(Tasks::Apps(rows.collect()))
}

fn first_above(stage: &mut Stage, a: &str, b: &str) -> bool {
  stage.center(a.to_owned().into()).y < stage.center(b.to_owned().into()).y
}

fn stage() -> Stage {
  let hosts = vec![
    host("one", SourceType::TrueNas, Gem::Blue, 90.0, &apps(Some(80.0))),
    host("two", SourceType::Agent, Gem::Gold, 50.0, &Snapshot::default()),
  ];
  let mut stage = Stage::with_themes("redraw = '100ms'", &[], hosts);
  stage.resize(1360.0, 2400.0);
  stage
}

#[test]
fn it_distinguishes_a_late_answer_from_an_empty_one() {
  let mut stage = stage();
  let empty = Snapshot::default()
    .with_at(mako_model::now())
    .with_tasks(Tasks::Processes(Vec::new()));
  let pending = empty.clone().with_gpus_pending(true).with_tasks_pending(true);
  stage.change_host(0, &Event::Snapshot(Box::new(pending)));
  stage.click("GPU");
  assert!(
    stage
      .label("gpu-note")
      .unwrap()
      .contains("one: waiting for its first GPU reading.")
  );
  stage.save("waiting-overview");
  stage.open(Screen::Host("one".into()));
  for id in ["gpu-empty", "tasks-empty"] {
    assert_eq!(stage.label(id).as_deref(), Some("Waiting for its first reading."));
  }
  stage.turn_theme(Mode::Dark);
  stage.save("waiting-host");
  stage.change_host(0, &Event::Snapshot(Box::new(empty)));
  assert_eq!(stage.label("gpu-empty").as_deref(), Some("This host reports no GPU."));
  assert_eq!(stage.label("tasks-empty").as_deref(), Some("Nothing to list."));
}

#[test]
fn it_follows_an_app_and_returns_focus_to_the_page_when_it_goes() {
  let mut stage = stage();
  stage.open(Screen::Host("one".into()));
  let ordered = |stage: &mut Stage| first_above(stage, "app-first", "app-second");
  assert!(ordered(&mut stage));
  for cpu in [10.0, 80.0, 20.0] {
    advance(&mut stage, 200);
    stage.change_host(0, &Event::Snapshot(Box::new(apps(Some(cpu)))));
    assert!(ordered(&mut stage));
  }
  advance(&mut stage, 400);
  assert!(!ordered(&mut stage));
  stage.press(&["r"]);
  assert!(ordered(&mut stage));
  stage.click("app-first");
  for _ in 0..80 {
    if stage.find("app-first".into()).unwrap().focused() == Some(true) {
      break;
    }
    stage.press(&["tab"]);
  }
  assert_eq!(stage.find("app-first".into()).unwrap().focused(), Some(true));
  stage.change_host(0, &Event::Snapshot(Box::new(apps(Some(90.0)))));
  advance(&mut stage, 1200);
  assert!(ordered(&mut stage));
  stage.press(&["enter"]);
  stage.change_host(0, &Event::Snapshot(Box::new(apps(None))));
  assert!(!stage.shows("app-first"));
  stage.press(&["enter", "m"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Overview);
}

#[test]
fn it_keeps_the_host_under_the_keyboard_and_forgets_a_removed_host() {
  let mut stage = stage();
  stage.click("sort-CPU");
  stage.press(&["down"]);
  for cpu in [10.0, 90.0, 10.0] {
    stage.change_host(0, &Event::Snapshot(Box::new(apps(None).with_cpu(cpu))));
    advance(&mut stage, 400);
    assert!(first_above(&mut stage, "host-one", "host-two"));
  }
  stage.press(&["enter"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host("one".into()));
  stage.press(&["m", "down"]);
  let chosen = stage.read(|mako| mako.overview.selected().unwrap().to_owned());
  let left = if chosen == "one" { "two" } else { "one" };
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.hosts.retain(|state| state.host().name() != &chosen);
      cx.notify();
    })
  });
  stage.draw();
  stage.press(&["enter"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Overview);
  stage.press(&["down", "enter"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host(left.into()));
}

#[test]
fn it_opens_the_host_that_stays_under_the_pointer() {
  let mut stage = stage();
  stage.click("sort-CPU");
  let at = stage.center("host-one".into());
  stage.pointer(at, false, false);
  stage.change_host(0, &Event::Snapshot(Box::new(apps(None).with_cpu(5.0))));
  advance(&mut stage, 1200);
  assert!(first_above(&mut stage, "host-one", "host-two"));
  stage.pointer(at, false, true);
  stage.release(at);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host("one".into()));
}
