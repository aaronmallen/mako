//! What is new, in the banner: the notes of the release on offer, and the way to those of this version.

use gpui_kit::Role;
use mako_stand_in::{Fault, Releases};
use pretty_assertions::assert_eq;

use super::{alert_forms, change_log, newest, notes, *};
use crate::{news::News, screens::alerts::Page, widget::Opened};

const NOTES: &str = "### Added\n\n- **Graph style** draws each `line` as it is.\n- [The README](https://a.example/readme) \
                     has the steps, and [this](file:///etc/passwd) goes nowhere.\n\n![A picture](https://a.example/a.png)\n\n\
                     <img src=\"https://a.example/b.png\">\n\n```\nmako --version\n```\n";
const SEE: &str = "banner: See what’s new";

impl Stage {
  fn has_focus_on(&mut self, id: &str) -> bool {
    self.find(id.into()).is_some_and(|found| found.focused() == Some(true))
  }

  /// Whether the box of the notes has the keyboard.
  fn is_in_notes(&mut self) -> bool {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.read(cx).banner.notes.is_focused(window)
      })
      .unwrap()
  }

  /// How far the notes are scrolled down.
  fn notes_offset(&mut self) -> gpui_kit::Pixels {
    -self.read(|mako| mako.updates.notes_scroll.offset().y)
  }

  /// Makes this the first start of version 1.2.3.
  fn set_updated(&mut self, changelog: &str) {
    let mako = self.mako.clone();
    self
      .cx
      .update(|cx| mako.update(cx, |mako, _| mako.updates.set_updated()));
    self.show_news(News::read(changelog, "1.2.3"));
  }

  fn tab_until(&mut self, id: &str) {
    for _ in 0..60 {
      if self.has_focus_on(id) {
        return;
      }
      self.press(&["tab"]);
    }
    panic!("Tab never comes to {id}");
  }
}

fn changelog() -> String {
  format!(
    "## [1.2.3] - 2026-12-28\n\n### Fixed\n\n{}",
    "- Nothing stalls.\n".repeat(12)
  )
}

/// This many changes, the last of them with a link.
fn long(noun: &str, count: usize) -> String {
  let changes: String = (1..count)
    .map(|number| format!("- {noun} number {number} of this version, in one short sentence.\n"))
    .collect();
  format!("### Added\n\n{changes}- The [last](https://a.example/last) one.\n")
}

/// A Mako that was offered this version.
fn offered(version: &str, notes: &str) -> newest::Lab {
  let releases = Releases::start();
  releases.offer_app(version, notes, b"new", Fault::None);
  let mut lab = newest::Lab::open(releases);
  lab.stage.wait_for_update(&format!("Version {version} is available"));
  lab
}

/// Opens Help from the banner, and looks at where the user is then.
fn see_what_is_new(stage: &mut Stage) {
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Help);
  assert!(stage.has_focus_on("whats-new"));
  assert_eq!(stage.page_offset(), px(0.0));
  assert!(!stage.shows(SEE) && !stage.shows("banner: Dismiss"));
}

#[test]
fn it_asks_before_text_is_lost_on_the_way_to_what_is_new() {
  let mut lab = notes::Lab::new(1200.0, Some("Mine\n"));
  lab.stage.set_updated(&changelog());
  lab.stage.wait("the notes", |stage| stage.shows("edit-notes"));
  lab.stage.press(&["e"]);
  lab.stage.write("New ");
  lab.stage.click(SEE);
  lab.stage.wait("the question", |stage| stage.shows("notes-ask"));
  lab.stage.save("update-news-notes");
  lab.stage.click("notes-go-on");
  assert!(lab.stage.has_focus_on(SEE));
  assert!(lab.stage.read(|mako| mako.docs.is_editing()));
  lab.stage.click(SEE);
  lab.stage.click("notes-save-first");
  lab
    .stage
    .wait("Help", |stage| stage.read(|mako| mako.screen == Screen::Help));
  see_what_is_new(&mut lab.stage);
  let file = std::fs::read_to_string(lab.docs.path().join("box/notes.md")).unwrap();
  assert_eq!(file, "New Mine\n");

  let mut lab = change_log::lab(1200.0, &change_log::sample());
  lab.stage.set_updated(&changelog());
  lab.stage.press(&["w"]);
  lab.stage.write("New fan");
  lab.stage.click(SEE);
  assert!(lab.stage.shows("log-ask"));
  // The folder is away, so the save fails.
  let away = lab.docs.path().with_extension("away");
  std::fs::rename(lab.docs.path(), &away).unwrap();
  lab.stage.click("log-save-first");
  lab.stage.wait("the reason", |stage| stage.shows("log-again"));
  std::fs::rename(&away, lab.docs.path()).unwrap();
  lab.stage.click("log-go-on");
  assert!(lab.stage.has_focus_on(SEE));
  let field = lab.stage.read(|mako| mako.docs.entry_field()).unwrap();
  assert_eq!(lab.stage.cx.update(|cx| field.read(cx).value()), "New fan");
  lab.stage.click(SEE);
  lab.stage.click("log-discard");
  see_what_is_new(&mut lab.stage);

  let mut lab = alert_forms::Lab::new(1360.0);
  lab.stage.set_updated(&changelog());
  lab.stage.turn_to(Page::Rules);
  lab.stage.click("rules-add");
  lab.stage.write("Hot");
  lab.stage.click(SEE);
  lab.box_says("This change is not saved");
  lab.stage.click("notice-Keep editing");
  assert!(lab.stage.has_focus_on(SEE) && lab.stage.shows("alert-form"));
  lab.stage.click(SEE);
  lab.stage.click("notice-Discard");
  see_what_is_new(&mut lab.stage);
}

#[test]
fn it_draws_the_notes_and_opens_only_pages() {
  let mut lab = offered("99.9.9", NOTES);
  let stage = &mut lab.stage;
  assert_eq!(stage.find("update-title".into()).unwrap().role(), Some(Role::Status));
  assert!(!stage.shows("update-notes"));
  stage.click("banner: What’s new");
  let notes = stage.find("update-notes".into()).unwrap();
  assert_eq!(
    (notes.role(), notes.label()),
    (Some(Role::Region), Some("What is new in Mako 99.9.9"))
  );
  assert_eq!(stage.label("update-note 0").as_deref(), Some("Added"));
  assert_eq!(
    stage.label("update-note 1.0.0").as_deref(),
    Some("Graph style draws each line as it is.")
  );
  let picture = stage.label("update-note 2").unwrap();
  assert!(picture.starts_with("Picture: A picture."), "{picture}");
  let html = stage.label("update-note 3").unwrap();
  assert!(html.starts_with("Raw HTML shows as text"), "{html}");
  stage.click("update-note 4 copy");
  let copied = stage
    .cx
    .update(|cx| cx.read_from_clipboard())
    .and_then(|item| item.text());
  assert_eq!(copied.as_deref(), Some("mako --version"));
  stage.click("update-note 1.1.0 link 0");
  stage.click("update-note 1.1.0 link 2");
  let opened = stage.cx.update(|cx| cx.global::<Opened>().0.clone());
  assert_eq!(opened, ["https://a.example/readme"]);
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    stage.turn_theme(mode);
    stage.save(&format!("update-notes-{name}"));
  }
}

#[test]
fn it_fits_the_banner_with_wide_and_narrow_text() {
  let mut lab = offered("99.9.9", &long("A new thing", 50));
  let stage = &mut lab.stage;
  for width in [560.0, 1360.0] {
    stage.resize(width, 1200.0);
    for name in [crate::widget::PIXEL_FONT, crate::widget::TEXT_FONT] {
      for scale in [0.85, 1.5] {
        stage.fit_text(name, false, scale);
        for id in ["update-title", "banner: What’s new", "banner: Later"] {
          let bounds = stage.area(id);
          assert!(
            bounds.left() >= px(0.0) && bounds.right() <= px(width),
            "{name} {scale} {id}: {bounds:?}"
          );
        }
        stage.capture(&format!("banner-{width}-{name}-{scale}"));
        stage.resize(width, 400.0);
        assert!(stage.read(|mako| mako.scroll.bounds().size.height) > px(0.0));
        stage.resize(width, 1200.0);
      }
    }
  }
}

#[test]
fn it_keeps_the_notes_as_they_are_until_somebody_checks() {
  let mut lab = offered("99.9.9", &long("A thing", 50));
  lab.stage.click("banner: What’s new");
  let middle = lab.stage.center("update-notes".into());
  lab.stage.turn_wheel(middle, -200.0);
  assert_eq!(lab.stage.notes_offset(), px(200.0));
  lab
    .releases
    .offer_app("99.9.10", "A line with no heading.", b"new", Fault::None);
  lab.after(24 * 60 * 60 * 1000);
  lab.until_newest("99.9.10");
  assert_eq!(lab.stage.notes_offset(), px(200.0));
  assert_eq!(
    lab.stage.label("update-notes").as_deref(),
    Some("What is new in Mako 99.9.9")
  );
  // The wheel at the end of the notes leaves the page where it is.
  lab.stage.resize(1360.0, 700.0);
  let middle = lab.stage.center("update-notes".into());
  lab.stage.turn_wheel(middle, -9000.0);
  lab.stage.turn_wheel(middle, -100.0);
  assert_eq!(lab.stage.page_offset(), px(0.0));
  lab.stage.resize(1360.0, 3500.0);
  lab.stage.click("options: Check now");
  lab.stage.wait_for_update("Version 99.9.10 is available");
  assert!(!lab.stage.shows("update-notes"));
  lab.stage.click("banner: What’s new");
  assert_eq!(
    (lab.stage.label("update-note 0").as_deref(), lab.stage.notes_offset()),
    (Some("A line with no heading."), px(0.0))
  );
  // The same release again, and one with no notes.
  lab.stage.click("options: Check now");
  lab.stage.wait_for_update("Version 99.9.10 is available");
  assert!(!lab.stage.shows("update-notes") && lab.stage.shows("banner: What’s new"));
  lab.releases.offer_app("99.9.11", " \n", b"new", Fault::None);
  lab.stage.click("options: Check now");
  lab.stage.wait_for_update("Version 99.9.11 is available");
  assert!(!lab.stage.shows("banner: What’s new"));
}

#[test]
fn it_leads_to_what_is_new_in_this_version() {
  let mut stage = Stage::new(hosts());
  stage.set_updated(&changelog());
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    stage.turn_theme(mode);
    stage.save(&format!("update-news-{name}"));
  }
  stage.click(SEE);
  see_what_is_new(&mut stage);
  stage.save("update-news-help");
  // Help is open already here, further down.
  stage.set_updated(&changelog());
  stage.resize(1360.0, 600.0);
  stage.press(&["end"]);
  assert!(stage.page_offset() > px(0.0));
  stage.tab_until(SEE);
  stage.press(&["enter"]);
  see_what_is_new(&mut stage);
  // A version with no entry has no button.
  stage.set_updated("");
  assert!(!stage.shows(SEE));
  stage.click("banner: Dismiss");
  assert!(!stage.shows("banner: Dismiss"));
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Help);
}

#[test]
fn it_reaches_the_end_of_long_notes_with_the_keyboard_alone() {
  let mut lab = offered("99.9.9", &long("A new thing", 50));
  let stage = &mut lab.stage;
  for (width, height) in [(1360.0, 600.0), (560.0, 600.0), (560.0, 400.0)] {
    stage.resize(width, height);
    stage.tab_until("banner: What’s new");
    stage.press(&["enter"]);
    stage.save(&format!("update-notes-{width}-{height}"));
    for id in [
      "banner: Open the release page",
      "banner: Hide notes",
      "banner: Later",
      "update-notes",
    ] {
      let area = stage.area(id);
      assert!(area.bottom() <= px(height), "{id} at {width} by {height}: {area:?}");
    }
    let page = stage.read(|mako| mako.scroll.bounds());
    assert!(page.size.height > px(0.0), "{width} by {height}: {page:?}");
    // "Later" comes first, then the notes.
    stage.press(&["tab", "tab"]);
    assert!(stage.is_in_notes());
    stage.save(&format!("update-notes-{width}-{height}-focus"));
    stage.press(&["down"]);
    assert_eq!((stage.notes_offset(), stage.page_offset()), (px(60.0), px(0.0)));
    stage.press(&["end"]);
    let (notes, last) = (stage.area("update-notes"), stage.area("update-note 1.49.0"));
    assert!(last.bottom() <= notes.bottom(), "{last:?} is under {notes:?}");
    stage.save(&format!("update-notes-{width}-{height}-end"));
    // The link in the last change is the next stop.
    stage.press(&["tab", "enter"]);
    let opened = stage.cx.update(|cx| cx.global::<Opened>().0.clone());
    assert_eq!(opened.last().map(String::as_str), Some("https://a.example/last"));
    stage.press(&["home"]);
    assert_eq!(stage.notes_offset(), px(0.0));
    stage.press(&["shift-tab", "shift-tab", "shift-tab"]);
    assert!(stage.has_focus_on("banner: Hide notes"));
    stage.press(&["enter"]);
    assert!(!stage.shows("update-notes"));
  }
  stage.tab_until("banner: What’s new");
  stage.press(&["enter"]);
  // "Later" comes right after the button that opened the notes.
  assert!(stage.has_focus_on("banner: Hide notes"));
  stage.press(&["tab", "enter"]);
  assert!(!stage.shows("update-notes") && !stage.shows("banner: Later"));
  stage.click("update-chip");
  assert!(stage.shows("banner: Later") && !stage.shows("update-notes"));
}

#[test]
fn it_tells_an_offer_from_the_version_that_runs() {
  let mut lab = offered("99.9.9", NOTES);
  let stage = &mut lab.stage;
  stage.set_updated(&changelog());
  assert!(!stage.shows(SEE));
  stage.click("banner: Later");
  assert!(stage.shows(SEE));
  assert_eq!(stage.label("update-chip").as_deref(), Some("Update Mako to 99.9.9"));
  stage.save("update-news-and-offer");
  stage.click("update-chip");
  stage.click("banner: What’s new");
  assert_eq!(
    stage.label("update-notes").as_deref(),
    Some("What is new in Mako 99.9.9")
  );
  stage.click("banner: Later");
  stage.click(SEE);
  see_what_is_new(stage);
  assert_eq!(
    stage.label("news-version").as_deref(),
    Some("Mako 1.2.3, the version you run, 2026-12-28")
  );
  assert!(stage.shows("update-chip"));
}
