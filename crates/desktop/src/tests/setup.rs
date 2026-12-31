use mako_monitor::WatcherState;
use pretty_assertions::assert_eq;

use super::*;
use crate::screens::docs_folder::Pick;

fn answer(stage: &mut Stage, pick: Pick) {
  let mako = stage.mako.clone();
  stage
    .cx
    .update_window(stage.window, |_, window, cx| {
      mako.update(cx, |mako, cx| mako.take_export(pick, window, cx))
    })
    .unwrap();
  stage.draw();
}

fn options() -> Stage {
  let mut stage = Stage::with_size(1150., 3200., vec![]);
  stage.cx.allow_parking();
  let watcher = alerts::watcher(WatcherState::Watching, Some((alerts::watching(), 0)));
  stage.monitor.show_watcher(watcher.clone());
  stage.show_watcher(watcher);
  stage.open(Screen::Options);
  stage
}

fn waiting(stage: &mut Stage) {
  use mako_config::setup::{Destination, Service, Waiting};
  let mut watching = alerts::watching();
  watching.setup.outside = None;
  watching.pings = Default::default();
  let watcher = alerts::watcher(WatcherState::Watching, Some((watching, 0)));
  stage.monitor.show_watcher(watcher.clone());
  stage.show_watcher(watcher);
  let nas = mako_config::Host::new("store", "test.example", SourceType::TrueNas).unwrap();
  let agent = approvals::agent("box", false, "26.12.3", None, &[]);
  let wait = Waiting {
    approvals: vec![agent.host().id()],
    destinations: vec![mako_model::Item::new(
      alerts::id(12),
      Destination {
        name: "Office".into(),
        service: Service::Discord,
      },
    )],
    keys: vec![nas.id()],
    outside: true,
  };
  let settings = stage
    .monitor
    .update_settings(|s| {
      s.with_host(nas.clone())
        .unwrap()
        .with_host(agent.host().clone())
        .unwrap()
        .with_waiting(wait)
    })
    .unwrap();
  let mako = stage.mako.clone();
  stage.cx.update(|cx| {
    mako.update(cx, |this, cx| {
      this.settings = settings;
      this.hosts = vec![HostState::new(nas, None, Vec::new()), agent];
      cx.notify();
    })
  });
  stage.draw();
}

#[test]
fn it_asks_before_replacing_a_typed_path() {
  let folder = tempfile::tempdir().unwrap();
  let path = folder.path().join("setup.json");
  std::fs::write(&path, b"old").unwrap();
  let mut stage = options();
  stage.click("setup-export");
  answer(&mut stage, Pick::NoWindow);
  assert!(stage.is_typing());
  let field = stage.read(|mako| mako.options.setup.typed.clone());
  stage
    .cx
    .update_window(stage.window, |_, window, cx| {
      field.update(cx, |field, cx| field.set_value(path.display().to_string(), window, cx))
    })
    .unwrap();
  stage.press(&["enter"]);
  stage.wait("overwrite question", |stage| {
    stage.label("setup-answer").is_some_and(|text| text.contains("already"))
  });
  assert_eq!(std::fs::read(&path).unwrap(), b"old");
  stage.click("setup-save");
  stage.wait("saved", |stage| {
    stage
      .label("setup-answer")
      .is_some_and(|text| text.starts_with("Saved:"))
  });
  assert!(mako_config::setup::Export::read(&path).is_ok());
}

#[test]
fn it_disables_export_until_the_watcher_returns() {
  let mut stage = options();
  stage.show_watcher(alerts::watcher(WatcherState::Stopped, None));
  stage.click("setup-export");
  assert_eq!(
    stage.label("setup-answer").as_deref(),
    Some("The watcher stopped by a fault")
  );
  stage.show_watcher(alerts::watcher(WatcherState::Watching, Some((alerts::watching(), 0))));
  stage.click("setup-export");
  assert_eq!(
    stage.label("setup-answer").as_deref(),
    Some("Waiting for the file window…")
  );
}

#[test]
fn it_folds_two_hundred_keys_after_eight() {
  let mut stage = options();
  let settings = stage
    .monitor
    .update_settings(|mut s| {
      let mut wait = mako_config::setup::Waiting::default();
      for n in 0..200 {
        let host = mako_config::Host::new(&format!("host-{n}"), "test.example", SourceType::TrueNas).unwrap();
        wait.keys.push(host.id());
        s = s.with_host(host).unwrap();
      }
      s.with_waiting(wait)
    })
    .unwrap();
  let mako = stage.mako.clone();
  stage.cx.update(|cx| {
    mako.update(cx, |this, cx| {
      this.settings = settings;
      cx.notify();
    })
  });
  stage.draw();
  assert_eq!(stage.label("needed-title").as_deref(), Some("200 things need you"));
  assert!(stage.shows("needed-open-7"));
  assert!(!stage.shows("needed-open-8"));
  stage.click("needed-more");
  assert!(stage.shows("needed-open-199"));
}

#[test]
fn it_keeps_the_answer_until_close_and_says_when_the_folder_is_gone() {
  let mut stage = options();
  let folder = tempfile::tempdir().unwrap();
  stage.click("setup-export");
  answer(&mut stage, Pick::Folder(folder.path().join("gone/setup.json")));
  stage.wait("failed", |stage| {
    stage
      .label("setup-answer")
      .is_some_and(|text| text.starts_with("Not saved:"))
  });
  stage.open(Screen::Servers);
  stage.open(Screen::Options);
  assert_eq!(
    stage.label("setup-answer").as_deref(),
    Some("Not saved: the place is gone")
  );
  stage.save("setup-failed");
  stage.click("setup-close");
  assert!(!stage.shows("setup-answer"));
}

#[test]
fn it_leaves_the_line_when_settings_cannot_be_saved() {
  let mut stage = options();
  waiting(&mut stage);
  let path = stage.folder.path().join("config.toml");
  std::fs::remove_file(&path).unwrap();
  std::fs::create_dir(path).unwrap();
  stage.click("needed-skip-2");
  stage.wait("not saved", |stage| {
    stage.read(|m| m.error.as_ref().is_some_and(|e| e.contains("The line stays")))
  });
  assert!(stage.shows("needed-skip-2"));
}

#[test]
fn it_opens_each_place_that_an_import_needs() {
  for n in 0..4 {
    let mut stage = options();
    waiting(&mut stage);
    assert_eq!(
      stage.label("needed-title").as_deref(),
      Some("2 things need you, and 2 can wait")
    );
    if n == 0 {
      stage.save("setup-needed");
    }
    stage.click(format!("needed-open-{n}"));
    match n {
      0 => assert!(stage.shows("save-host")),
      1 => assert!(stage.shows("destination-form-secret")),
      2 => assert!(stage.shows("alert-form") && !stage.shows("destination-form-secret")),
      _ => assert!(stage.details("servers", "box").is_some()),
    }
  }
}

#[test]
fn it_opens_nothing_for_a_host_that_went() {
  let mut stage = options();
  waiting(&mut stage);
  stage.monitor.update_settings(|s| s.without_host("store")).unwrap();
  stage.click("needed-open-0");
  assert_eq!(stage.read(|m| m.screen.clone()), Screen::Options);
}

#[test]
fn it_opens_the_answer_once_and_keeps_the_notices_until_dismissal() {
  let folder = tempfile::tempdir().unwrap();
  let copy = folder.path().join("part".repeat(40)).join("before-import.json");
  std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
  std::fs::write(&copy, b"{}").unwrap();
  let monitor = Monitor::open_with(
    Some(folder.path().join("config.toml")),
    Some(folder.path().join("history.db")),
    Arc::new(Shelf::default()),
  )
  .unwrap();
  monitor
    .show_result(mako_monitor::Outcome {
      at: mako_model::now(),
      copy: copy.clone(),
      keys: vec![mako_monitor::LeftKey {
        name: "Mako on lab".into(),
        address: "test.example".into(),
      }],
      lost: vec!["TrueNAS keys".into()],
      ..Default::default()
    })
    .unwrap();
  drop(monitor);
  let open = |folder| Stage::with_folder(folder, size(px(1150.), px(3600.)), vec![], Updates::off());
  let mut stage = open(folder);
  assert_eq!(stage.read(|m| m.screen.clone()), Screen::Options);
  assert!(stage.monitor.import_result().unwrap().unwrap().seen);
  let details = stage.label("import-details").unwrap();
  assert!(details.contains("before-import.json") && details.contains("TrueNAS keys") && !details.contains("partpart"));
  stage.save("setup-result");
  std::fs::remove_file(copy).unwrap();
  let folder = std::mem::replace(&mut stage.folder, tempfile::tempdir().unwrap());
  drop(stage);
  let mut stage = open(folder);
  assert_eq!(stage.read(|m| m.screen.clone()), Screen::Overview);
  assert_eq!(stage.read(|m| m.servers.key_notices.keys().len()), 1);
  stage.open(Screen::Options);
  assert!(stage.label("import-details").unwrap().contains("no longer"));
  assert!(!stage.shows("import-folder"));
  stage.click("import-dismiss");
  assert!(stage.monitor.import_result().unwrap().is_none());
  assert!(!stage.shows("import-result"));
}

#[test]
fn it_shows_a_failure_or_a_key_left_in_the_keyring() {
  for failed in [false, true] {
    let mut stage = options();
    stage
      .monitor
      .show_result(mako_monitor::Outcome {
        failure: failed.then(|| "the watcher did not stop".into()),
        left: vec!["lab".into()],
        ..Default::default()
      })
      .unwrap();
    let mako = stage.mako.clone();
    stage
      .cx
      .update_window(stage.window, |_, window, cx| {
        mako.update(cx, |m, cx| m.show_import_result(window, cx))
      })
      .unwrap();
    stage.draw();
    let title = stage.label("import-result").unwrap();
    assert!(title.contains(if failed {
      "Not imported: the watcher did not stop"
    } else {
      "old keys are still in the keyring"
    }));
    assert!(
      stage
        .label("import-details")
        .unwrap()
        .contains(if failed { "Nothing changed" } else { "Mako, lab" })
    );
    let path = stage.folder.path().join("import/note.json");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(path).unwrap();
    stage.click("import-dismiss");
    assert!(stage.shows("import-result"));
    assert!(stage.read(|m| {
      m.error
        .as_ref()
        .is_some_and(|e| e.contains("could not put the result away"))
    }));
  }
}

#[test]
fn it_skips_optional_lines_and_follows_the_rest_while_paused() {
  let mut stage = options();
  waiting(&mut stage);
  stage.click("needed-skip-3");
  stage.wait("approval", |stage| !stage.shows("needed-open-3"));
  stage.click("needed-skip-2");
  stage.wait("outside", |stage| !stage.shows("needed-open-2"));
  stage.show_watcher(alerts::watcher(WatcherState::Stopped, None));
  assert!(stage.label("needed-title").unwrap().contains("cannot tell"));
  stage
    .monitor
    .update_settings(|s| s.with_waiting(Default::default()))
    .unwrap();
  let mako = stage.mako.clone();
  stage.cx.update(|cx| mako.update(cx, |this, cx| this.follow_agents(cx)));
  stage.draw();
  assert!(!stage.shows("needed-title"));
}

#[test]
fn it_warns_before_the_window_and_leaves_nothing_after_cancel() {
  let mut stage = options();
  assert!(
    stage
      .label("setup-warning")
      .unwrap()
      .contains("addresses of your hosts")
  );
  stage.click("setup-export");
  assert!(stage.shows("setup-answer"));
  answer(&mut stage, Pick::Cancelled);
  assert!(!stage.shows("setup-answer"));
}
