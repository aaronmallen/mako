use gpui_kit::{
  AnyElement, App as Window_, FocusHandle, Focusable, IntoElement, ParentElement, Role,
  component::input::{Input, InputState},
  div,
};
use mako_model::{
  ChangeResult, CheckError, Destination, Edit, EditRefusal, Fate, Field, Item, ItemEdit, Problem, Saved, Service,
  ShownItem, Watching,
};
use mako_monitor::daemon::way::{
  Answer,
  stand_in::{Reaction, StandIn},
};
use pretty_assertions::assert_eq;
use tokio::runtime::Runtime;

use super::{
  alerts::{id, watching},
  *,
};
use crate::{
  screens::alerts::form::{Base, Fields, Form, Part},
  secret_field::{SecretField, SecretState, secret_input},
};

const MARK: &str = "00MARKED00";

/// A made-up form with one plain field and one secret.
#[derive(Clone)]
struct Sample {
  error: Entity<Option<String>>,
  is_locked: Entity<bool>,
  name: Entity<InputState>,
  secret: Entity<SecretField>,
  was: String,
}

impl Fields for Sample {
  fn compare(&self, theirs: &ShownItem, cx: &Window_) -> Option<[String; 2]> {
    let ShownItem::Destination(theirs) = theirs else {
      return None;
    };
    let has_secret = self.secret.read(cx).state() == SecretState::Typed;
    let mine = self.name.read(cx).value().to_string();
    (!has_secret).then(|| [mine, theirs.value().name().clone()])
  }

  fn edit(&mut self, base: Base, cx: &mut Window_) -> Option<Edit> {
    let name = self.name.read(cx).value();
    let is_empty = name.is_empty();
    self
      .error
      .update(cx, |error, _| *error = is_empty.then(|| "Type a name.".to_owned()));
    let address = self.secret.read(cx).secret();
    let value = Destination::new(
      &name,
      Service::Discord {
        address,
      },
    );
    (!is_empty).then(|| {
      Edit::Destination(match base {
        Some((id, version)) => ItemEdit::Replace {
          id,
          value,
          version,
        },
        None => ItemEdit::Add(value),
      })
    })
  }

  fn forget_secret(&mut self, cx: &mut Window_) -> bool {
    self.secret.update(cx, |secret, cx| {
      let was_typed = secret.state() == SecretState::Typed;
      secret.clear(cx);
      was_typed
    })
  }

  fn has_changed(&self, cx: &Window_) -> bool {
    self.name.read(cx).value() != self.was || self.secret.read(cx).state() == SecretState::Typed
  }

  fn item(&self) -> String {
    "the sample".into()
  }

  fn render(&self, mako: &Mako, window: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Mako>) -> AnyElement {
    div()
      .child(Input::new(&self.name).disabled(*self.is_locked.read(cx)))
      .children(self.error.read(cx).clone())
      .child(secret_input(
        &self.secret,
        "Address".into(),
        "".into(),
        &mako.palette,
        window,
        cx,
      ))
      .into_any_element()
  }

  fn set_locked(&mut self, is_locked: bool, cx: &mut Window_) {
    self.is_locked.update(cx, |locked, _| *locked = is_locked);
    self.secret.update(cx, |secret, cx| secret.set_locked(is_locked, cx));
  }

  fn show_error(&mut self, error: CheckError, cx: &mut Window_) {
    self.error.update(cx, |shown, _| *shown = Some(error.to_string()));
  }

  fn start(&self, cx: &Window_) -> FocusHandle {
    self.name.focus_handle(cx)
  }
}

/// Mako on the Alerts page, with a watcher.
struct Lab {
  _folder: tempfile::TempDir,
  _runtime: Runtime,
  stage: Stage,
  watcher: StandIn,
}

impl Lab {
  fn new(width: f32) -> Self {
    let runtime = Runtime::new().unwrap();
    let mut stage = Stage::with_size(width, 1500.0, hosts());
    stage.cx.allow_parking();
    let folder = tempfile::tempdir().unwrap();
    let watcher = runtime.block_on(StandIn::start(folder.path()));
    stage
      .monitor
      .follow_watcher(folder.path().to_path_buf(), Box::new(|| Ok(())));
    stage.open(Screen::Alerts);
    let mut lab = Self {
      _folder: folder,
      _runtime: runtime,
      stage,
      watcher,
    };
    lab.connect(1);
    lab
  }

  /// What the box above the buttons says, once it starts with these words.
  fn box_says(&mut self, words: &str) -> String {
    self.pass("the box did not come", |stage| {
      stage
        .label("alert-form-notice")
        .is_some_and(|label| label.starts_with(words))
    });
    let notice = self.stage.find("alert-form-notice".into()).unwrap();
    assert_eq!((notice.role(), notice.focused()), (Some(Role::Alert), Some(true)));
    notice.label().unwrap().to_owned()
  }

  /// Waits until Mako asked for reports so many times, then shows the setup.
  fn connect(&mut self, times: usize) {
    let watcher = &self.watcher;
    self
      .stage
      .wait("Mako did not ask", |_| asked(watcher, "\"follow\"") == times);
    self.show(watching());
    self.pass("the setup did not come", |stage| stage.shows("open-alerts-count"));
  }

  /// Opens the made-up form for an item, or for a new one, and types a name.
  fn open(&mut self, base: Base) -> Sample {
    let mako = self.stage.mako.clone();
    let window = self.stage.window;
    let sample = self.stage.cx.update_window(window, |_, window, cx| {
      let sample = Sample {
        error: cx.new(|_| None),
        is_locked: cx.new(|_| false),
        name: cx.new(|cx| InputState::new(window, cx).default_value("Home")),
        secret: cx.new(|cx| SecretField::new(base.is_some(), cx)),
        was: "Home".into(),
      };
      mako.update(cx, |mako, cx| {
        let opener = mako.alerts.title().clone();
        let form = Form::new(Part::Destinations, base, sample.clone(), &opener, cx);
        mako.open_alert_form(form, window, cx);
      });
      sample
    });
    let sample = sample.unwrap();
    self.stage.draw();
    assert!(self.stage.shows("alert-form"));
    sample
  }

  /// Lets time pass as the window sees it until this is so.
  fn pass(&mut self, why: &str, mut is_so: impl FnMut(&mut Stage) -> bool) {
    self.stage.wait(why, |stage| {
      stage.cx.advance_clock(Duration::from_millis(500));
      stage.draw();
      is_so(stage)
    });
  }

  /// Lets the watcher answer each change with this.
  fn say(&self, answer: Answer) {
    self.watcher.script().reaction = Reaction::Say(answer);
  }

  /// How many changes went out.
  fn sent(&self) -> usize {
    asked(&self.watcher, "\"type\":\"change\"")
  }

  fn show(&self, watching: Watching) {
    self
      .watcher
      .show(mako_model::WatcherReport::Watching(Box::new(watching)));
  }

  fn status(&mut self) -> String {
    self.stage.label("alert-form-status").unwrap()
  }

  fn type_name(&mut self, sample: &Sample, text: &str) {
    let window = self.stage.window;
    self
      .stage
      .cx
      .update_window(window, |_, window, cx| {
        sample.name.update(cx, |name, cx| name.set_value(text, window, cx));
      })
      .unwrap();
    self.stage.draw();
  }

  fn type_secret(&mut self, sample: &Sample) {
    let window = self.stage.window;
    let focus = self.stage.cx.update(|cx| sample.secret.focus_handle(cx));
    self
      .stage
      .cx
      .update_window(window, |_, window, cx| {
        window.focus(&focus, cx);
        window.render_frame(cx);
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(MARK.into()));
      })
      .unwrap();
    self.stage.press(&["ctrl-v"]);
    let state = self.stage.cx.update(|cx| sample.secret.read(cx).state());
    assert_eq!(state, SecretState::Typed);
  }
}

fn asked(watcher: &StandIn, word: &str) -> usize {
  let script = watcher.script();
  script.heard.iter().filter(|heard| heard.contains(word)).count()
}

fn refused(why: EditRefusal) -> Answer {
  Answer::Changed {
    result: Some(ChangeResult::Refused(why)),
  }
}

fn saved(version: u64) -> Answer {
  Answer::Changed {
    result: Some(ChangeResult::Saved(Saved {
      item: id(10),
      version: Some(version),
    })),
  }
}

/// The destination of the setup under another name, as another Mako saved it.
fn theirs(version: u64) -> ShownItem {
  let ShownItem::Destination(item) = watching().setup.item(id(10)).unwrap() else {
    panic!("this is a destination");
  };
  let mut item = serde_json::to_value(&item).unwrap();
  item["version"] = version.into();
  item["value"]["name"] = "House".into();
  let item: Item<mako_model::ShownDestination> = serde_json::from_value(item).unwrap();
  ShownItem::Destination(item)
}

#[test]
fn it_saves_once_and_closes() {
  let mut lab = Lab::new(1360.0);
  let sample = lab.open(Some((id(10), 1)));
  assert_eq!(lab.status(), "No changes");
  lab.stage.click("alert-form-save");
  lab.type_name(&sample, "");
  assert_eq!(lab.status(), "Not saved yet");
  lab.stage.click("alert-form-save");
  assert_eq!(
    lab.stage.cx.update(|cx| sample.error.read(cx).clone()).unwrap(),
    "Type a name."
  );
  assert_eq!(lab.sent(), 0);
  lab.type_name(&sample, "Flat");
  lab.type_secret(&sample);
  lab.watcher.script().reaction = Reaction::Silent;
  lab.stage.save("form-changed");
  lab.stage.click("alert-form-save");
  assert!(lab.status().starts_with("Saving. This can take up to 10 seconds."));
  lab.stage.save("form-saving");
  lab.stage.click("alert-form-save");
  lab.stage.click("alert-form-cancel");
  let watcher = &lab.watcher;
  lab.stage.wait("nothing went out", |_| asked(watcher, MARK) == 1);
  assert!(lab.stage.shows("alert-form"));
  assert_eq!(lab.sent(), 1);

  let mut lab = Lab::new(1360.0);
  let sample = lab.open(Some((id(10), 1)));
  lab.type_name(&sample, "Flat");
  lab.say(saved(1));
  lab.stage.click("alert-form-save");
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  assert_eq!(lab.stage.find("alerts-title".into()).unwrap().focused(), Some(true));
}

#[test]
fn it_asks_before_it_drops_what_was_typed() {
  let mut lab = Lab::new(1360.0);
  let sample = lab.open(None);
  lab.type_name(&sample, "Flat");
  lab.stage.click("alert-form-cancel");
  lab.box_says("Discard what you typed?");
  lab.stage.save("form-discard");
  lab.stage.click("notice-Keep editing");
  assert!(!lab.stage.shows("alert-form-notice"));
  lab.type_name(&sample, "Home");
  lab.stage.click("alert-form-cancel");
  assert!(!lab.stage.shows("alert-form"));
}

#[test]
fn it_says_why_the_watcher_did_not_save() {
  let mut lab = Lab::new(1360.0);
  let sample = lab.open(Some((id(10), 1)));
  lab.type_name(&sample, "Flat");
  lab.say(refused(EditRefusal::CannotWrite));
  lab.stage.click("alert-form-save");
  lab.box_says("The watcher could not write its file. The disk may be full.");
  lab.say(refused(EditRefusal::Check(CheckError::new(
    Field::Name,
    Problem::Taken,
  ))));
  lab.stage.click("notice-Save again");
  let said = lab.box_says("The watcher refused this change.");
  assert!(said.contains("another one has this already"), "{said}");
  assert!(lab.stage.cx.update(|cx| sample.error.read(cx).is_some()));
  lab.say(refused(EditRefusal::Moved(None)));
  lab.stage.click("alert-form-save");
  lab.box_says("Another Mako removed the sample while this form was open.");
  lab.say(saved(1));
  lab.stage.click("notice-Save mine as new");
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  assert_eq!(asked(&lab.watcher, "\"add\""), 1);
}

#[test]
fn it_shows_both_sides_of_a_clash() {
  for width in [560.0, 1360.0] {
    let mut lab = Lab::new(width);
    let sample = lab.open(Some((id(10), 1)));
    lab.type_name(&sample, "Flat");
    lab.say(refused(EditRefusal::Moved(Some(theirs(7)))));
    lab.stage.click("alert-form-save");
    lab.box_says("Another Mako changed the sample while this form was open. Nothing was saved. Pick which one stands.");
    let panes = [0_usize, 1].map(|index| {
      let id = gpui_kit::ElementId::from(("notice-pane", index));
      let pane = lab
        .stage
        .cx
        .update_window(lab.stage.window, |_, window, _| window.try_find(id));
      pane.unwrap().unwrap().label().unwrap().to_owned()
    });
    assert_eq!(panes, ["Yours, not saved: Flat", "On the watcher now: House"]);
    if width < 600.0 {
      lab.stage.turn_theme(Mode::Light);
    }
    lab.stage.save(&format!("form-clash-{width}"));
    let right = lab.stage.find("alert-form-notice".into()).unwrap().bounds().right();
    assert!(right <= px(width));
    lab.say(saved(1));
    lab.stage.click("notice-Keep mine");
    lab.pass("the form stays", |stage| !stage.shows("alert-form"));
    assert_eq!(asked(&lab.watcher, "\"version\":7"), 1);
  }

  let mut lab = Lab::new(1360.0);
  let sample = lab.open(None);
  lab.type_name(&sample, "Flat");
  lab.type_secret(&sample);
  lab.say(refused(EditRefusal::Moved(Some(theirs(7)))));
  lab.stage.click("alert-form-save");
  let said = lab.box_says("Another Mako set the sample first.");
  assert!(said.ends_with("It cannot be shown."), "{said}");
  lab.stage.click("notice-Keep theirs");
  assert!(!lab.stage.shows("alert-form"));
}

#[test]
fn it_finds_out_what_became_of_a_change_whose_answer_got_lost() {
  let moved_on = Saved {
    item: id(11),
    version: Some(1),
  };
  for (fate, words) in [
    (
      Fate::NotKnown {
        changes: 1,
      },
      "The watcher says: not saved. Your text is still here.",
    ),
    (
      Fate::Saved {
        has_moved_on: true,
        saved: moved_on,
      },
      "Saved, but another Mako changed it since.",
    ),
  ] {
    let mut lab = Lab::new(1360.0);
    let sample = lab.open(Some((id(10), 1)));
    lab.type_name(&sample, "Flat");
    lab.type_secret(&sample);
    lab.watcher.script().reaction = Reaction::Silent;
    lab.stage.click("alert-form-save");
    let watcher = &lab.watcher;
    lab.stage.wait("nothing went out", |_| asked(watcher, MARK) == 1);
    lab.watcher.leave();
    lab.box_says("The watcher did not answer. Your change may or may not be saved.");
    assert_eq!(lab.status(), "Not known yet whether this is saved");
    lab.stage.save("form-no-answer");
    // Until the test is ready, the watcher does not know yet.
    lab.say(Answer::Fate {
      fate: Fate::NotRunning,
    });
    lab.watcher.come_back();
    lab.connect(2);
    lab.say(Answer::Fate {
      fate,
    });
    lab.stage.click("notice-Ask now");
    lab.box_says(words);
    assert_eq!(asked(&lab.watcher, MARK), 1);
  }
}

#[test]
fn it_keeps_what_was_typed_while_the_watcher_is_away() {
  let mut lab = Lab::new(1360.0);
  let sample = lab.open(Some((id(10), 1)));
  lab.type_name(&sample, "Flat");
  lab.type_secret(&sample);
  let mut other = watching();
  other.setup.rules.clear();
  lab.show(other);
  lab.pass("the setup did not change", |stage| {
    stage.label("watcher-fact-Rules").as_deref() == Some("Rules: None yet")
  });
  assert!(!lab.stage.shows("alert-form-notice"));

  let secret = |lab: &mut Lab| lab.stage.cx.update(|cx| sample.secret.read(cx).state());
  lab.watcher.leave();
  lab.pass("the box did not come", |stage| {
    let label = stage.label("alert-form-notice");
    label.is_some_and(|label| label.starts_with("Mako cannot reach the watcher"))
  });
  assert_eq!(secret(&mut lab), SecretState::Typed);
  lab.stage.save("form-away");
  lab.stage.click("alert-form-save");
  assert_eq!(lab.sent(), 0);
  lab.watcher.come_back();
  lab.connect(2);
  lab.pass("the box stays", |stage| !stage.shows("alert-form-notice"));
  assert_eq!(secret(&mut lab), SecretState::Typed);
}

#[test]
fn it_removes_after_a_second_press() {
  let mut lab = Lab::new(1360.0);
  lab.open(Some((id(10), 1)));
  let mako = lab.stage.mako.clone();
  lab.stage.cx.update(|cx| {
    mako.update(cx, |mako, cx| {
      mako.alerts.form = mako.alerts.form.take().map(Form::removing);
      cx.notify();
    });
  });
  lab.stage.draw();
  assert_eq!(lab.stage.label("alert-form-save").as_deref(), Some("Confirm: remove"));
  assert_eq!(lab.stage.label("alert-form-cancel").as_deref(), Some("Keep it"));
  lab.say(refused(EditRefusal::Moved(None)));
  lab.stage.click("alert-form-save");
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
}
