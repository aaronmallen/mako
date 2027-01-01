//! What a person writes in the change log.

use jiff::{ToSpan, ZonedDateTime, civil::Date};
use pretty_assertions::assert_eq;

use super::{
  change_log::{lab, sample},
  notes::Lab,
  *,
};
use crate::screens::docs::LogPlace;

/// An entry of Mako, since a log of none says so in the place of its count.
const OLD: &str = "
## 2020-01-01

### In the hour before 12:00

<!-- mako a1b2-1 2020-01-01T11:00:00Z 2020-01-01T12:00:00Z -->

- `+` Installed curl 7.68.0 (apt)
";
const SAVE: &str = if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" };

fn day(days_ago: i64) -> String {
  days_from_today(-days_ago).strftime("%-d %b %Y").to_string()
}

fn days_from_today(days: i64) -> Date {
  ZonedDateTime::now().date() + days.days()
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
  lab.has_keyboard("log-go-on");
  lab.stage.save("entry-discard");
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
  lab.has_keyboard("log-go-on");
  lab.stage.press(&["enter"]);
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
  // It takes the keyboard from nobody who types, but does from the button that saves.
  lab.stage.write(" here");
  assert_eq!(text(&mut lab), "New fan here");
  lab.stage.press(&["escape", "enter"]);
  lab.has_keyboard("log-go-on");
  lab.stage.press(&["enter"]);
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
  let heading = |days_ago: i64| format!("## {}\n\n### You wrote", days_from_today(-days_ago));
  assert!(lab.log().contains(&heading(0)), "{}", lab.log());
  lab.stage.press(&[SAVE]);
  wait_for_form(&mut lab, false);
  let log = lab.log();
  assert!(log.contains(&heading(7)) && !log.contains(&heading(0)), "{log}");
  assert_eq!(log.matches("New fan").count(), 1);
}

#[test]
fn it_keeps_a_delete_and_its_undo_on_their_host() {
  for (id, words) in [("a1b2-9", "I did this by hand."), ("you-000001", "New router.")] {
    let mut lab = lab(1200.0, &sample());
    let den = Host::new("den", "127.0.0.1:1", SourceType::Ssh).unwrap();
    lab.stage.monitor.add_host(den, "").unwrap();
    // This also shows the new host.
    lab.use_folder(true);
    // It shows its change log from now on.
    lab.stage.open(Screen::Host("den".into()));
    lab.stage.press(&["d", "3"]);
    lab.stage.wait("the other log", |stage| stage.shows("log-add"));
    let said = lab.stage.label("log-said");
    lab.stage.open(Screen::Host("box".into()));
    let other = lab.docs.path().join("den/log.md");
    let before = std::fs::read_to_string(&other).ok();
    let delete = format!("log delete {id}");
    // Each answer waits until the next `draw`, and then the other host is open.
    let leave = |lab: &mut Lab, button: String| {
      lab.stage.press_only(SharedString::from(button));
      lab.stage.open(Screen::Host("den".into()));
      lab.stage.wait("the other log", |stage| stage.shows("log-add"));
      assert!(!lab.stage.shows("log-deleted"), "{id}");
      assert_eq!(lab.stage.label("log-said"), said, "{id}");
      assert_eq!(std::fs::read_to_string(&other).ok(), before, "{id}");
      lab.stage.open(Screen::Host("box".into()));
    };
    let find = |lab: &mut Lab, button: &str| {
      lab.stage.wait(button, |stage| stage.find(button.to_owned()).is_some());
    };
    find(&mut lab, &delete);
    leave(&mut lab, delete.clone());
    assert!(!lab.log().contains(words));
    // A delete that fails is no news there either.
    lab.write_log(&sample());
    find(&mut lab, &delete);
    lab.write_log(&sample().replace(words, "Theirs."));
    leave(&mut lab, delete.clone());
    assert!(lab.log().contains("Theirs."));
    lab.write_log(&sample());
    // It reads the log anew after another host.
    lab.stage.open(Screen::Host("den".into()));
    lab.stage.open(Screen::Host("box".into()));
    find(&mut lab, &delete);
    for is_taken in [false, true] {
      lab.stage.click(SharedString::from(delete.clone()));
      lab.stage.wait("the way back", |stage| stage.shows("log-undo"));
      assert!(!lab.log().contains(words));
      if is_taken {
        lab.write_log(&sample().replace(words, "Theirs."));
      }
      leave(&mut lab, "log-undo".into());
      assert_eq!(lab.log().contains(words), !is_taken, "{id}");
      find(&mut lab, &delete);
    }
  }
}

#[test]
fn it_keeps_a_form_on_each_page() {
  let mut lab = lab(1200.0, &sample());
  lab.stage.press(&["w"]);
  lab.stage.write("On the host");
  let (mako, window) = (lab.stage.mako.clone(), lab.stage.window);
  lab
    .stage
    .cx
    .update_window(window, |_, window, cx| {
      mako.update(cx, |mako, cx| mako.add_entry(LogPlace::Changes, window, cx));
      let field = mako.read(cx).docs.entry_on(LogPlace::Changes).unwrap();
      field.update(cx, |field, cx| field.set_value("On the lab", window, cx));
      mako.update(cx, |mako, cx| mako.save_entry(LogPlace::Changes, window, cx));
    })
    .unwrap();
  lab.stage.wait("the save of the other page", |stage| {
    stage.read(|mako| mako.docs.entry_on(LogPlace::Changes)).is_none()
  });
  let file = lab.docs.path().join("lab-log.md");
  assert!(std::fs::read_to_string(&file).unwrap().contains("On the lab"));
  assert_eq!(text(&mut lab), "On the host");
  assert_eq!(lab.log(), sample());
  lab.stage.click("log-save");
  wait_for_form(&mut lab, false);
  assert!(lab.log().contains("On the host"));
  assert!(!std::fs::read_to_string(&file).unwrap().contains("On the host"));
}

#[test]
fn it_keeps_a_late_delete_on_its_page() {
  let mut lab = lab(1200.0, &sample());
  // The answer waits until the next `draw`, and then another page is open.
  lab.stage.press_only("log delete you-000001");
  lab.stage.open(Screen::Servers);
  lab.stage.wait("the answer", |stage| {
    stage.read(|mako| mako.docs.can_undo_on(LogPlace::Host))
  });
  assert!(!lab.log().contains("New router."));
  assert!(!lab.stage.read(|mako| mako.docs.can_undo_on(LogPlace::Changes)));
  // It leaves the keyboard with the page that shows.
  let (mako, window) = (lab.stage.mako.clone(), lab.stage.window);
  let is_there = lab
    .stage
    .cx
    .update_window(window, |_, window, cx| mako.read(cx).focus.is_focused(window));
  assert!(is_there.unwrap());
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
fn it_moves_only_the_entry_that_was_opened() {
  let entry = "\n### You wrote\n\nNew fan\n";
  let on = |days_ago: i64| format!("\n## {}\n", days_from_today(-days_ago));
  let start = "# Change log of box\n\n<!-- mako log 1 -->\n";
  let heading = |days_ago: i64| format!("## {}\n\n### You wrote", days_from_today(-days_ago));
  let mut lab = lab(1200.0, &format!("{start}{}{entry}{}{entry}{OLD}", on(1), on(5)));
  lab.stage.click("log edit typed 2");
  set_day(&mut lab, &day(3));
  lab.stage.press(&[SAVE]);
  wait_for_form(&mut lab, false);
  let log = lab.log();
  assert!(log.contains(&heading(1)) && log.contains(&heading(3)), "{log}");
  assert!(!log.contains(&heading(5)), "{log}");
  // Both on one day.
  let twins = format!("{start}{}{entry}{entry}{OLD}", on(1));
  let mut lab = super::change_log::lab(1200.0, &twins);
  lab.stage.click("log delete typed 2");
  let said = "Two entries of that day have the same words, so Mako deleted neither.";
  lab.stage.wait("the reason", |stage| {
    stage.label("log-said").is_some_and(|line| line.starts_with(said))
  });
  lab.stage.click("log edit typed 2");
  lab.stage.write("Very ");
  lab.stage.press(&[SAVE]);
  lab.stage.wait("the question", |stage| stage.shows("log-ask"));
  let asked = lab.stage.label("log-ask").unwrap();
  assert!(asked.starts_with("Mako cannot tell two entries apart. "), "{asked}");
  lab.stage.save("entry-twins");
  lab.stage.click("log-go-on");
  assert_eq!(text(&mut lab), "Very New fan");
  assert_eq!(lab.log(), twins);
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
  assert!(!lab.stage.shows("log-error"));
  let error = lab.stage.label("log-day-error").unwrap();
  assert_eq!(error, "Mako cannot read this date. Pick a day, such as 27 Dec 2026.");
  let tomorrow = days_from_today(1);
  lab
    .stage
    .press(&[if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }]);
  lab.stage.write(&tomorrow.strftime("%-d %b %Y").to_string());
  lab.stage.press(&[SAVE]);
  assert!(
    lab
      .stage
      .label("log-day-error")
      .unwrap()
      .starts_with("That day has not come yet.")
  );
  lab.stage.turn_theme(Mode::Light);
  lab.stage.save("entry-error");
}

#[test]
fn it_says_when_another_mako_moved_an_entry() {
  let log = |days_ago: i64| {
    format!(
      "# Change log of box\n\n<!-- mako log 1 -->\n\n## {}\n\n### You wrote\n\n<!-- mako you-000001 -->\n\nNew fan\n{OLD}",
      days_from_today(-days_ago)
    )
  };
  for keeps_mine in [true, false] {
    let mut lab = lab(1200.0, &log(1));
    lab.stage.click("log edit you-000001");
    set_day(&mut lab, &day(3));
    lab.write_log(&log(5));
    lab.stage.press(&[SAVE]);
    lab.stage.wait("the question", |stage| stage.shows("log-ask"));
    let asked = lab.stage.label("log-ask").unwrap();
    assert!(
      asked.starts_with("This entry moved to another day while you were writing. Another Mako moved it to "),
      "{asked}"
    );
    assert!(
      asked.ends_with(" Mako changed nothing. Pick which day and text to keep."),
      "{asked}"
    );
    assert_eq!(lab.log(), log(5));
    lab.stage.save("entry-moved");
    lab.stage.click(if keeps_mine { "log-mine" } else { "log-theirs" });
    wait_for_form(&mut lab, false);
    assert_eq!(lab.log(), log(if keeps_mine { 3 } else { 5 }));
    // The words are the same, so none are left over.
    let files = std::fs::read_dir(lab.docs.path().join("box")).unwrap().flatten();
    assert_eq!(
      files
        .filter(|file| file.file_name().to_str().unwrap().contains("not kept"))
        .count(),
      0
    );
  }
  let mut lab = lab(1200.0, &log(1));
  lab.write_log(&log(5));
  lab.stage.click("log delete you-000001");
  lab.stage.wait("the reason", |stage| {
    stage
      .label("log-said")
      .is_some_and(|line| line.ends_with(" outside Mako, so it was not deleted."))
  });
  assert_eq!(lab.log(), log(5));
}

#[test]
fn it_says_when_the_file_changes_at_each_try() {
  let mut lab = lab(1200.0, &sample());
  lab.stage.press(&["w"]);
  lab.stage.write("New fan");
  let mako = lab.stage.mako.clone();
  lab.stage.cx.update(|cx| {
    mako.update(cx, |mako, cx| {
      mako.docs.fail_entry(mako_docs::Problem::Busy("log.md".into()));
      cx.notify();
    });
  });
  lab.stage.draw();
  lab.stage.save("entry-busy");
  assert_eq!(
    lab.stage.label("log-ask").unwrap(),
    "Your entry was not saved: log.md changes each time that Mako tries. Another program writes to the file again and \
     again. Mako changed nothing in it. Your text is still here. Wait until that program is done, then try again."
  );
  assert_eq!(text(&mut lab), "New fan");
  lab.stage.click("log-again");
  lab.stage.wait("the entry", |stage| !stage.shows("log-ask"));
  assert!(lab.log().contains("New fan"));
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
