//! What a person writes in the change log.

use pretty_assertions::assert_eq;

use super::{
  change_log::{lab, sample},
  notes::Lab,
  *,
};

const SAVE: &str = if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" };

fn day(days_ago: u64) -> String {
  let day = chrono::Local::now().date_naive() - chrono::Days::new(days_ago);
  day.format("%-d %b %Y").to_string()
}

/// Puts a day in the open form.
fn set_day(lab: &mut Lab, day: &str) {
  // From the text to the day, and over what is there.
  lab
    .stage
    .press(&["tab", if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }]);
  lab.stage.write(day);
}

fn text(lab: &mut Lab) -> String {
  let field = lab.stage.read(|mako| mako.docs.entry_field()).unwrap();
  lab.stage.cx.update(|cx| field.read(cx).value().to_string())
}

fn wait_for_form(lab: &mut Lab, is_there: bool) {
  lab.stage.wait("the form", |stage| {
    stage.read(|mako| mako.docs.entry_field()).is_some() == is_there
  });
}

#[test]
fn it_adds_changes_and_deletes_an_entry() {
  let mut lab = lab(1200.0, &sample());
  lab.stage.press(&["w"]);
  let keys = "somqdebfnrwcg123456/?+-= ";
  lab.stage.write(keys);
  assert_eq!(text(&mut lab), keys);
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Host("box".into()));
  lab.stage.save("entry-form");
  lab.stage.press(&["escape"]);
  lab.stage.click("log-cancel");
  assert!(
    lab
      .stage
      .label("log-ask")
      .unwrap()
      .starts_with("Discard what you wrote?")
  );
  lab.stage.click("log-discard");
  wait_for_form(&mut lab, false);
  // An entry for last week goes under that day.
  lab.stage.press(&["w"]);
  lab.stage.write("New fan");
  set_day(&mut lab, &day(7));
  lab.stage.press(&[SAVE]);
  wait_for_form(&mut lab, false);
  lab.stage.wait("the entry shows", |stage| {
    stage
      .read(|mako| mako.docs.current_change())
      .is_some_and(|key| key.starts_with("you-") && key != "you-000001")
  });
  let key = lab.stage.read(|mako| mako.docs.current_change()).unwrap();
  let said = lab.stage.label(&format!("log {key}")).unwrap();
  assert!(said.ends_with(": New fan"), "{said}");
  assert!(lab.log().contains("New fan"));
  let edit: &'static str = format!("log edit {key}").leak();
  let delete: &'static str = format!("log delete {key}").leak();
  lab.stage.click(edit);
  lab.stage.write("Very ");
  lab.stage.press(&["escape"]);
  lab.stage.click("log-save");
  lab.stage.wait("the new words", |stage| {
    stage
      .label(&format!("log {key}"))
      .is_some_and(|said| said.ends_with(": Very New fan"))
  });
  lab.stage.click(delete);
  lab.stage.wait("the way back", |stage| stage.shows("log-undo"));
  assert_eq!(lab.stage.label("log-deleted").unwrap(), "Your entry was deleted.");
  assert!(!lab.log().contains("New fan"));
  lab.stage.save("entry-undo");
  lab.stage.click("log-undo");
  lab.stage.wait("the entry is back", |stage| !stage.shows("log-undo"));
  assert!(lab.log().contains("Very New fan"));
}

#[test]
fn it_asks_before_words_are_lost_and_keeps_them_when_a_save_fails() {
  let mut lab = lab(1200.0, &sample());
  lab.stage.press(&["w"]);
  lab.stage.write("New fan");
  lab.stage.press(&["escape", "1"]);
  assert!(
    lab
      .stage
      .label("log-ask")
      .unwrap()
      .starts_with("Your entry is not saved.")
  );
  lab.stage.click("log-go-on");
  assert_eq!(text(&mut lab), "New fan");
  let away = lab.docs.path().with_extension("away");
  std::fs::rename(lab.docs.path(), &away).unwrap();
  lab.stage.press(&[SAVE]);
  lab.stage.wait("the reason", |stage| stage.shows("log-ask"));
  let asked = lab.stage.label("log-ask").unwrap();
  assert!(
    asked.starts_with("Your entry was not saved: Mako cannot find the docs folder."),
    "{asked}"
  );
  std::fs::rename(&away, lab.docs.path()).unwrap();
  lab.stage.press(&["escape", "s"]);
  lab.stage.click("log-save-first");
  lab
    .stage
    .wait("the screen", |stage| stage.read(|mako| mako.screen == Screen::Servers));
  assert!(lab.log().contains("New fan"));
}

#[test]
fn it_asks_before_words_are_lost_on_each_way_out_of_the_app() {
  let mut lab = lab(1200.0, &sample());
  lab.stage.press(&["w"]);
  lab.stage.write("New fan");
  lab.stage.press(&["escape"]);
  let before = lab.stage.gone();
  for way in ["system close", "close button", "Quit", "restart"] {
    lab.stage.leave_app(way);
    let asked = lab.stage.label("log-ask").unwrap();
    assert!(asked.starts_with("Your entry is not saved."), "{way}: {asked}");
    assert_eq!(lab.stage.gone(), before, "{way}");
    lab.stage.click("log-go-on");
    assert_eq!(text(&mut lab), "New fan", "{way}");
    assert_eq!(lab.log(), sample(), "{way}");
  }
  lab.stage.leave_app("restart");
  // The save waits until the next `draw`, and the restart waits for the save.
  lab.stage.press_only("log-save-first");
  assert_eq!(lab.stage.gone(), before);
  lab
    .stage
    .wait("the restart", |stage| stage.gone().last() == Some(&"restart"));
  assert!(lab.log().contains("New fan"));
}

#[test]
fn it_comments_on_an_entry_of_mako() {
  let mut lab = lab(1200.0, &sample());
  lab.stage.press(&["down", "down", "c"]);
  lab.stage.write("After a backup");
  lab.stage.press(&["enter"]);
  lab.stage.write("# not a heading");
  assert!(lab.stage.shows("log-save"));
  lab.stage.save("comment-form");
  lab.stage.press(&[SAVE]);
  lab.stage.wait("the comment", |stage| stage.shows("log edit a1b2-8"));
  assert_eq!(lab.stage.label("log-said").unwrap(), "Comment saved.");
  let file = lab.log();
  assert!(
    file.contains("> Comment: After a backup\n> \\# not a heading"),
    "{file}"
  );
  lab.stage.turn_theme(Mode::Dark);
  lab.stage.save("comment");
  lab.stage.click("log delete a1b2-8");
  lab.stage.wait("the way back", |stage| stage.shows("log-undo"));
  assert_eq!(lab.stage.label("log-deleted").unwrap(), "Your comment was deleted.");
  assert!(!lab.log().contains("After a backup"));
}

#[test]
fn it_keeps_a_day_that_changes_during_a_save() {
  let mut lab = lab(1200.0, &sample());
  lab.stage.press(&["w"]);
  lab.stage.write("New fan");
  // The save waits until the next `draw`.
  let window = lab.stage.window;
  let last_week = day(7);
  lab
    .stage
    .cx
    .update_window(window, |_, window, cx| {
      for key in [SAVE, "tab", if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }] {
        window.press(key, cx);
        window.render_frame(cx);
      }
      window.input(&last_week, cx);
    })
    .unwrap();
  lab.stage.wait("the first save", |stage| {
    stage.label("log-status").as_deref() == Some("Not saved")
  });
  let heading = |days_ago| {
    let day = chrono::Local::now().date_naive() - chrono::Days::new(days_ago);
    format!("## {day}\n\n### You wrote")
  };
  assert!(lab.log().contains(&heading(0)), "{}", lab.log());
  lab.stage.press(&[SAVE]);
  wait_for_form(&mut lab, false);
  let log = lab.log();
  assert!(log.contains(&heading(7)) && !log.contains(&heading(0)), "{log}");
  assert_eq!(log.matches("New fan").count(), 1);
}

#[test]
fn it_keeps_a_running_save_away_from_the_next_entry() {
  let mut lab = lab(1200.0, &sample());
  lab.stage.press(&["down"]);
  lab.stage.click("log edit a1b2-9");
  lab.stage.write("Mine ");
  lab.stage.press(&["escape"]);
  // The save waits until the next `draw`.
  lab.stage.press_only("log-save");
  assert_eq!(lab.stage.label("log-status").unwrap(), "Saving…");
  for way_out in ["log-cancel", "log comment a1b2-8"] {
    lab.stage.press_only(way_out);
    assert!(!lab.stage.shows("log-ask"), "{way_out}");
    assert!(text(&mut lab).starts_with("Mine I did this"), "{way_out}");
  }
  wait_for_form(&mut lab, false);
  assert!(lab.log().contains("Mine I did this"));
  lab.stage.click("log comment a1b2-8");
  assert_eq!(text(&mut lab), "");
  lab.stage.write("Second");
  lab.stage.press(&[SAVE]);
  wait_for_form(&mut lab, false);
  let log = lab.log();
  assert!(
    log.contains("> Comment: Mine I did this") && log.contains("> Comment: Second"),
    "{log}"
  );
}

#[test]
fn it_loses_no_words_that_changed_elsewhere() {
  for keeps_mine in [true, false] {
    let mut lab = lab(1200.0, &sample());
    lab.stage.press(&["down"]);
    lab.stage.click("log edit a1b2-9");
    lab.stage.write("Mine ");
    lab.write_log(&sample().replace("I did this by hand.", "Theirs."));
    lab.stage.press(&["escape"]);
    lab.stage.click("log-save");
    lab.stage.wait("the question", |stage| stage.shows("log-ask"));
    let asked = lab.stage.label("log-ask").unwrap();
    assert!(
      asked.starts_with("This comment changed outside Mako while you were writing"),
      "{asked}"
    );
    assert!(asked.contains("Theirs."), "{asked}");
    lab.stage.save("entry-conflict");
    lab.stage.click(if keeps_mine { "log-mine" } else { "log-theirs" });
    wait_for_form(&mut lab, false);
    let files = std::fs::read_dir(lab.docs.path().join("box")).unwrap().flatten();
    let aside = files.map(|file| file.path()).find(|file| {
      file
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("log (not kept, ")
    });
    let aside = std::fs::read_to_string(aside.unwrap()).unwrap();
    assert_eq!(lab.log().contains("Mine I did this"), keeps_mine);
    assert_eq!(aside.contains("Mine I did this"), !keeps_mine);
  }
  // Somebody deleted it.
  let mut lab = lab(1200.0, &sample());
  lab.stage.press(&["down"]);
  lab.stage.click("log edit a1b2-9");
  lab.stage.write("Mine ");
  let comment = "> Comment: I did this by hand.\n> It took a while.\n";
  lab.write_log(&sample().replace(comment, ""));
  lab.stage.press(&[SAVE]);
  lab.stage.wait("the question", |stage| stage.shows("log-ask"));
  assert!(
    lab
      .stage
      .label("log-ask")
      .unwrap()
      .starts_with("This comment was deleted outside Mako")
  );
  lab.stage.click("log-write-again");
  wait_for_form(&mut lab, false);
  assert!(lab.log().contains("Mine I did this"));
}

#[test]
fn it_says_what_is_wrong_with_an_entry() {
  let mut lab = lab(560.0, &sample());
  lab.stage.press(&["w"]);
  lab.stage.press(&[SAVE]);
  assert_eq!(lab.stage.label("log-error").unwrap(), "Write what changed first.");
  lab.stage.write("New fan");
  set_day(&mut lab, "soon");
  lab.stage.press(&[SAVE]);
  let error = lab.stage.label("log-error").unwrap();
  assert_eq!(error, "Mako cannot read this date. Pick a day, such as 27 Dec 2026.");
  let tomorrow = chrono::Local::now().date_naive() + chrono::Days::new(1);
  lab
    .stage
    .press(&[if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }]);
  lab.stage.write(&tomorrow.format("%-d %b %Y").to_string());
  lab.stage.press(&[SAVE]);
  assert!(
    lab
      .stage
      .label("log-error")
      .unwrap()
      .starts_with("That day has not come yet.")
  );
  lab.stage.turn_theme(Mode::Light);
  lab.stage.save("entry-error");
}

#[test]
fn it_says_when_the_log_may_not_be_written() {
  let mut lab = lab(1200.0, &sample());
  let mako = lab.stage.mako.clone();
  lab.stage.cx.update(|cx| {
    mako.update(cx, |mako, cx| {
      let docs = mako_monitor::HostDocs {
        problem: Some(mako_docs::Problem::ReadOnly),
        ..mako_monitor::HostDocs::default()
      };
      mako.docs_folder.now.hosts = [("box".to_owned(), docs)].into();
      cx.notify();
    });
  });
  lab.stage.draw();
  let said = lab.stage.label("log-said").unwrap();
  assert_eq!(said, "You cannot write now: the change log may not be written.");
  lab.stage.press(&["w"]);
  lab.stage.click("log-add");
  assert!(lab.stage.read(|mako| mako.docs.entry_field()).is_none());
}
