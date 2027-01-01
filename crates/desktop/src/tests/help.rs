//! What Help says about the version that runs.

use gpui_kit::Role;
use pretty_assertions::assert_eq;

use super::*;
use crate::{news::News, ui::link::Opened};

impl Stage {
  /// Gives Help other changes than those of this build.
  pub(super) fn show_news(&mut self, news: Option<News>) {
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.help.news = news;
        cx.notify();
      });
    });
    self.draw();
  }
}

/// A changelog in which this version has this text.
fn made(text: &str) -> String {
  format!(
    "# Changelog\n\n## [Unreleased]\n\n- Not out yet.\n\n## [1.2.3] - 2026-12-28\n\n{text}\n## [1.2.2] - 2026-12-01\n\n- Old.\n"
  )
}

/// Fifty changes under three headings.
fn many() -> String {
  let changes = |noun: &str, count: usize| {
    (1..=count)
      .map(|number| format!("- {noun} number {number} of this version, in one short sentence.\n"))
      .collect::<String>()
  };
  format!(
    "### Added\n\n{}\n### Changed\n\n{}\n### Fixed\n\n{}",
    changes("A new thing", 15),
    changes("A change", 13),
    changes("A fix", 22)
  )
}

/// Opens Help of a Mako at version 1.2.3.
fn open(width: f32, height: f32, changelog: &str) -> Stage {
  let mut stage = Stage::with_size(width, height, Vec::new());
  let news = News::read(changelog, "1.2.3");
  stage.show_news(news);
  stage.press(&["?"]);
  stage
}

#[test]
fn it_leaves_out_a_version_with_no_changes() {
  let mut stage = open(1360.0, 1330.0, &made("### Fixed\n"));
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Help);
  for id in ["whats-new", "news-version", "news 0", "all-versions"] {
    assert!(!stage.shows(id), "{id}");
  }
  stage.save("news-none");
}

#[test]
fn it_says_what_approval_opens() {
  let mut stage = open(560.0, 2000.0, &made(""));
  let words = stage.label("source Agent").unwrap();
  for part in [
    "Without your approval it shows only the basics: CPU, GPU, memory, disk, network, load and temperatures.",
    "Approval opens its processes, hardware, software, containers, open ports and change log, faster readings, and \
     updates from Mako.",
    "On Servers, press “Not approved” in the row of the host, then “Ask for approval”, and run mako-agent approve on \
     the host.",
  ] {
    assert!(words.contains(part), "{words}");
  }
  stage.save("help-approval");
}

#[test]
fn it_shows_the_changes_of_the_version_that_runs() {
  let text = "### Added\n\n- To install the agent, run `curl -fsSL https://mako.aaronmallen.dev/install | sh`. [The \
              README](https://a.example/readme) has the steps.\n- Lookup lists every `container`.\n\n### Fixed\n\n- \
              Mako no longer asks twice.\n";
  let mut stage = open(1360.0, 1330.0, &made(text));
  let title = stage.find("whats-new".into()).unwrap();
  assert_eq!((title.role(), title.label()), (Some(Role::Heading), Some("What's New")));
  assert_eq!(
    stage.label("news-version").as_deref(),
    Some("Mako 1.2.3, the version you run, 2026-12-28")
  );
  assert_eq!(stage.label("news 0").as_deref(), Some("Added"));
  assert_eq!(
    stage.label("news 1.1.0").as_deref(),
    Some("Lookup lists every container.")
  );
  assert_eq!(stage.label("news 3.0.0").as_deref(), Some("Mako no longer asks twice."));
  assert!(!stage.shows("news 4") && !stage.shows("news-more"));
  let link = stage.find("all-versions".into()).unwrap();
  assert_eq!(
    (link.role(), link.label()),
    (Some(Role::Link), Some("All versions, opens in your browser"))
  );
  stage.click("all-versions");
  let opened = stage.cx.update(|cx| cx.global::<Opened>().0.clone());
  assert_eq!(
    opened,
    ["https://aaronmallen.dev/aaron/mako/src/branch/main/CHANGELOG.md"]
  );
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    stage.turn_theme(mode);
    stage.save(&format!("news-{name}"));
  }
  stage.resize(560.0, 1330.0);
  stage.save("news-narrow");
}

#[test]
fn it_shows_the_first_of_many_changes_until_told_otherwise() {
  let mut stage = open(1360.0, 1330.0, &made(&many()));
  assert_eq!(stage.label("news-more").as_deref(), Some("Show all 50 changes"));
  assert!(stage.shows("news 1.7.0") && !stage.shows("news 1.8.0") && !stage.shows("news 2"));
  stage.save("news-many");
  stage.click("news-more");
  assert_eq!(stage.label("news-more").as_deref(), Some("Show fewer"));
  assert!(stage.shows("news 1.14.0") && stage.shows("news 4"));
  stage.save("news-all");
  // The last key of the table is in reach.
  stage.press(&["end"]);
  stage.save("news-all-end");
  assert_eq!(
    stage.page_offset(),
    stage.read(|mako| mako.scroll.max_offset().y),
    "Help goes to its end"
  );
  stage.press(&["m", "?"]);
  assert_eq!(stage.label("news-more").as_deref(), Some("Show all 50 changes"));
  stage.resize(560.0, 1330.0);
  stage.save("news-many-narrow");
}
