//! The docs folder in Options and on Servers.

use std::path::{Path, PathBuf};

use mako_docs::Problem;
use mako_monitor::{Docs, HostDocs, Lead, Question, Returned};
use pretty_assertions::assert_eq;

use super::*;
use crate::screens::docs_folder::Pick;

impl Stage {
  /// Answers the folder window of the system, which a test never opens.
  pub(super) fn answer(&mut self, pick: Pick) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.update(cx, |mako, cx| mako.take_pick(pick, window, cx));
      })
      .unwrap();
    self.draw();
  }

  fn saved_folder(&self) -> Option<PathBuf> {
    self.monitor.settings().docs().clone()
  }

  /// Shows docs in this state, in a folder with this path.
  pub(super) fn show_docs(&mut self, folder: &str, docs: Docs) {
    let mako = self.mako.clone();
    let folder = Some(PathBuf::from(folder));
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.settings = mako.settings.clone().with_docs(folder);
        mako.docs_folder.now = docs;
        cx.notify();
      });
    });
    self.draw();
  }

  fn type_path(&mut self, path: &str) {
    let field = self.read(|mako| mako.docs_folder.typed());
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        field.update(cx, |field, cx| {
          field.set_value(path.to_owned(), window, cx);
          field.focus(window, cx);
        });
      })
      .unwrap();
    self.click("docs-use-path");
  }
}

pub(super) fn broken(folder: &str, problem: Problem) -> HostDocs {
  HostDocs {
    folder: Some(Path::new("/srv/docs").join(folder)),
    problem: Some(problem),
    ..HostDocs::default()
  }
}

pub(super) fn docs(hosts: impl IntoIterator<Item = (&'static str, HostDocs)>) -> Docs {
  Docs {
    hosts: hosts.into_iter().map(|(name, docs)| (name.to_owned(), docs)).collect(),
    ..Docs::default()
  }
}

fn options(width: f32) -> Stage {
  let mut stage = Stage::with_size(width, 2600.0, Vec::new());
  stage.cx.allow_parking();
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Docs);
  stage
}

fn question(lead: Lead) -> HostDocs {
  HostDocs {
    question: Some(Question {
      folder: "pi".into(),
      lead,
    }),
    ..HostDocs::default()
  }
}

#[test]
fn it_asks_which_computer_an_edited_host_is() {
  let mut stage = Stage::with_size(1200.0, 1600.0, Vec::new());
  let shared = tempfile::tempdir().unwrap();
  let folder = Some(shared.path().to_owned());
  stage
    .monitor
    .update_settings(|settings| settings.with_docs(folder))
    .unwrap();
  let host = Host::new("box", "127.0.0.1:1", SourceType::Agent).unwrap();
  stage.monitor.add_host(host, "").unwrap();
  let mako = stage.mako.clone();
  stage.cx.update(|cx| {
    mako.update(cx, |mako, cx| {
      mako.settings = mako.monitor.settings();
      mako.refresh(cx);
    });
  });
  stage.open(Screen::Servers);
  stage.click("remove-box");
  assert_eq!(
    stage.label("servers: note box").unwrap(),
    "Its docs stay in the docs folder."
  );
  stage.click("edit-box");
  assert!(!stage.shows("computer-hint"));
  let address = stage.read(|mako| mako.servers.field_named("Address"));
  stage
    .cx
    .update_window(stage.window, |_, window, cx| {
      address.update(cx, |address, cx| address.set_value("127.0.0.1:2", window, cx));
    })
    .unwrap();
  stage.draw();
  assert!(stage.label("computer-hint").unwrap().starts_with("Mako asks because"));
  stage.click("save-host");
  assert_eq!(
    stage.label("computer-hint").unwrap(),
    "Say whether this is the same computer."
  );
  assert_eq!(stage.monitor.settings().hosts()[0].address(), "127.0.0.1:1");
  stage.click("A new computer");
  let hint = stage.label("computer-hint").unwrap();
  assert!(
    hint.starts_with("Its docs start anew. The old docs stay in the folder as \"box (until "),
    "{hint}"
  );
  stage.save("folder-computer");
  stage.click("The same computer");
  stage.click("save-host");
  stage.cx.allow_parking();
  stage.wait("the host is saved", |stage| {
    stage.monitor.settings().hosts()[0].address() == "127.0.0.1:2"
  });
}

#[test]
fn it_asks_whose_docs_are_in_the_folder() {
  let mut stage = Stage::with_size(1200.0, 1600.0, hosts());
  for name in ["media-box", "pi", "nas-01"] {
    let host = Host::new(name, "127.0.0.1:1", SourceType::Agent).unwrap();
    stage.monitor.add_host(host, "").unwrap();
  }
  stage.open(Screen::Servers);
  let asked = [
    ("media-box", question(Lead::Picked)),
    ("nas-01", question(Lead::Picked)),
    ("pi", question(Lead::Renamed)),
  ];
  stage.show_docs("/srv/docs", docs(asked));
  let label = stage.label("docs-question-media-box").unwrap();
  let words = "Docs for 2 of your hosts are in the folder already. The folder you picked holds docs for 2 of your hosts \
               (media-box, nas-01).";
  assert!(label.starts_with(words), "{label}");
  let label = stage.label("docs-question-pi").unwrap();
  let words = "Docs named pi are in the folder already. You renamed a host to pi.";
  assert!(label.starts_with(words), "{label}");
  stage.save("folder-questions");
  assert!(!stage.shows("docs-question-nas-01"));
  stage.click("docs-split");
  assert!(stage.shows("docs-question-nas-01") && !stage.shows("docs-split"));
  stage.click("docs-use-nas-01");
  assert!(!stage.shows("docs-question-nas-01") && stage.shows("docs-question-media-box"));
  stage.click("docs-apart-pi");
  assert!(!stage.shows("docs-question-pi"));
}

#[test]
fn it_picks_changes_and_stops_using_a_folder() {
  let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
  let first = first.path().to_owned();
  std::fs::write(second.path().join("todo.txt"), "Mine").unwrap();
  let mut stage = options(1200.0);
  stage.save("folder-none");
  stage.click("docs-pick");
  assert!(stage.shows("docs-waiting"));
  // A second press does nothing while the window is open.
  stage.click("docs-pick");
  stage.answer(Pick::Cancelled);
  assert!(!stage.shows("docs-waiting") && stage.saved_folder().is_none());
  std::fs::create_dir_all(&first).unwrap();
  stage.click("docs-pick");
  stage.answer(Pick::Folder(first.clone()));
  stage.wait("the first folder is used", |stage| stage.saved_folder().is_some());
  assert_eq!(stage.saved_folder(), Some(first.clone()));
  assert_eq!(stage.label("docs-path").unwrap(), first.display().to_string());
  stage.click("docs-change");
  stage.answer(Pick::Folder(second.path().into()));
  stage.wait("Mako asks", |stage| stage.shows("docs-ask"));
  let asked = stage.label("docs-ask").unwrap();
  assert!(asked.contains("This folder holds other files."), "{asked}");
  stage.save("folder-change");
  stage.click("docs-ask-no");
  assert!(!stage.shows("docs-ask"));
  assert_eq!(stage.saved_folder(), Some(first));
  std::fs::write(second.path().join("lab-log.md"), "# Change log of the lab\n").unwrap();
  stage.click("docs-change");
  stage.answer(Pick::Folder(second.path().into()));
  stage.wait("Mako asks", |stage| stage.shows("docs-ask"));
  assert!(
    stage
      .label("docs-ask")
      .unwrap()
      .contains("a log of the whole lab from Mako, and no docs of a host")
  );
  stage.click("docs-ask-yes");
  assert_eq!(stage.saved_folder(), Some(second.path().into()));
  // The keyboard is on "Cancel".
  stage.click("docs-stop");
  stage.press(&["enter"]);
  assert!(!stage.shows("docs-ask") && stage.saved_folder().is_some());
  stage.click("docs-stop");
  assert!(stage.label("docs-ask").unwrap().starts_with("Stop using "));
  stage.click("docs-ask-yes");
  assert_eq!(stage.saved_folder(), None);
  assert!(second.path().join("todo.txt").exists());
}

#[test]
fn it_shows_each_problem_once() {
  let copy = HostDocs {
    copies: vec!["notes (conflicted copy).md".into()],
    folder: Some("/srv/docs/media-box".into()),
    ..HostDocs::default()
  };
  let back = Docs {
    returned: Some(Returned {
      removed: vec!["laptop".into()],
      renamed: vec!["pi".into()],
    }),
    ..Docs::default()
  };
  let gone = Docs {
    problem: Some(Problem::Gone),
    // What the hosts had before says nothing new.
    ..docs([("pi", broken("pi", Problem::Full))])
  };
  let facts = || Problem::Broken("facts.md".into());
  let cases = [
    (
      "gone",
      gone,
      "Mako cannot find the docs folder: /srv/docs. A drive may be unplugged",
    ),
    (
      "full",
      docs([
        ("pi", broken("pi", Problem::Full)),
        ("nas", broken("nas", Problem::Full)),
      ]),
      "The disk with",
    ),
    (
      "read-only",
      docs([("pi", broken("pi", Problem::ReadOnly))]),
      "Mako may read the docs folder but not write to it.",
    ),
    (
      "newer",
      docs([("pi", broken("pi", Problem::Newer))]),
      "These docs were written by a newer Mako.",
    ),
    (
      "one",
      docs([("pi", broken("pi", facts()))]),
      "Mako cannot read pi/facts.md any more. The file was changed by hand.",
    ),
    (
      "many",
      docs([("pi", broken("pi", facts())), ("nas", broken("nas", facts()))]),
      "Mako cannot read facts.md for 2 hosts. The files were changed by hand.",
    ),
    (
      "copy",
      docs([("box", copy)]),
      "A second copy of a file is in the docs folder. media-box/notes (conflicted copy).md.",
    ),
    (
      "back",
      back,
      "The docs folder is back. While it was gone, pi was renamed and laptop was removed. Mako has now renamed the docs \
       of pi and left the docs of laptop where they are.",
    ),
  ];
  for (name, docs, words) in cases {
    let mut stage = options(1200.0);
    stage.show_docs("/srv/docs", docs);
    let label = stage.label("docs-problem-0").unwrap();
    assert!(label.starts_with(words), "{name}: {label}");
    assert!(!stage.shows("docs-problem-1"), "{name}");
    assert_eq!(stage.shows("docs-hosts-0"), matches!(name, "full" | "many"), "{name}");
    assert_eq!(stage.shows("docs-returned"), name == "back");
    if name == "many" {
      stage.click("docs-hosts-0");
      assert_eq!(stage.label("docs-hosts-0").unwrap(), "Hide the hosts");
    }
    stage.save(&format!("folder-{name}"));
  }
  let mut narrow = options(560.0);
  let long = "/Volumes/Tank/Users/somebody/Library/Mobile Documents/com~apple~CloudDocs/Homelab/notes/lab-docs";
  narrow.show_docs(long, docs([("pi", broken("pi", facts()))]));
  narrow.press(&["down"; 12]);
  narrow.click("docs-path-more");
  assert_eq!(narrow.label("docs-path-more").unwrap(), "Show less");
  assert_eq!(narrow.label("docs-path").unwrap(), long);
  narrow.turn_theme(Mode::Light);
  narrow.show_docs(long, docs([("pi", broken("pi", facts()))]));
  narrow.save("folder-narrow");
}

#[test]
fn it_shows_lab_problems_and_second_copies_only_in_options() {
  let mut stage = options(560.0);
  stage.resize(560.0, 3600.0);
  stage.turn_theme(Mode::Dark);
  for (problem, title) in [
    (
      Problem::Broken("lab-log.md".into()),
      "Mako cannot read lab-log.md any more",
    ),
    (Problem::Newer, "lab-log.md was written by a newer Mako"),
    (Problem::ReadOnly, "Mako may read lab-log.md but not write to it"),
    (
      Problem::InTheWay("lab-log.md".into()),
      "A folder named lab-log.md is in the way",
    ),
  ] {
    let mut state = Docs::default();
    state.lab.problem = Some(problem);
    stage.show_docs("/srv/docs", state.clone());
    let label = stage.label("docs-problem-0").unwrap();
    assert!(
      label.starts_with(title) && label.contains("The docs of your hosts are not touched."),
      "{label}"
    );
    state.problem = Some(Problem::Gone);
    stage.show_docs("/srv/docs", state);
    assert!(!stage.shows("docs-problem-1"));
    stage.show_docs("/srv/docs", Docs::default());
    assert!(!stage.shows("docs-problem-0"));
  }
  let mut state = Docs::default();
  state.lab.copies.push("lab-log (conflicted copy).md".into());
  stage.show_docs("/srv/docs", state.clone());
  assert!(
    stage
      .label("docs-problem-0")
      .unwrap()
      .starts_with("A second copy of lab-log.md")
  );
  stage.save("lab-copy");
  stage.turn_theme(Mode::Light);
  state
    .hosts
    .entry("pi".into())
    .or_default()
    .copies
    .push("log (2).md".into());
  state.lab.problem = Some(Problem::Broken("lab-log.md".into()));
  stage.show_docs("/srv/docs", state);
  let label = stage.label("docs-problem-1").unwrap();
  assert!(label.contains("lab-log (conflicted copy).md, pi/log (2).md"), "{label}");
  stage.save("lab-copies");
  let mut lab = super::notes::Lab::new(900.0, None);
  let mut state = Docs::default();
  state.lab.problem = Some(Problem::Newer);
  state.lab.copies.push("lab-log (2).md".into());
  lab.stage.show_docs(lab.docs.path().to_str().unwrap(), state);
  assert!(!lab.stage.shows("docs-problem-0"));
}

#[test]
fn it_takes_a_typed_path_where_no_window_opens() {
  let folder = tempfile::tempdir().unwrap();
  let file = folder.path().join("file");
  std::fs::write(&file, "").unwrap();
  let mut stage = options(1200.0);
  stage.click("docs-pick");
  stage.answer(Pick::NoWindow);
  stage.click("docs-use-path");
  assert_eq!(stage.label("docs-path-error").unwrap(), "Type a path first.");
  for (path, error) in [
    (
      folder.path().join("gone"),
      "That folder does not exist. Make it first, then try again.",
    ),
    (file, "That is a file, not a folder."),
  ] {
    stage.type_path(path.to_str().unwrap());
    stage.wait(error, |stage| stage.label("docs-path-error").as_deref() == Some(error));
  }
  stage.save("folder-typed");
  stage.press(&["s", "o", "q"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Options);
  stage.type_path(folder.path().to_str().unwrap());
  stage.wait("the folder is used", |stage| stage.saved_folder().is_some());
}
