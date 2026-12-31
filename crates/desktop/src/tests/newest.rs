use mako_stand_in::{Fault, Releases};
use mako_updater::Updater;
use pretty_assertions::assert_eq;

use super::*;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

pub(super) struct Lab {
  pub(super) releases: Releases,
  pub(super) stage: Stage,
}

impl Lab {
  pub(super) fn open(releases: Releases) -> Self {
    // A build with no key, so nothing installs. Windows checks only for a program that is in a folder.
    let updater = Updater::custom(releases.manifest(), "", "folder/mako");
    let stage = Stage::with_updates(size(px(1360.0), px(2400.0)), Vec::new(), Updates::with(updater));
    let mut lab = Self {
      releases,
      stage,
    };
    lab.stage.cx.allow_parking();
    lab.stage.press(&["o"]);
    lab.stage.turn_options(OptionsPage::Updates);
    lab
  }

  /// Opens a Mako that checks at once, at a time when this version is the newest.
  fn new(version: &str) -> Self {
    let releases = Releases::start();
    releases.offer_app(version, "", b"new", Fault::None);
    Self::open(releases)
  }

  /// Lets Mako look again as it does once an hour, when this much time has passed since its last check.
  pub(super) fn after(&mut self, milliseconds: i64) {
    let mako = self.stage.mako.clone();
    self.stage.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.updates.checked_at = mako.updates.checked_at.map(|at| at - milliseconds);
        mako.check_daily(cx);
      });
    });
    self.stage.draw();
  }

  pub(super) fn until_newest(&mut self, version: &str) {
    self.until(version, |lab| lab.newest().as_deref() == Some(version));
  }

  fn newest(&mut self) -> Option<String> {
    self.stage.read(|mako| mako.updates.newest().map(ToOwned::to_owned))
  }

  fn turn(&mut self, state: &str) {
    // The update banner can put this row below the window.
    self.stage.press(&["end"]);
    self
      .stage
      .click(SharedString::from(format!("Check for updates automatically: {state}")));
  }

  fn until(&mut self, what: &str, is_done: impl Fn(&mut Self) -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !is_done(self) {
      assert!(std::time::Instant::now() < deadline, "{what}");
      self.stage.draw();
      std::thread::sleep(Duration::from_millis(10));
    }
  }
}

#[test]
fn it_goes_on_learning_while_an_update_of_its_own_waits() {
  let mut lab = Lab::new("99.9.9");
  lab.stage.wait_for_update("Version 99.9.9 is available");
  lab.stage.click("banner: Later");
  assert!(lab.stage.shows("update-chip"));
  lab.releases.offer_app("99.9.10", "", b"new", Fault::None);
  lab.after(DAY_MS - 60_000);
  assert_eq!(lab.releases.checks(), 1);
  lab.after(60_000);
  lab.until_newest("99.9.10");
  // Its own update is as it was.
  lab.stage.wait_for_update("Version 99.9.9 is available");
  assert!(lab.stage.shows("update-chip"));
  assert_eq!(lab.releases.checks(), 2);
}

#[test]
fn it_keeps_the_last_version_when_a_check_fails() {
  let mut lab = Lab::new(Updater::VERSION);
  lab.until_newest(Updater::VERSION);
  // The next version of the manifest is no version at all.
  lab.releases.offer_app("broken", "", b"new", Fault::None);
  lab.after(DAY_MS);
  lab.stage.wait_for_update("Mako cannot check for updates");
  assert_eq!(lab.newest().as_deref(), Some(Updater::VERSION));

  let mut lab = Lab::open(Releases::start());
  lab.stage.wait_for_update("Mako cannot check for updates");
  assert_eq!(lab.newest(), None);
}

#[test]
fn it_knows_nothing_while_the_check_is_off() {
  let mut lab = Lab::new(Updater::VERSION);
  lab.until_newest(Updater::VERSION);
  lab.turn("Off");
  assert_eq!(lab.newest(), None);
  lab.after(DAY_MS);
  assert_eq!(lab.releases.checks(), 1);
  // The button still works for Mako itself.
  lab.releases.offer_app("99.9.9", "", b"new", Fault::None);
  lab.stage.click("options: Check now");
  lab.stage.wait_for_update("Version 99.9.9 is available");
  assert_eq!(lab.newest(), None);
  lab.turn("On");
  lab.until_newest("99.9.9");
}

#[test]
fn it_learns_a_version_that_has_no_file_for_this_system() {
  let releases = Releases::start();
  releases.offer_app("99.9.9", "", b"new", Fault::MissingSystem);
  Lab::open(releases).until_newest("99.9.9");
}

#[test]
fn it_learns_the_newest_version_whatever_its_own_is() {
  // Newer, the same, and older, as for a build from the source.
  for version in ["99.9.9", Updater::VERSION, "26.1.1"] {
    let mut lab = Lab::new(version);
    lab.until_newest(version);
    let is_behind = |lab: &mut Lab, agent: &str| lab.stage.read(|mako| mako.updates.is_behind(agent));
    assert!(is_behind(&mut lab, "25.12.10"));
    assert!(!is_behind(&mut lab, version));
    assert!(!is_behind(&mut lab, "unknown"));
  }
}
