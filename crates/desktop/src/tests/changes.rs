use std::{fmt::Write, fs};

use mako_docs::Problem;
use mako_model::{Entry, EntryKind, Inventory, Line, Look, Part, Sign, Update, UpdateOrders, UpdateState};
use mako_monitor::Fetched;
use mako_sources::agent_stand_in::StandIn;
use pretty_assertions::assert_eq;

use super::{
  docs::{greeting, made, offline},
  notes::Lab,
  *,
};
use crate::screens::{docs::LogPlace, docs_folder::Pick};

/// How often Mako looks at the logs again.
const EVERY: Duration = Duration::from_secs(2);
const SAVE: &str = if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" };
const START: &str = "# Change log of the lab\n\n<!-- mako log 1 -->\n\nAll times are in UTC.\n\n## 2026-12-27\n";

fn connected() -> Event {
  Event::Connected("agent".into())
}

fn draft(stage: &mut Stage) -> String {
  let field = stage.read(|mako| mako.docs.entry_on(LogPlace::Changes)).unwrap();
  stage.cx.update(|cx| field.read(cx).value().to_string())
}

fn hosts(stage: &mut Stage, states: Vec<HostState>) {
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.hosts = states;
      cx.notify();
    })
  });
  stage.draw();
}

fn look() -> Event {
  Event::Look(Ok(Box::new(Look::new(mako_model::now(), Inventory::default()))))
}

/// Has Mako look at the logs again as soon as it may, and checks that it does not look before.
fn look_again(stage: &mut Stage) {
  let asked = |stage: &mut Stage| stage.read(|mako| mako.docs.changes_asked()).unwrap();
  let poll = |stage: &mut Stage| {
    let mako = stage.mako.clone();
    stage.cx.update(|cx| mako.update(cx, |mako, cx| mako.follow_log(cx)));
  };
  poll(stage);
  stage.wait("the look did not end", |stage| !asked(stage).1);
  let last = asked(stage);
  let clock = stage.cx.background_executor.clone();
  clock.advance_clock((last.0 + EVERY - Duration::from_millis(1)).duration_since(clock.now()));
  poll(stage);
  assert_eq!(asked(stage), last, "it looked too early");
  clock.advance_clock(Duration::from_millis(1));
  poll(stage);
  assert_eq!(asked(stage).0, last.0 + EVERY, "it did not look");
}

fn ready(stage: &mut Stage) {
  hosts(
    stage,
    ["box", "nas", "lab"]
      .map(|name| made(name, SourceType::Ssh, &[connected(), look()]))
      .into(),
  );
}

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
fn it_adds_to_the_lab_or_a_host_and_reveals_a_hidden_entry() {
  let mut lab = three(560.0);
  let stage = &mut lab.stage;
  stage.resize(560.0, 2200.0);
  stage.press(&["w"]);
  assert_eq!(stage.label("changes-about").unwrap(), "About: The whole lab");
  stage.write("New switch tgw");
  stage.press(&[SAVE]);
  stage.wait("saved for the lab", |stage| {
    stage.label("log-said").as_deref() == Some("Entry saved for the whole lab.")
  });
  assert!(
    fs::read_to_string(lab.docs.path().join("lab-log.md"))
      .unwrap()
      .contains("New switch tgw")
  );
  stage.press(&["home"]);
  stage.click("changes-host");
  stage.click("changes-choice-2");
  stage.click("log-add");
  assert_eq!(stage.label("changes-about").unwrap(), "About: box");
  stage.write("New fan");
  stage.click("changes-about");
  stage.save("changes-about");
  stage.click("changes-choice-2");
  assert_eq!(stage.label("changes-about").unwrap(), "About: nas");
  assert_eq!(draft(stage), "New fan");
  stage.turn_theme(Mode::Dark);
  stage.save("changes-adding");
  stage.click("log-save");
  stage.wait("saved but hidden", |stage| stage.shows("changes-show"));
  assert_eq!(
    stage.label("log-said").unwrap(),
    "Entry saved for nas. The filters hide it."
  );
  stage.click("changes-show");
  assert_eq!(stage.label("changes-host").unwrap(), "Show changes: All hosts");
  assert!(
    fs::read_to_string(lab.docs.path().join("nas/log.md"))
      .unwrap()
      .contains("New fan")
  );
}

#[test]
fn it_answers_a_question_on_servers_from_the_list_of_missing_logs() {
  let mut lab = three(900.0);
  let path = lab.docs.path().join("unknown");
  fs::create_dir(&path).unwrap();
  fs::write(path.join("log.md"), START).unwrap();
  let host = Host::new("unknown", "127.0.0.1:4", SourceType::Ssh).unwrap();
  lab.stage.monitor.add_host(host, "").unwrap();
  lab.use_folder(true);
  lab.stage.wait("the list of hosts", |stage| stage.shows("changes-less"));
  lab.stage.click("changes-less");
  lab
    .stage
    .wait("the question", |stage| stage.shows("changes-servers-unknown"));
  lab.stage.click("changes-servers-unknown");
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Servers);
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
fn it_comments_on_equal_ids_without_mixing_hosts() {
  let mut lab = three(900.0);
  let stage = &mut lab.stage;
  stage.resize(900.0, 2600.0);
  stage.press(&["c"]);
  assert!(!stage.shows("log-save"));
  stage.click("log host \"box\" a1-1");
  stage.press(&["c"]);
  stage.write("New fan");
  stage.save("changes-comment");
  stage.press(&[SAVE]);
  stage.wait("comment on box", |stage| stage.shows("log edit host \"box\" a1-1"));
  assert_eq!(stage.label("log-said").unwrap(), "Comment saved on box.");
  stage.click("log comment host \"nas\" a1-1");
  stage.write("New disk");
  stage.press(&[SAVE]);
  stage.wait("comment on nas", |stage| stage.shows("log edit host \"nas\" a1-1"));
  let file = |name: &str| fs::read_to_string(lab.docs.path().join(name).join("log.md")).unwrap();
  assert!(file("box").contains("New fan") && !file("box").contains("New disk"));
  assert!(file("nas").contains("New disk") && !file("nas").contains("New fan"));
  stage.click("log edit host \"nas\" a1-1");
  stage.write("A ");
  stage.press(&[SAVE]);
  stage.wait("edited", |stage| {
    !stage.shows("log-save") && file("nas").contains("A New disk")
  });
  stage.click("log delete host \"nas\" a1-1");
  stage.wait("deleted", |stage| stage.shows("log-undo"));
  assert_eq!(stage.label("log-deleted").unwrap(), "Your comment on nas was deleted.");
  stage.click("log-undo");
  stage.wait("restored", |stage| {
    !stage.shows("log-undo") && file("nas").contains("A New disk")
  });
  stage.open(Screen::Host("box".into()));
  stage.press(&["3"]);
  stage.wait("same comment", |stage| stage.shows("log edit a1-1"));
  stage.click("log edit a1-1");
  stage.write("Quiet ");
  stage.press(&[SAVE]);
  stage.wait("saved on the host", |stage| {
    !stage.shows("log-save") && file("box").contains("Quiet New fan")
  });
  stage.press(&["t"]);
  stage.wait("back on Changes", |stage| stage.shows("log edit host \"box\" a1-1"));
  stage.click("log edit host \"box\" a1-1");
  assert_eq!(draft(stage), "Quiet New fan");
  stage.write("Still ");
  let path = lab.docs.path().join("box/log.md");
  fs::write(&path, file("box").replace("Quiet New fan", "Theirs")).unwrap();
  stage.press(&[SAVE]);
  stage.wait("conflict", |stage| stage.shows("log-mine"));
  stage.click("log-mine");
  stage.wait("kept mine", |stage| {
    !stage.shows("log-save") && file("box").contains("Still Quiet New fan")
  });
  assert!(
    fs::read_dir(path.parent().unwrap()).unwrap().flatten().any(|file| file
      .file_name()
      .to_string_lossy()
      .starts_with("log (not kept")
      && fs::read_to_string(file.path()).unwrap().contains("Theirs"))
  );
  stage.click("log edit host \"box\" a1-1");
  stage.write("Again ");
  fs::write(&path, file("lab")).unwrap();
  stage.press(&[SAVE]);
  stage.wait("deleted", |stage| stage.shows("log-write-again"));
  assert_eq!(draft(stage), "Again Still Quiet New fan");
}

#[test]
fn it_deletes_and_restores_the_right_entry_after_the_filter_changes() {
  let mut lab = three(560.0);
  let root = lab.docs.path();
  let before = fs::read_to_string(root.join("lab-log.md")).unwrap();
  fs::write(root.join("box/log.md"), &before).unwrap();
  let stage = &mut lab.stage;
  stage.resize(560.0, 2200.0);
  for (source, file, name, other) in [
    ("host \"box\"", "box/log.md", "box", "lab-log.md"),
    ("lab", "lab-log.md", "the whole lab", "box/log.md"),
  ] {
    let delete = format!("log delete {source} you-000001");
    stage.wait("the entry", |stage| stage.find(delete.clone()).is_some());
    stage.click(SharedString::from(delete));
    stage.wait("undo", |stage| stage.shows("log-undo"));
    assert_eq!(
      stage.label("log-deleted").unwrap(),
      format!("Your entry for {name} was deleted.")
    );
    assert!(!fs::read_to_string(root.join(file)).unwrap().contains("New switch."));
    assert_eq!(fs::read_to_string(root.join(other)).unwrap(), before);
    stage.click("changes-host");
    stage.click("changes-choice-3");
    stage.save(&format!("changes-undo-{}", if name == "box" { "box" } else { "lab" }));
    stage.click("log-undo");
    stage.wait("restored", |stage| !stage.shows("log-undo"));
    assert_eq!(fs::read_to_string(root.join(file)).unwrap(), before);
    stage.click("changes-reset");
    stage.turn_theme(Mode::Dark);
  }
  stage.click("log delete lab you-000001");
  stage.wait("another undo", |stage| stage.shows("log-undo"));
  stage.press(&["s", "t"]);
  assert!(!stage.shows("log-undo"));
}

#[test]
fn it_does_not_delete_or_restore_over_outside_changes() {
  let mut lab = three(900.0);
  let path = lab.docs.path().join("lab-log.md");
  let before = fs::read_to_string(&path).unwrap();
  let other = before.replace("New switch.", "Old switch.");
  let stage = &mut lab.stage;
  fs::write(&path, &other).unwrap();
  stage.click("log delete lab you-000001");
  stage.wait("theirs", |stage| {
    stage
      .label("log-said")
      .is_some_and(|text| text.starts_with("Your entry for the whole lab changed outside"))
  });
  assert_eq!(fs::read_to_string(&path).unwrap(), other);
  stage.wait("read the outside change", |stage| {
    stage
      .label("log lab you-000001")
      .is_some_and(|line| line.ends_with("Old switch."))
  });
  stage.click("log delete lab you-000001");
  stage.wait("delete", |stage| stage.shows("log-undo"));
  fs::write(&path, &before).unwrap();
  stage.click("log-undo");
  stage.wait("somebody wrote", |stage| {
    stage
      .label("log-said")
      .is_some_and(|text| text.starts_with("Somebody wrote another entry for the whole lab"))
  });
  assert_eq!(fs::read_to_string(path).unwrap(), before);
}

#[test]
fn it_edits_and_moves_a_lab_entry_and_keeps_both_versions_on_conflict() {
  let mut lab = three(900.0);
  let path = lab.docs.path().join("lab-log.md");
  let stage = &mut lab.stage;
  stage.resize(900.0, 2200.0);
  stage.click("log edit lab you-000001");
  stage.write("Mine. ");
  let file = fs::read_to_string(&path).unwrap();
  fs::write(&path, file.replace("New switch.", "Their switch.")).unwrap();
  stage.press(&[SAVE]);
  stage.wait("a conflict", |stage| stage.shows("log-ask"));
  assert!(stage.label("log-ask").unwrap().contains("lab-log (not kept"));
  stage.click("log-mine");
  stage.wait("saved", |stage| !stage.shows("log-save"));
  assert!(fs::read_to_string(&path).unwrap().contains("Mine. New switch."));
  assert!(fs::read_dir(lab.docs.path()).unwrap().flatten().any(|file| {
    file.file_name().to_string_lossy().starts_with("lab-log (not kept")
      && fs::read_to_string(file.path()).unwrap().contains("Their switch.")
  }));
  stage.click("log edit lab you-000001");
  stage.press(&["tab", if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }]);
  stage.write("1 Jan 2020");
  stage.press(&[SAVE]);
  stage.wait("moved", |stage| !stage.shows("log-save"));
  assert!(fs::read_to_string(path).unwrap().contains("## 2020-01-01"));
}

#[test]
fn it_edits_the_same_host_file_and_keeps_a_draft_after_an_outside_delete() {
  let mut lab = three(900.0);
  lab.write_log(&format!(
    "{START}\n### You wrote\n\n<!-- mako you-000001 -->\n\nHost entry.\n"
  ));
  let stage = &mut lab.stage;
  stage.resize(900.0, 2300.0);
  stage.wait("outside entry", |stage| stage.shows("log edit host \"box\" you-000001"));
  stage.click("log edit host \"box\" you-000001");
  stage.write("Mine. ");
  let file = lab.docs.path().join("box/log.md");
  fs::write(&file, START).unwrap();
  stage.wait("outside delete", |stage| !stage.shows("log host \"box\" you-000001"));
  assert!(stage.shows("log-save"));
  stage.press(&[SAVE]);
  stage.wait("deleted", |stage| stage.shows("log-write-again"));
  assert_eq!(draft(stage), "Mine. Host entry.");
  stage.click("log-write-again");
  stage.wait("back", |stage| !stage.shows("log-save"));
  assert!(fs::read_to_string(file).unwrap().contains("Mine. Host entry."));
}

#[test]
fn it_filters_by_host_and_kind_alone_and_together() {
  let mut lab = three(560.0);
  let stage = &mut lab.stage;
  let count = |stage: &mut Stage| stage.label("changes-count").unwrap();
  assert!(count(stage).starts_with("4 entries on 3 hosts"));
  stage.click("changes-host");
  stage.save("changes-hosts");
  assert_eq!(stage.label("changes-choice-1").as_deref(), Some("The whole lab"));
  assert_eq!(stage.label("changes-choice-4").as_deref(), Some("lab"));
  stage.click("changes-choice-1");
  assert_eq!(count(stage), "1 entry for the whole lab, from the whole of every log.");
  assert!(stage.shows("log lab you-000001"));
  assert!(!stage.shows("log host \"lab\" a1-1"));
  stage.click("changes-reset");
  stage.click("log-Software");
  assert_eq!(
    count(stage),
    "6 changes in 3 entries on 3 hosts, from the whole of every log."
  );
  stage.click("changes-host");
  stage.press(&["end", "enter"]);
  assert_eq!(
    count(stage),
    "2 changes in 1 entry on lab, from the whole of every log."
  );
  stage.turn_theme(Mode::Dark);
  stage.save("changes-filters");
  stage.click("log-Ports");
  assert_eq!(
    count(stage),
    "Nothing about ports in the log of lab. Mako looked in every log, back to its start."
  );
  stage.press(&["g"]);
  stage.write("27 Dec 2026");
  assert!(count(stage).ends_with("Nothing to go to: no entry fits what you chose."));
  stage.click("changes-reset");
  assert!(stage.shows("log lab you-000001"));
}

#[test]
fn it_follows_a_visited_host_through_a_rename_and_returns_on_removal() {
  let mut lab = three(900.0);
  lab.stage.click("visit host \"nas\" a1-1");
  lab.stage.wait("host", |stage| stage.shows("log a1-1"));
  lab.stage.press(&["d"]);
  let renamed = Host::new("store", "127.0.0.1:2", SourceType::Ssh).unwrap();
  lab.stage.monitor.edit_host("nas", renamed, "").unwrap();
  lab.use_folder(true);
  lab.stage.wait("rename", |stage| {
    stage.read(|mako| mako.screen.clone()) == Screen::Host("store".into())
  });
  assert_eq!(lab.stage.label("back").as_deref(), Some("Back to Changes"));
  lab.stage.monitor.remove_host("store").unwrap();
  lab.use_folder(true);
  lab.stage.wait("back", |stage| stage.shows("changes"));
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
fn it_goes_to_a_day_before_or_between_entries_and_ignores_bad_dates() {
  let mut file = START.to_owned();
  for n in 0..110 {
    writeln!(file, "\n### You wrote\n\n<!-- mako you-{n:06} -->\n\nEntry {n}.").unwrap();
  }
  file.push_str("\n## 2026-12-22\n\n### You wrote\n\n<!-- mako you-000200 -->\n\nFirst.\n");
  let mut lab = Lab::with_file(560.0, Some(("log.md", &file)));
  let stage = &mut lab.stage;
  stage.press(&["t"]);
  stage.wait("first entries", |stage| stage.shows("log host \"box\" you-000000"));
  stage.press(&["g"]);
  stage.write("not a date");
  assert!(!stage.shows("log host \"box\" you-000200"));
  for (date, prefix) in [
    ("24 Dec 2026", "Nothing on 24 Dec"),
    ("2020-01-01", "No log goes back to 1 Jan 2020"),
  ] {
    stage.press(&["ctrl-a"]);
    stage.write(date);
    assert!(stage.shows("log host \"box\" you-000200"));
    assert!(stage.label("changes-gap").unwrap().starts_with(prefix));
  }
  stage.save("changes-day");
}

#[test]
fn it_keeps_a_comment_when_its_entry_disappears_and_checks_each_hosts_access() {
  let mut lab = three(900.0);
  let stage = &mut lab.stage;
  stage.resize(900.0, 2600.0);
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.docs_folder.now.hosts.entry("nas".into()).or_default().problem = Some(Problem::ReadOnly);
      cx.notify();
    })
  });
  stage.draw();
  assert!(stage.shows("log blocked host \"nas\" a1-1"));
  stage.click("log comment host \"nas\" a1-1");
  assert!(!stage.shows("log-save"));
  stage.click("log comment host \"box\" a1-1");
  stage.write("Keep this");
  let path = lab.docs.path().join("box/log.md");
  fs::write(&path, START).unwrap();
  stage.press(&[SAVE]);
  stage.wait("kept under its day", |stage| stage.shows("log host \"box\" lost a1-1"));
  assert!(fs::read_to_string(path).unwrap().contains("Keep this"));
}

#[test]
fn it_keeps_a_draft_through_a_rename_removal_and_a_missing_folder() {
  let mut lab = three(900.0);
  lab.stage.click("changes-host");
  lab.stage.click("changes-choice-3");
  lab.stage.press(&["w"]);
  lab.stage.write("My draft");
  let renamed = Host::new("store", "127.0.0.1:2", SourceType::Ssh).unwrap();
  lab.stage.monitor.edit_host("nas", renamed, "").unwrap();
  lab.use_folder(true);
  lab.stage.wait("rename", |stage| {
    stage.label("changes-about").as_deref() == Some("About: store")
  });
  lab.stage.monitor.remove_host("store").unwrap();
  lab.use_folder(true);
  lab.stage.wait("removal", |stage| {
    stage.label("changes-about").as_deref() == Some("About: Pick what it is about")
  });
  lab.stage.press(&[SAVE]);
  assert_eq!(draft(&mut lab.stage), "My draft");
  lab.stage.click("changes-about");
  lab.stage.click("changes-choice-0");
  let away = lab.docs.path().with_extension("away");
  fs::rename(lab.docs.path(), &away).unwrap();
  lab.stage.wait("a way to copy", |stage| stage.shows("log-copy"));
  fs::rename(away, lab.docs.path()).unwrap();
  assert_eq!(draft(&mut lab.stage), "My draft");
  lab.stage.press(&["escape", "s"]);
  assert!(lab.stage.shows("log-ask"));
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
fn it_keeps_the_lab_when_twenty_logs_fail_and_when_no_hosts_remain() {
  let mut lab = three(560.0);
  lab.stage.open(Screen::Servers);
  for port in 4..=20 {
    let name = format!("extra-{port}");
    fs::create_dir(lab.docs.path().join(&name)).unwrap();
    fs::write(lab.docs.path().join(&name).join("log.md"), START).unwrap();
    let host = Host::new(&name, &format!("127.0.0.1:{port}"), SourceType::Ssh).unwrap();
    lab.stage.monitor.add_host(host, "").unwrap();
  }
  for host in ["box", "lab", "nas"] {
    let file = lab.docs.path().join(host).join("log.md");
    fs::remove_file(&file).unwrap();
    fs::create_dir(file).unwrap();
  }
  lab.use_folder(true);
  lab.stage.resize(560.0, 400.0);
  lab.stage.press(&["t"]);
  lab.stage.wait("twenty failed logs", |stage| {
    stage
      .label("changes-less")
      .is_some_and(|line| line.starts_with("20 of 20"))
  });
  for _ in 0..8 {
    if lab.stage.center("changes-less".into()).y < gpui_kit::px(390.0) {
      break;
    }
    lab.stage.press(&["pagedown"]);
  }
  lab.stage.click("changes-less");
  assert!(
    lab
      .stage
      .label("changes-why-box")
      .unwrap()
      .contains("Mako cannot read its log")
  );
  lab.stage.press(&["end"]);
  assert!(lab.stage.shows("log lab you-000001"));
  lab.stage.save("changes-many-errors");
  lab.stage.open(Screen::Servers);
  for host in lab.stage.monitor.settings().hosts() {
    lab.stage.monitor.remove_host(host.name()).unwrap();
  }
  lab.use_folder(true);
  lab.stage.resize(560.0, 1200.0);
  lab.stage.press(&["t"]);
  lab.stage.wait("lab alone", |stage| stage.shows("log lab you-000001"));
  let empty = lab.stage.label("changes-empty").unwrap();
  assert!(empty.starts_with("No hosts yet. Add the computers"), "{empty}");
}

#[test]
fn it_keeps_two_hosts_new_entries_back_while_folds_work_and_a_comment_changes() {
  let mut lab = three(900.0);
  let stage = &mut lab.stage;
  assert!(!stage.shows("log-news"));
  for host in ["box", "nas"] {
    let path = lab.docs.path().join(host).join("log.md");
    let file = fs::read_to_string(&path).unwrap();
    let second = file.replace("a1-1", "a1-2").replace("12:00:00Z", "12:01:00Z");
    fs::write(
      path,
      format!(
        "{second}\n{}\n> Comment: New comment.\n",
        file.strip_prefix(START).unwrap()
      ),
    )
    .unwrap();
  }
  stage.wait("news of both hosts", |stage| stage.shows("log-news"));
  assert_eq!(
    stage.label("log-news").as_deref(),
    Some("2 new entries on 2 hosts. Show them")
  );
  assert!(!stage.shows("log host \"box\" a1-2"));
  stage.click("log fold host \"box\" a1-1");
  assert!(stage.shows("log line host \"box\" a1-1 other 0"));
  stage.turn_theme(Mode::Dark);
  stage.save("changes-news");
  stage.click("log-news");
  assert!(!stage.shows("log-news"));
  assert!(stage.shows("log host \"box\" a1-2") && stage.shows("log host \"nas\" a1-2"));
}

#[test]
fn it_links_to_a_host_and_returns_to_the_same_search() {
  let mut lab = three(560.0);
  let stage = &mut lab.stage;
  stage.resize(560.0, 2200.0);
  assert!(!stage.shows("visit lab you-000001"));
  stage.press(&["/"]);
  stage.write("libcurl");
  stage.wait("search", |stage| stage.shows("log line host \"box\" a1-1 other 0"));
  stage.click("visit host \"box\" a1-1");
  stage.wait("host", |stage| stage.shows("log a1-1"));
  assert_eq!(stage.label("back").as_deref(), Some("Back to Changes"));
  stage.save("changes-visit");
  stage.press(&["c"]);
  stage.write("Keep me");
  stage.click("back");
  assert!(stage.shows("log-ask"));
  stage.click("log-discard");
  stage.wait("same search", |stage| stage.shows("log line host \"box\" a1-1 other 0"));
  assert!(!stage.shows("log lab you-000001"));
  stage.turn_theme(Mode::Dark);
  stage.save("changes-return");
  stage.open(Screen::Host("box".into()));
  stage.wait("remembered", |stage| stage.shows("log a1-1"));
  assert_eq!(stage.label("back").as_deref(), Some("Back to the overview"));
}

#[test]
fn it_links_to_a_late_entry_and_says_when_it_is_gone() {
  let mut file = START.to_owned();
  for n in 0..210 {
    writeln!(file, "\n### You wrote\n\n<!-- mako you-{n:06} -->\n\nEntry {n}.").unwrap();
  }
  let mut lab = Lab::with_file(900.0, Some(("log.md", &file)));
  let stage = &mut lab.stage;
  stage.press(&["t"]);
  stage.wait("first entry", |stage| stage.shows("log host \"box\" you-000000"));
  stage.press(&["/"]);
  stage.write("Entry 209.");
  stage.wait("deep match", |stage| stage.shows("visit host \"box\" you-000209"));
  stage.click("visit host \"box\" you-000209");
  stage.wait("deep link", |stage| stage.shows("log you-000209"));
  assert_eq!(
    stage.read(|mako| mako.docs.current_change()).as_deref(),
    Some("you-000209")
  );
  stage.press(&["t"]);
  stage.wait("back", |stage| stage.shows("visit host \"box\" you-000209"));
  fs::write(lab.docs.path().join("box/log.md"), START).unwrap();
  stage.click("visit host \"box\" you-000209");
  stage.wait("gone", |stage| stage.shows("log-gone"));
}

#[test]
fn it_links_to_typed_words_after_their_number_changes() {
  let file = format!("{START}\nMy words.\n");
  let mut lab = Lab::with_file(900.0, Some(("log.md", &file)));
  let stage = &mut lab.stage;
  stage.press(&["t"]);
  stage.wait("typed", |stage| stage.shows("visit host \"box\" typed 1"));
  fs::write(
    lab.docs.path().join("box/log.md"),
    file.replace("## 2026-12-27", "## 2026-12-28\n\nOther words.\n\n## 2026-12-27"),
  )
  .unwrap();
  stage.click("visit host \"box\" typed 1");
  stage.wait("same words", |stage| stage.shows("log typed 2"));
  assert_eq!(
    stage.read(|mako| mako.docs.current_change()).as_deref(),
    Some("typed 2")
  );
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
  look_again(&mut lab.stage);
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
  look_again(&mut lab.stage);
  lab.stage.wait("an edit outside", |stage| {
    stage
      .label("log host \"box\" you-000000")
      .is_some_and(|label| label.contains("New switch."))
  });
}

#[test]
fn it_names_broken_logs_and_reads_them_again_after_a_fix() {
  let mut lab = three(560.0);
  let root = lab.docs.path();
  let good = fs::read(root.join("box/log.md")).unwrap();
  fs::write(root.join("box/log.md"), [0xff]).unwrap();
  fs::write(root.join("nas/log.md"), START.replace("log 1", "log 2")).unwrap();
  fs::write(root.join("lab-log.md"), [0xff]).unwrap();
  let stage = &mut lab.stage;
  stage.wait("two hosts and the lab", |stage| {
    stage.shows("changes-warning") && stage.shows("changes-less")
  });
  assert!(
    stage
      .label("changes-warning")
      .unwrap()
      .contains("lab-log.md is not text")
  );
  ready(stage);
  assert_eq!(
    stage.label("changes-less").unwrap(),
    "2 of 3 hosts give less than a full log. Show why"
  );
  stage.click("changes-less");
  assert!(stage.label("changes-why-box").unwrap().contains("not text"));
  assert!(stage.label("changes-why-nas").unwrap().contains("newer Mako"));
  assert!(stage.shows("log host \"lab\" a1-1"));
  stage.save("changes-errors");
  stage.turn_theme(Mode::Dark);
  stage.save("changes-errors-dark");
  for file in ["box/log.md", "nas/log.md", "lab-log.md"] {
    fs::write(root.join(file), &good).unwrap();
  }
  stage.wait("all logs back", |stage| {
    !stage.shows("changes-warning") && stage.shows("log host \"box\" a1-1")
  });
  ready(stage);
  assert!(!stage.shows("changes-less"));
}

#[test]
fn it_keeps_the_host_list_in_the_smallest_window_at_each_text_size() {
  let mut lab = three(560.0);
  let stage = &mut lab.stage;
  for scale in [0.85, 1.0, 1.5] {
    stage.resize(560.0, 400.0);
    stage.scale_text(scale);
    for _ in 0..80 {
      if stage.find("changes-host".into()).unwrap().focused() == Some(true) {
        break;
      }
      stage.press(&["tab"]);
    }
    stage.press(&["down"]);
    let list = stage.area("changes-hosts");
    assert!(
      list.left() >= px(8.0) && list.right() <= px(552.0) && list.top() >= px(8.0) && list.bottom() <= px(392.0),
      "{scale}: {list:?}"
    );
    stage.save(&format!("changes-hosts-small-{scale}"));
    stage.press(&["escape"]);
    assert!(!stage.shows("changes-hosts"));
    assert_eq!(stage.find("changes-host".into()).unwrap().focused(), Some(true));
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Changes);
  }
}

#[test]
fn it_narrows_a_long_host_list_by_name_and_follows_a_rename() {
  let mut lab = three(560.0);
  lab.stage.open(Screen::Servers);
  for port in 4..=20 {
    let host = Host::new(&format!("extra-{port}"), &format!("127.0.0.1:{port}"), SourceType::Ssh).unwrap();
    lab.stage.monitor.add_host(host, "").unwrap();
  }
  lab.use_folder(true);
  lab.stage.press(&["t"]);
  lab.stage.click("changes-host");
  lab.stage.save("changes-many-hosts");
  lab.stage.press(&["escape"]);
  assert!(!lab.stage.shows("changes-hosts"));
  lab.stage.press(&["down"]);
  assert!(lab.stage.shows("changes-hosts"));
  lab.stage.write("nas");
  assert_eq!(lab.stage.label("changes-choice-0").as_deref(), Some("nas"));
  lab.stage.press(&["enter"]);
  assert_eq!(lab.stage.label("changes-host").as_deref(), Some("Show changes: nas"));
  lab.stage.open(Screen::Servers);
  let renamed = Host::new("store", "127.0.0.1:2", SourceType::Ssh).unwrap();
  lab.stage.monitor.edit_host("nas", renamed, "").unwrap();
  lab.use_folder(true);
  lab.stage.press(&["t"]);
  assert_eq!(lab.stage.label("changes-host").as_deref(), Some("Show changes: store"));
  lab.stage.open(Screen::Servers);
  lab.stage.monitor.remove_host("store").unwrap();
  lab.use_folder(true);
  lab.stage.press(&["t"]);
  assert_eq!(
    lab.stage.label("changes-host").as_deref(),
    Some("Show changes: All hosts")
  );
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

#[test]
fn it_reads_agents_then_their_files_and_returns_to_agents() {
  let runtime = tokio::runtime::Runtime::new().unwrap();
  let agent = runtime.block_on(StandIn::start("26.12.3", None));
  let entries = (1..=105).map(|number| {
    Entry::new(EntryKind::Changes, (number - 1) * 3_600_000, number * 3_600_000)
      .with_id(format!("a1-{number}"))
      .with_lines(vec![Line::new(Sign::Came, format!("Installed tool-{number}"))])
  });
  agent.look(Look::new(1, Inventory::default()), entries);
  let settings = format!(
    "[[hosts]]\nname = 'box'\naddress = '{}'\nsource = 'agent'\n",
    agent.address
  );
  let mut stage = Stage::with_themes(&settings, &[], Vec::new());
  stage.cx.allow_parking();
  stage.resize(560.0, 1500.0);
  stage.press(&["space", "t"]);
  stage.wait("agent log", |stage| stage.shows("log host \"box\" a1-105"));
  assert!(stage.label("changes-count").unwrap().starts_with("105 entries"));
  stage.save("changes-agent");
  stage.click("changes-host");
  assert!(stage.label("changes-choice-1").unwrap().contains("Needs a docs folder"));
  stage.press(&["escape", "/"]);
  stage.write("tool-1");
  stage.wait("match past 100", |stage| {
    stage.label("changes-count").unwrap().starts_with("17 changes")
  });
  stage.press(&["escape"]);
  stage.click("docs-first-pick");
  let folder = tempfile::tempdir().unwrap();
  stage.answer(Pick::Folder(folder.path().into()));
  stage.wait("only file entries", |stage| {
    !stage.shows("docs-first-use")
      && stage
        .label("changes-count")
        .is_some_and(|label| label.starts_with("105 entries"))
  });
  assert!(folder.path().join("box/log.md").exists());
  stage.resize(1360.0, 3000.0);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Docs);
  stage.click("docs-stop");
  assert!(
    stage
      .label("docs-ask")
      .unwrap()
      .contains("Changes shows only what connected agents keep")
  );
  stage.click("docs-ask-yes");
  stage.press(&["t"]);
  stage.wait("agent log again", |stage| {
    stage.shows("docs-first-use") && stage.shows("log host \"box\" a1-105")
  });
}

#[test]
fn it_reads_the_folder_again_when_it_returns() {
  let mut lab = three(900.0);
  let root = lab.docs.path();
  let away = root.with_extension("away");
  fs::rename(root, &away).unwrap();
  lab.stage.wait("folder missing", |stage| {
    stage.shows("changes-warning") && !stage.shows("log lab you-000001")
  });
  fs::rename(away, root).unwrap();
  assert!(!lab.stage.shows("changes-less"));
  lab.stage.wait("folder back", |stage| {
    !stage.shows("changes-warning") && stage.shows("log lab you-000001")
  });
}

#[test]
fn it_reports_a_broken_file_and_a_missing_entry_on_return() {
  let mut lab = three(900.0);
  let stage = &mut lab.stage;
  fs::write(lab.docs.path().join("box/log.md"), [0xff]).unwrap();
  stage.click("visit host \"box\" a1-1");
  stage.wait("broken log", |stage| stage.shows("log-problem"));
  stage.click("back");
  stage.wait("next entry", |stage| {
    stage
      .label("changes-gap")
      .is_some_and(|line| line.starts_with("The entry you came from"))
  });
}

#[test]
fn it_reports_failed_deletes_and_undos_for_the_lab_and_a_host() {
  for (file, delete, name) in [
    ("lab-log.md", "log delete lab you-000001", "the whole lab"),
    ("box/log.md", "log delete host \"box\" you-000001", "box"),
  ] {
    let mut lab = three(900.0);
    let path = lab.docs.path().join(file);
    let original = fs::read(lab.docs.path().join("lab-log.md")).unwrap();
    fs::write(&path, &original).unwrap();
    let stage = &mut lab.stage;
    stage.resize(900.0, 2400.0);
    stage.wait("entry", |stage| stage.shows(delete));
    fs::write(&path, [0xff]).unwrap();
    stage.click(delete);
    stage.wait("failed deletion", |stage| {
      stage
        .label("log-said")
        .is_some_and(|line| line.starts_with(&format!("Your entry for {name} was not deleted:")))
    });
    assert_eq!(fs::read(&path).unwrap(), [0xff]);
    stage.wait("unreadable", |stage| !stage.shows(delete));
    fs::write(&path, &original).unwrap();
    stage.wait("repaired", |stage| stage.shows(delete));
    stage.click(delete);
    stage.wait("deleted", |stage| stage.shows("log-undo"));
    fs::write(&path, [0xff]).unwrap();
    stage.click("log-undo");
    stage.wait("failed undo", |stage| {
      stage
        .label("log-said")
        .is_some_and(|line| line.starts_with(&format!("Your entry for {name} did not come back:")))
    });
    assert_eq!(fs::read(&path).unwrap(), [0xff]);
  }
}

#[test]
fn it_saves_a_copy_beside_the_lab_log_when_the_system_ends_mako() {
  let mut lab = three(900.0);
  let stage = &mut lab.stage;
  stage.resize(900.0, 2100.0);
  stage.press(&["w"]);
  stage.write("Unsaved lab entry");
  stage.press(&["escape"]);
  let before = stage.gone();
  for way in ["system close", "close button", "Quit", "restart"] {
    stage.leave_app(way);
    assert!(stage.shows("log-ask"));
    assert_eq!(stage.gone(), before);
    stage.click("log-go-on");
    assert_eq!(draft(stage), "Unsaved lab entry");
  }
  stage.cx.update(|cx| stage.mako.read(cx).rescue_notes(cx));
  assert!(fs::read_dir(lab.docs.path()).unwrap().flatten().any(|file| {
    file.file_name().to_string_lossy().starts_with("lab-log (not kept")
      && fs::read_to_string(file.path()).unwrap().contains("Unsaved lab entry")
  }));
}

#[test]
fn it_says_how_far_one_or_several_agents_have_sent_their_logs() {
  let mut lab = three(560.0);
  let stage = &mut lab.stage;
  for (name, count) in [("box", "640 entries"), ("nas", "1,280 entries")] {
    stage.cx.update(|cx| {
      stage.mako.update(cx, |mako, cx| {
        mako.docs_folder.now.hosts.entry(name.into()).or_default().fetched = Some(Fetched {
          entries: 640,
          from: 0,
          is_done: false,
          to: mako_model::now(),
        });
        cx.notify();
      })
    });
    stage.draw();
    let line = stage.label("changes-progress").unwrap();
    assert!(line.contains(count) && line.contains(name), "{line}");
  }
  stage.save("changes-sending");
  stage.turn_theme(Mode::Dark);
  stage.save("changes-sending-dark");
}

#[test]
fn it_says_why_a_host_can_lack_changes_until_a_complete_look() {
  let mut lab = three(900.0);
  let stage = &mut lab.stage;
  let agent = |events: &[Event]| made("box", SourceType::Agent, events);
  let hello = || greeting(Some(true), Some(UpdateOrders::Accepted));
  let stopped = |stop| Event::Disconnected {
    cause: Cause::NoAnswer,
    reason: "bad key".into(),
    stop: Some(stop),
  };
  let restart = || {
    agent(&[
      connected(),
      hello(),
      Event::Update(Update {
        attempt: 1,
        state: UpdateState::Installing,
      }),
      offline(),
    ])
  };
  let mut late = restart();
  late.settle(std::time::Instant::now() + Duration::from_secs(120));
  let partial = Inventory::default().with_ports(Part::Failed("no ports".into()));
  let partial = Event::Look(Ok(Box::new(Look::new(mako_model::now(), partial))));
  let seen = Event::Snapshot(Box::new(Snapshot::default().with_at(mako_model::now())));
  for (host, words) in [
    (agent(&[]), "Waiting for this host"),
    (agent(&[offline()]), "never reached"),
    (agent(&[connected(), hello()]), "first look"),
    (agent(&[connected(), hello(), seen, offline()]), "Offline since"),
    (agent(&[stopped(Stop::KeyOwner)]), "owner of its key"),
    (agent(&[stopped(Stop::PlainHttp)]), "http://"),
    (agent(&[stopped(Stop::Other)]), "bad key"),
    (restart(), "restarting"),
    (late, "not back"),
    (agent(&[connected(), greeting(Some(false), None)]), "turned off"),
    (agent(&[connected(), greeting(None, None)]), "too old"),
    (
      agent(&[Event::CertificateChanged {
        known: "a".into(),
        presented: "b".into(),
      }]),
      "certificate changed",
    ),
    (
      agent(&[connected(), hello(), Event::Look(Err("failed".into()))]),
      "last look failed",
    ),
    (agent(&[connected(), hello(), partial]), "could not read everything"),
  ] {
    hosts(stage, vec![host]);
    if !stage.shows("changes-why-box") {
      stage.click("changes-less");
    }
    let line = stage.label("changes-why-box").unwrap();
    assert!(line.contains(words), "{words}: {line}");
    assert!(stage.shows("log host \"box\" a1-1"));
  }
  ready(stage);
  assert!(!stage.shows("changes-less"));
}

#[test]
fn it_searches_a_fold_alone_and_with_each_filter_or_both() {
  let mut lab = three(560.0);
  let stage = &mut lab.stage;
  let wait = |stage: &mut Stage, prefix: &str| {
    stage.wait(prefix, |stage| {
      stage
        .label("changes-count")
        .is_some_and(|line| line.starts_with(prefix))
    });
  };
  stage.press(&["/"]);
  stage.write("libcurl");
  wait(stage, "3 changes in 3 entries on 3 hosts");
  assert!(stage.shows("log line host \"lab\" a1-1 other 0"));
  assert!(!stage.shows("log line host \"lab\" a1-1 0"));
  stage.save("changes-search");
  stage.click("log-Ports");
  wait(stage, "Nothing about ports has “libcurl” in it.");
  stage.click("changes-host");
  stage.click("changes-choice-3");
  wait(stage, "Nothing about ports has “libcurl” in it in the log of nas.");
  stage.click("log-All");
  wait(stage, "1 change in 1 entry on nas");
  stage.click("log-Software");
  stage.wait("the fold on nas", |stage| {
    stage.shows("log line host \"nas\" a1-1 other 0") && !stage.shows("log host \"lab\" a1-1")
  });
  stage.turn_theme(Mode::Dark);
  stage.save("changes-search-both");
  stage.press(&["f", "escape"]);
  wait(stage, "2 changes in 1 entry on nas");
  assert!(!stage.is_typing());
}

#[test]
fn it_searches_past_the_first_hundred_and_keeps_the_last_query() {
  let mut file = START.to_owned();
  for n in 0..10_000 {
    writeln!(file, "\n### You wrote\n\n<!-- mako you-{n:06} -->\n\nEntry {n}.").unwrap();
  }
  file.push_str("\nA hand-written line.\n");
  let mut lab = Lab::with_file(900.0, Some(("log.md", &file)));
  let stage = &mut lab.stage;
  stage.press(&["t"]);
  stage.wait("first entries", |stage| stage.shows("log host \"box\" you-000000"));
  stage.press(&["f"]);
  stage.write("entry");
  stage.press(&["ctrl-a"]);
  stage.write("Entry 9999.");
  stage.wait("last hit", |stage| stage.shows("log host \"box\" you-009999"));
  assert!(!stage.shows("log host \"box\" you-000000"));
  assert!(stage.label("changes-count").unwrap().starts_with("1 change in 1 entry"));
}

#[test]
fn it_shows_a_burst_of_logs_together_and_a_late_one_as_it_comes() {
  let mut lab = three(900.0);
  let stage = &mut lab.stage;
  stage.wait("the round did not end", |stage| {
    stage.read(|mako| !mako.docs.changes_asked().unwrap().1)
  });
  let mako = stage.mako.clone();
  let bring = stage.cx.update(|cx| mako.update(cx, |mako, cx| mako.hold_changes(cx)));
  let before = stage.read(|mako| mako.docs.changes_joins());
  let joins = |stage: &mut Stage| stage.read(|mako| mako.docs.changes_joins()) - before;
  let has = |stage: &mut Stage, host: &str, changes: &str| {
    stage
      .label(&format!("log host \"{host}\" a1-1"))
      .is_some_and(|label| label.ends_with(&format!(", {changes}")))
  };
  bring("box", 1);
  stage.draw();
  assert!(has(stage, "box", "1 change"));
  for count in 1..=20 {
    for host in ["nas", "lab"] {
      bring(host, count);
      stage.draw();
    }
  }
  assert!(!stage.shows("log host \"nas\" a1-1"));
  assert_eq!(joins(stage), 1);
  stage.cx.background_executor.advance_clock(Duration::from_millis(100));
  stage.draw();
  assert!(has(stage, "nas", "20 changes") && has(stage, "lab", "20 changes"));
  assert_eq!(joins(stage), 2);
  // No other look starts while this one lasts.
  let asked = stage.read(|mako| mako.docs.changes_asked());
  stage.cx.background_executor.advance_clock(EVERY);
  stage.draw();
  assert_eq!(stage.read(|mako| mako.docs.changes_asked()), asked);
  bring("nas", 3);
  drop(bring);
  stage.cx.background_executor.advance_clock(Duration::from_millis(100));
  stage.draw();
  assert!(has(stage, "nas", "3 changes"));
  assert_eq!(joins(stage), 3);
}

#[test]
fn it_shows_an_entire_entry_for_a_comment_and_names_a_broken_log() {
  let mut lab = three(900.0);
  lab.write_log(&change_log::sample());
  fs::write(lab.docs.path().join("nas/log.md"), [0xff]).unwrap();
  lab.stage.press(&["f"]);
  lab.stage.write("by hand");
  lab
    .stage
    .wait("new entry with a matching comment", |stage| stage.shows("log-news"));
  lab.stage.click("log-news");
  lab.stage.wait("the comment and the error", |stage| {
    stage.shows("log line host \"box\" a1b2-9 5")
      && stage
        .label("changes-count")
        .unwrap()
        .contains("nas could not be searched.")
  });
  lab.stage.press(&["f", "ctrl-a"]);
  lab.stage.write("power supply");
  lab
    .stage
    .wait("typed text", |stage| stage.shows("log host \"box\" typed 1"));
}

#[test]
fn it_shows_no_log_without_an_agent_and_links_to_options_without_a_folder_window() {
  for (source, title) in [("ssh", "No log to show"), ("agent", "No agent has sent a log yet")] {
    let settings = format!("[[hosts]]\nname = 'box'\naddress = '127.0.0.1:1'\nsource = '{source}'\n");
    let mut stage = Stage::with_themes(&settings, &[], Vec::new());
    stage.resize(560.0, 1500.0);
    stage.press(&["t"]);
    let said = format!("{title}. Only hosts with an agent keep a log without a docs folder.");
    stage.wait(title, |stage| stage.label("changes-empty").as_ref() == Some(&said));
    stage.click("docs-first-pick");
    stage.answer(Pick::NoWindow);
    stage.wait("a host with no log", |stage| stage.shows("changes-less"));
    stage.click("changes-less");
    let why = stage.label("changes-why-box").unwrap();
    assert!(
      why.contains(if source == "ssh" { "No agent" } else { "Offline" }),
      "{why}"
    );
    stage.turn_theme(Mode::Dark);
    stage.save(&format!("changes-none-{source}"));
    stage.click("docs-first-pick");
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Options);
    assert!(stage.read(|mako| mako.options.tabs.chosen() == OptionsPage::Docs));
  }
}

#[test]
fn it_shows_one_warning_for_a_full_or_read_only_folder_or_lab_file() {
  let mut lab = three(900.0);
  let stage = &mut lab.stage;
  ready(stage);
  for (problem, words) in [
    (Some(Problem::Full), "disk with the docs folder is full"),
    (Some(Problem::ReadOnly), "may read the docs folder"),
    (None, "cannot write the log of the whole lab"),
  ] {
    stage.cx.update(|cx| {
      stage.mako.update(cx, |mako, cx| {
        mako.docs_folder.now.problem = problem;
        mako.docs_folder.now.lab.problem = Some(Problem::ReadOnly);
        cx.notify();
      })
    });
    stage.draw();
    assert!(stage.label("changes-warning").unwrap().contains(words));
    assert!(stage.shows("log lab you-000001"));
    assert!(!stage.shows("changes-less"));
  }
}

#[test]
fn it_shows_the_first_logs_of_a_new_folder_however_late_they_come() {
  let runtime = tokio::runtime::Runtime::new().unwrap();
  let entry = |number: i64| {
    Entry::new(EntryKind::Changes, (number - 1) * 3_600_000, number * 3_600_000)
      .with_id(format!("a1-{number}"))
      .with_lines(vec![Line::new(Sign::Came, format!("Installed tool-{number}"))])
  };
  for (is_host, count, newest) in [
    (false, "changes-count", "log host \"box\" a1-"),
    (true, "log-count", "log a1-"),
  ] {
    let agent = runtime.block_on(StandIn::start("26.12.3", None));
    let stage = Stage::with_size(900.0, 1500.0, Vec::new());
    stage.cx.allow_parking();
    let host = Host::new("box", &agent.address, SourceType::Agent).unwrap();
    stage.monitor.add_host(host, "").unwrap();
    let mut lab = Lab {
      docs: tempfile::tempdir().unwrap(),
      stage,
    };
    lab.use_folder(true);
    if is_host {
      lab.stage.open(Screen::Host("box".into()));
      lab.stage.press(&["d", "3"]);
    } else {
      lab.stage.press(&["t"]);
    }
    // The page reads the folder while the host has no docs in it.
    let at = if is_host { LogPlace::Host } else { LogPlace::Changes };
    lab.stage.wait("a read of the empty folder", |stage| {
      stage.read(|mako| mako.docs.has_read_no_docs(at))
    });
    // The app stands still until Mako wrote everything, so no read can find the agent still sending.
    let write = |lab: &Lab, look: i64, numbers: std::ops::RangeInclusive<i64>| {
      let last = format!("mako a1-{} ", numbers.end());
      agent.look(Look::new(look, Inventory::default()), numbers.map(entry));
      lab.stage.monitor.wait_until("Mako did not write the entries", || {
        let docs = lab.stage.monitor.docs();
        let is_done = docs
          .hosts
          .get("box")
          .and_then(|docs| docs.fetched)
          .is_some_and(|fetched| fetched.is_done);
        is_done && fs::read_to_string(lab.docs.path().join("box/log.md")).is_ok_and(|log| log.contains(&last))
      });
    };
    write(&lab, 1, 1..=3);
    lab
      .stage
      .wait("the first entries", |stage| stage.find(format!("{newest}3")).is_some());
    assert!(!lab.stage.shows("log-news"));
    assert!(lab.stage.label(count).unwrap().starts_with("3 entries"));
    write(&lab, 2, 4..=4);
    lab.stage.wait("the news", |stage| stage.shows("log-news"));
    assert_eq!(
      lab.stage.label("log-news").as_deref().map(|label| &label[..11]),
      Some("1 new entry")
    );
    assert!(lab.stage.find(format!("{newest}4")).is_none());
  }
}
