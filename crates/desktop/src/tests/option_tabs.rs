use mako_docs::Problem;
use mako_monitor::Docs;
use mako_stand_in::{Fault, Releases};
use pretty_assertions::assert_eq;

use super::*;
use crate::screens::docs_folder::Pick;

const PAGES: [(OptionsPage, &str); 5] = [
  (OptionsPage::General, "General"),
  (OptionsPage::Look, "Appearance"),
  (OptionsPage::Graphs, "Units and graphs"),
  (OptionsPage::Docs, "Docs and setup"),
  (OptionsPage::Updates, "Updates"),
];

fn tab(stage: &mut Stage, name: &str) -> String {
  stage.label(&format!("Options-tab-{name}")).unwrap()
}

#[test]
fn it_fits_each_tab_in_both_themes() {
  for width in [1000.0, 560.0] {
    let mut stage = Stage::with_size(width, 1500.0, hosts());
    stage.open(Screen::Options);
    for mode in [Mode::Dark, Mode::Light] {
      stage.turn_theme(mode);
      for (page, name) in PAGES {
        stage.turn_options(page);
        assert!(stage.area("Options-tabs").right() <= px(width));
        stage.save(&format!("option-tabs-{mode:?}-{width}-{name}"));
      }
    }
  }
}

#[test]
fn it_has_every_option_in_one_tab() {
  let options = [
    ("Redraw interval: 2s", OptionsPage::General),
    ("Update in the background: On", OptionsPage::General),
    ("Keep history for: 7d", OptionsPage::General),
    ("Vim keys: On", OptionsPage::General),
    ("Log level: Info", OptionsPage::General),
    ("Mode: Dark", OptionsPage::Look),
    ("theme_dark", OptionsPage::Look),
    ("theme_light", OptionsPage::Look),
    ("orb", OptionsPage::Look),
    ("font", OptionsPage::Look),
    ("Text size: 100%", OptionsPage::Look),
    ("Pixel titles: On", OptionsPage::Look),
    ("Clock: 24h", OptionsPage::Graphs),
    ("Temperature: K", OptionsPage::Graphs),
    ("Sizes: Base 2", OptionsPage::Graphs),
    ("Network rates in: Bits", OptionsPage::Graphs),
    ("Graph smoothing: High", OptionsPage::Graphs),
    ("Disk I/O scale: Auto", OptionsPage::Graphs),
    ("Network scale: Auto", OptionsPage::Graphs),
    ("network-maximum", OptionsPage::Graphs),
    ("reset-layout", OptionsPage::Graphs),
    ("docs-pick", OptionsPage::Docs),
    ("setup-export", OptionsPage::Docs),
    ("setup-import", OptionsPage::Docs),
    ("Check for updates automatically: On", OptionsPage::Updates),
    ("When a Mako update is found: Ask me", OptionsPage::Updates),
  ];
  let mut stage = super::setup::options();
  for (page, name) in PAGES {
    stage.click(SharedString::from(format!("Options-tab-{name}")));
    assert_eq!(stage.read(|mako| mako.options.tabs.chosen()), page);
    for (option, place) in options {
      assert_eq!(stage.shows(option), place == page, "{option} on {name}");
    }
  }
}

#[test]
fn it_keeps_the_last_tab_and_a_question_there() {
  let mut stage = super::setup::options();
  stage.click("setup-import");
  let mako = stage.mako.clone();
  stage
    .cx
    .update_window(stage.window, |_, window, cx| {
      mako.update(cx, |mako, cx| mako.take_import(Pick::NoWindow, window, cx));
    })
    .unwrap();
  stage.draw();
  assert!(stage.shows("import-read"));
  stage.click("Options-tab-General");
  assert!(!stage.shows("import-read"));
  stage.press(&["left", "right", "end", "left"]);
  assert_eq!(stage.read(|mako| mako.options.tabs.chosen()), OptionsPage::Docs);
  assert!(stage.shows("import-read"));
  stage.turn_options(OptionsPage::Graphs);
  // Escape leaves the page and not the question that nobody sees.
  stage.press(&["escape"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Overview);
  stage.press(&["o"]);
  assert_eq!(stage.read(|mako| mako.options.tabs.chosen()), OptionsPage::Graphs);
}

#[test]
fn it_marks_docs_and_setup() {
  let mut stage = super::setup::options();
  stage.turn_options(OptionsPage::General);
  assert_eq!(tab(&mut stage, "Docs and setup"), "Docs and setup");
  super::setup::waiting(&mut stage);
  assert_eq!(tab(&mut stage, "Docs and setup"), "Docs and setup, needs you");
  stage.save("option-tabs-needs-you");
  stage.show_docs(
    "/srv/docs",
    Docs {
      problem: Some(Problem::Full),
      ..Docs::default()
    },
  );
  assert_eq!(tab(&mut stage, "Docs and setup"), "Docs and setup, needs a look");
}

#[test]
fn it_marks_an_update_that_waits() {
  let releases = Releases::start();
  releases.offer_app("99.9.9", "", b"new", Fault::None);
  let mut lab = newest::Lab::open(releases);
  lab.stage.turn_options(OptionsPage::General);
  lab
    .stage
    .wait("no mark", |stage| tab(stage, "Updates") == "Updates, an update waits");
  lab.stage.click("banner: Later");
  assert_eq!(tab(&mut lab.stage, "Updates"), "Updates, an update waits");
}
