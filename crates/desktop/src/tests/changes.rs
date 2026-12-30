use std::{fmt::Write, fs};

use pretty_assertions::assert_eq;

use super::{notes::Lab, *};

const START: &str = "# Change log of the lab\n\n<!-- mako log 1 -->\n\nAll times are in UTC.\n\n## 2026-12-27\n";

fn three(width: f32) -> Lab {
  let mut file = START.to_owned();
  file.push_str(
    "\n### In the hour before 12:00\n\n<!-- mako a1-1 2026-12-27T11:00:00Z 2026-12-27T12:00:00Z -->\n\n\
    - `+` Installed curl\n\nAnd 1 other package:\n\n- `+` Installed libcurl\n",
  );
  let mut lab = Lab::with_file(width, Some(("log.md", &file)));
  for (name, port) in [("nas", 2), ("lab", 3)] {
    let folder = lab.docs.path().join(name);
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("log.md"), &file).unwrap();
    let host = Host::new(name, &format!("127.0.0.1:{port}"), SourceType::Ssh).unwrap();
    lab.stage.monitor.add_host(host, "").unwrap();
    lab.stage.wait("a folder to accept", |stage| {
      stage
        .monitor
        .docs()
        .hosts
        .get(name)
        .is_some_and(|docs| docs.question.is_some())
    });
    lab
      .stage
      .monitor
      .answer_docs(&[name.into()], mako_docs::Answer::Use)
      .unwrap();
  }
  fs::write(
    lab.docs.path().join("lab-log.md"),
    format!("{START}\n### You wrote\n\n<!-- mako you-000001 -->\n\nNew switch.\n"),
  )
  .unwrap();
  lab.use_folder(true);
  lab.stage.press(&["t"]);
  lab.stage.wait("the lab and three hosts", |stage| {
    stage.shows("log lab you-000001") && stage.shows("log host \"lab\" a1-1")
  });
  lab
}

#[test]
fn it_asks_about_unsaved_words_before_leaving_a_host() {
  let mut lab = change_log::lab(1200.0, &change_log::sample());
  lab.stage.press(&["w"]);
  lab.stage.write("test");
  lab.stage.press(&["escape", "t"]);
  assert!(lab.stage.shows("log-ask"));
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Host("box".into()));
  lab.stage.click("log-discard");
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Changes);
}

#[test]
fn it_follows_servers_order_and_drops_removed_hosts_and_old_folders() {
  let mut lab = three(900.0);
  lab.stage.open(Screen::Servers);
  lab.stage.monitor.move_host("nas", -1).unwrap();
  lab.stage.monitor.remove_host("lab").unwrap();
  lab.use_folder(true);
  lab.stage.press(&["t"]);
  lab.stage.wait("the first two hosts", |stage| {
    stage.shows("log host \"box\" a1-1") && stage.shows("log host \"nas\" a1-1")
  });
  assert!(lab.stage.center("log host \"nas\" a1-1".into()).y < lab.stage.center("log host \"box\" a1-1".into()).y);
  assert!(!lab.stage.shows("log host \"lab\" a1-1"));
  lab.stage.open(Screen::Options);
  lab.docs = tempfile::tempdir().unwrap();
  lab.use_folder(true);
  lab.stage.press(&["t"]);
  assert!(!lab.stage.shows("log host \"box\" a1-1"));
  assert!(!lab.stage.shows("log lab you-000001"));
}

#[test]
fn it_keeps_folds_apart_and_names_every_log() {
  let mut lab = three(560.0);
  let stage = &mut lab.stage;
  assert_eq!(
    stage.label("changes").as_deref(),
    Some("Changes of all hosts and the whole lab, newest first")
  );
  assert!(
    stage
      .label("log lab you-000001")
      .unwrap()
      .starts_with("The whole lab, Your entry")
  );
  for host in ["box", "nas", "lab"] {
    assert!(
      stage
        .label(&format!("log host \"{host}\" a1-1"))
        .unwrap()
        .starts_with(&format!("{host}, "))
    );
  }
  stage.turn_theme(Mode::Dark);
  stage.save("changes-dark");
  stage.click("log fold host \"box\" a1-1");
  assert!(stage.shows("log line host \"box\" a1-1 other 0"));
  assert!(!stage.shows("log line host \"lab\" a1-1 other 0"));
  stage.turn_theme(Mode::Light);
  stage.resize(1360.0, 1500.0);
  stage.save("changes-light");
  stage.press(&["j", "enter"]);
  assert!(!stage.shows("log line host \"box\" a1-1 other 0"));
}

#[test]
fn it_loads_a_hundred_at_a_time_and_follows_an_outside_edit_while_paused() {
  let mut file = START.to_owned();
  for n in 0..210 {
    writeln!(file, "\n### You wrote\n\n<!-- mako you-{n:06} -->\n\nEntry {n}.").unwrap();
  }
  let mut lab = Lab::with_file(900.0, Some(("log.md", &file)));
  lab.stage.click("Changes");
  lab
    .stage
    .wait("first entry", |stage| stage.shows("log host \"box\" you-000000"));
  lab.stage.press(&["end"]);
  assert!(lab.stage.shows("log host \"box\" you-000099"));
  assert!(!lab.stage.shows("log host \"box\" you-000100"));
  lab.stage.click("log-older");
  lab.stage.press(&["end"]);
  assert!(lab.stage.shows("log host \"box\" you-000199"));
  let before = lab.stage.center("log host \"box\" you-000198".into());
  fs::write(lab.docs.path().join("lab-log.md"), &file).unwrap();
  lab.write_log(&file.replace("Entry 198.", "Changed."));
  lab.stage.wait("the new lab log above the reader", |stage| {
    stage
      .label("log host \"box\" you-000198")
      .is_some_and(|label| label.contains("Changed."))
      && stage.read(|mako| mako.docs.changes_loaded()) > 300
  });
  assert_eq!(lab.stage.center("log host \"box\" you-000198".into()), before);
  lab.stage.press(&["home"]);
  lab.write_log(&file.replace("Entry 0.", "New switch."));
  fs::remove_file(lab.docs.path().join("lab-log.md")).unwrap();
  lab.stage.wait("an edit outside", |stage| {
    stage
      .label("log host \"box\" you-000000")
      .is_some_and(|label| label.contains("New switch."))
  });
}

#[test]
fn it_opens_by_key_or_pointer_and_leaves_the_key_to_a_field() {
  let mut stage = Stage::with_size(560.0, 860.0, Vec::new());
  for from in [
    Screen::Overview,
    Screen::Servers,
    Screen::Alerts,
    Screen::Options,
    Screen::Help,
  ] {
    stage.open(from);
    stage.press(&["t"]);
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Changes);
    assert!(stage.shows("docs-first-use"));
  }
  stage.press(&["u", "t"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Lookup);
  stage.click("Changes");
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Changes);
}
