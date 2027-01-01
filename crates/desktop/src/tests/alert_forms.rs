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
  screens::alerts::{
    Page,
    form::{Base, Fields, Form, Part},
  },
  secret_field::{SecretField, SecretState, secret_input},
};

pub(super) const MARK: &str = "00MARKED00";

/// Every way out of a form but its own Cancel, and what Mako notes when it goes there.
const WAYS: [(&str, &str); 10] = [
  ("tab", "screen"),
  ("page key", "screen"),
  ("other form", "form"),
  ("escape", "up"),
  ("close button", "close"),
  ("system close", "close"),
  ("q", "quit"),
  ("Quit", "quit"),
  ("restart", "restart"),
  ("import", "import"),
];

/// Mako on the Alerts page, with a watcher.
pub(super) struct Lab {
  _folder: tempfile::TempDir,
  _runtime: Runtime,
  pub(super) stage: Stage,
  pub(super) watcher: StandIn,
}

impl Lab {
  pub(super) fn new(width: f32) -> Self {
    Self::with_size(width, 3600.0)
  }

  pub(super) fn with_size(width: f32, height: f32) -> Self {
    let runtime = Runtime::new().unwrap();
    let mut stage = Stage::with_size(width, height, hosts());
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
  pub(super) fn box_says(&mut self, words: &str) -> String {
    self.pass("the box did not come", |stage| {
      stage
        .label("alert-form-notice")
        .is_some_and(|label| label.starts_with(words))
    });
    let notice = self.stage.find("alert-form-notice".into()).unwrap();
    // A question gives the keyboard to the answer that changes nothing, and other news takes it itself.
    let safe = [
      ("Discard what you typed?", "notice-Keep editing"),
      ("This change is not saved", "notice-Keep editing"),
      ("Not known yet whether this is saved", "notice-Stay"),
    ];
    let label = notice.label().unwrap();
    let (role, focused) = match safe.into_iter().find(|(title, _)| label.starts_with(title)) {
      Some((_, answer)) => (
        Role::AlertDialog,
        self.stage.find(answer.into()).and_then(|answer| answer.focused()),
      ),
      None => (Role::Alert, notice.focused()),
    };
    assert_eq!((notice.role(), focused), (Some(role), Some(true)));
    notice.label().unwrap().to_owned()
  }

  /// Lets time pass as the window sees it until this is so.
  pub(super) fn pass(&mut self, why: &str, mut is_so: impl FnMut(&mut Stage) -> bool) {
    self.stage.wait(why, |stage| {
      stage.cx.advance_clock(Duration::from_millis(500));
      stage.draw();
      is_so(stage)
    });
  }

  /// Puts a text in the place of the one in the field with the focus.
  pub(super) fn paste(&mut self, text: &str) {
    let window = self.stage.window;
    self
      .stage
      .cx
      .update_window(window, |_, _, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text.into()));
      })
      .unwrap();
    self.stage.press(&["ctrl-a", "ctrl-v"]);
  }

  /// Lets the watcher answer each change with this.
  pub(super) fn say(&self, answer: Answer) {
    self.watcher.script().reaction = Reaction::Say(answer);
  }

  /// Saves the form, and waits until the watcher heard it. The form goes once the watcher shows a setup with the change.
  pub(super) fn send(&mut self, answer: Answer) {
    let changes = self.sent();
    self.say(answer);
    self.stage.click("alert-form-save");
    let watcher = &self.watcher;
    self
      .stage
      .wait("nothing went out", |_| asked(watcher, "\"type\":\"change\"") > changes);
  }

  /// How many changes went out.
  pub(super) fn sent(&self) -> usize {
    asked(&self.watcher, "\"type\":\"change\"")
  }

  pub(super) fn show(&self, watching: Watching) {
    self
      .watcher
      .show(mako_model::WatcherReport::Watching(Box::new(watching)));
  }

  pub(super) fn status(&mut self) -> String {
    self.stage.label("alert-form-status").unwrap()
  }

  /// Waits until Mako asked for reports so many times, then shows the setup.
  fn connect(&mut self, times: usize) {
    let watcher = &self.watcher;
    self
      .stage
      .wait("Mako did not ask", |_| asked(watcher, "\"follow\"") == times);
    self.show(watching());
    self.pass("the setup did not come", |stage| stage.shows("Alerts-tabs"));
  }

  /// Opens the made-up form for an item, or for a new one.
  fn open(&mut self, base: Base) -> Sample {
    let sample = self.sample(base);
    let (mako, window) = (self.stage.mako.clone(), self.stage.window);
    let shown = sample.clone();
    self
      .stage
      .cx
      .update_window(window, |_, window, cx| {
        mako.update(cx, |mako, cx| {
          let opener = mako.alerts.title().clone();
          let form = Form::new(Part::Outside, base, shown, &opener, cx);
          mako.open_alert_form(form, window, cx);
        });
      })
      .unwrap();
    self.stage.draw();
    assert!(self.stage.shows("alert-form"));
    sample
  }

  fn sample(&mut self, base: Base) -> Sample {
    let window = self.stage.window;
    let sample = self.stage.cx.update_window(window, |_, window, cx| Sample {
      error: cx.new(|_| None),
      is_locked: cx.new(|_| false),
      name: cx.new(|cx| InputState::new(window, cx).default_value("Home")),
      secret: cx.new(|cx| SecretField::new(base.is_some(), cx)),
      was: "Home".into(),
    });
    sample.unwrap()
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

impl Lab {
  /// Tries one way out, as the user would.
  fn try_way(&mut self, way: &str, sample: &Sample) {
    // A key that opens a page works only outside the fields.
    let has_field = way == "escape";
    let window = self.stage.window;
    let focus = if has_field {
      self.stage.cx.update(|cx| sample.name.focus_handle(cx))
    } else {
      self.stage.read(|mako| mako.focus.clone())
    };
    self
      .stage
      .cx
      .update_window(window, |_, window, cx| window.focus(&focus, cx))
      .unwrap();
    self.stage.draw();
    match way {
      "tab" => self.stage.click("Servers"),
      "page key" => self.stage.press(&["s"]),
      "other form" => drop(self.open(None)),
      "escape" => self.stage.press(&["escape"]),
      "q" => self.stage.press(&["q"]),
      _ => self.stage.leave_app(way),
    }
  }
}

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

  fn forget_secret(&mut self, cx: &mut Window_) {
    self.secret.update(cx, SecretField::clear);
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

pub(super) fn asked(watcher: &StandIn, word: &str) -> usize {
  let script = watcher.script();
  script.heard.iter().filter(|heard| heard.contains(word)).count()
}

pub(super) fn refused(why: EditRefusal) -> Answer {
  Answer::Changed {
    result: Some(ChangeResult::Refused(why)),
  }
}

pub(super) fn saved_as(item: mako_model::ItemId, version: Option<u64>) -> Answer {
  Answer::Changed {
    result: Some(ChangeResult::Saved(Saved {
      item,
      version,
    })),
  }
}

fn saved(version: u64) -> Answer {
  saved_as(id(10), Some(version))
}

fn show_form(stage: &mut Stage, shot: &str) {
  let top = stage.area("alert-form").top();
  stage.read(|mako| {
    let offset = mako.scroll.offset().y + mako.scroll.bounds().top() - top;
    mako.scroll.set_offset(gpui_kit::point(px(0.0), offset))
  });
  stage.draw();
  stage.capture(shot);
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
fn it_asks_nothing_when_nothing_would_be_lost() {
  for (way, goes) in WAYS {
    let mut lab = Lab::new(1360.0);
    let sample = lab.open(Some((id(10), 1)));
    let before = lab.stage.gone().len();
    let mako = lab.stage.mako.clone();
    lab.try_way(way, &sample);
    let gone = lab.stage.cx.update(|cx| mako.read(cx).gone.clone());
    // Out of a field that did not change, `Esc` only takes the focus along.
    let expected = if way == "escape" { None } else { Some(&goes) };
    assert_eq!(gone.get(before), expected, "{way}");
  }
}

#[test]
fn it_asks_on_each_way_out_and_goes_on_from_there() {
  for (way, goes) in WAYS {
    let mut lab = Lab::new(1360.0);
    let sample = lab.open(Some((id(10), 1)));
    lab.type_name(&sample, "Flat");
    let before = lab.stage.gone();
    lab.try_way(way, &sample);
    lab.box_says("This change is not saved");
    assert_eq!(lab.stage.gone(), before, "{way}");
    if way == "tab" {
      lab.stage.save("form-leave");
    }
    lab.stage.click("notice-Keep editing");
    assert!(!lab.stage.shows("alert-form-notice"), "{way}");
    let name = lab.stage.cx.update(|cx| sample.name.read(cx).value().to_string());
    assert_eq!((name.as_str(), lab.stage.gone()), ("Flat", before.clone()), "{way}");
    if way == "escape" {
      let window = lab.stage.window;
      let focus = lab.stage.cx.update(|cx| sample.name.focus_handle(cx));
      let is_back = lab
        .stage
        .cx
        .update_window(window, |_, window, _| focus.is_focused(window));
      assert!(is_back.unwrap());
    }

    lab.try_way(way, &sample);
    lab.box_says("This change is not saved");
    let mako = lab.stage.mako.clone();
    // The window of some of these goes away, so nothing is drawn after this.
    lab
      .stage
      .cx
      .update_window(lab.stage.window, |_, window, cx| window.click("notice-Discard", cx))
      .unwrap();
    let (gone, is_open) = lab
      .stage
      .cx
      .update(|cx| (mako.read(cx).gone.clone(), mako.read(cx).alerts.form.is_some()));
    assert_eq!((gone.last(), gone.len()), (Some(&goes), before.len() + 1), "{way}");
    assert_eq!(is_open, way == "other form", "{way}");
    assert_eq!(lab.sent(), 0, "{way}");
  }
}

#[test]
fn it_asks_the_same_while_the_watcher_is_away() {
  let mut lab = Lab::new(1360.0);
  let sample = lab.open(Some((id(10), 1)));
  lab.type_name(&sample, "Flat");
  lab.stage.click("Servers");
  lab.watcher.leave();
  lab.pass("the watcher stays", |stage| {
    stage.read(|mako| *mako.alerts.watcher().state() != mako_monitor::WatcherState::Watching)
  });
  lab.box_says("This change is not saved");
  lab.stage.click("notice-Save");
  lab.box_says("Mako cannot reach the watcher");
  assert_eq!(lab.sent(), 0);
  lab.stage.click("Servers");
  lab.stage.click("notice-Discard");
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Servers);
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
fn it_fits_rule_and_destination_fields_at_both_text_sizes() {
  for (add, fields) in [
    (
      "rules-add",
      ["rule-name", "rule-limit", "rule-minutes", "rule-add-destination"],
    ),
    (
      "destinations-add",
      [
        "destination-form-name",
        "destination-form-secret",
        "destination-form-kind-PagerDuty",
        "destination-form-kind-Webhook",
      ],
    ),
  ] {
    let mut lab = Lab::new(1360.0);
    let stage = &mut lab.stage;
    stage.turn_to(if add == "rules-add" {
      Page::Rules
    } else {
      Page::Destinations
    });
    stage.click(add);
    if add == "destinations-add" {
      stage.click("alert-form-save");
    }
    for width in [560.0, 1360.0] {
      stage.resize(width, 3000.0);
      for font in [WIDE_FONT, TEXT_FONT] {
        for scale in [0.85, 1.5] {
          stage.fit_text(font, scale);
          let form = stage.area("alert-form");
          for id in fields {
            let bounds = stage.area(id);
            assert!(
              bounds.left() >= form.left() && bounds.right() <= form.right(),
              "{id}: {bounds:?} in {form:?}"
            );
          }
          show_form(stage, &format!("{add}-{width}-{font}-{scale}"));
        }
      }
    }
  }
}

#[test]
fn it_fits_the_lists_and_keeps_the_draft_at_both_text_sizes() {
  let mut lab = Lab::new(1360.0);
  let sample = lab.open(Some((id(10), 1)));
  lab.type_name(&sample, "Flat");
  lab.say(refused(EditRefusal::Moved(Some(theirs(7)))));
  lab.stage.click("alert-form-save");
  lab.box_says("Another Mako changed");
  let stage = &mut lab.stage;
  for width in [560.0, 1360.0] {
    stage.resize(width, 2600.0);
    for font in [WIDE_FONT, TEXT_FONT] {
      stage.fit_text(font, 1.0);
      let normal = f32::from(stage.area("alerts-title").size.height);
      for scale in [0.85, 1.5] {
        stage.fit_text(font, scale);
        for id in [
          "watcher-state",
          "watcher-contact",
          "Alerts-tabs",
          "outside-summary",
          "alert-form",
          "alert-form-notice",
          "notice-Keep mine",
          "notice-Take the other",
          "alert-form-save",
        ] {
          let bounds = stage.area(id);
          assert!(
            bounds.left() >= px(24.0) && bounds.right() <= px(width - 24.0),
            "{id}: {bounds:?}"
          );
        }
        let height = f32::from(stage.area("alerts-title").size.height);
        assert!((height - normal * scale).abs() <= 1.0, "{height} {normal}");
        assert_eq!(stage.cx.update(|cx| sample.name.read(cx).value().to_string()), "Flat");
        show_form(stage, &format!("alerts-{width}-{font}-{scale}"));
      }
    }
  }
}

#[test]
fn it_goes_on_once_the_change_is_saved() {
  let mut lab = Lab::new(1360.0);
  let sample = lab.open(Some((id(10), 1)));
  lab.type_name(&sample, "Flat");
  lab.stage.click("Servers");
  lab.say(refused(EditRefusal::CannotWrite));
  lab.stage.click("notice-Save");
  lab.box_says("The watcher could not write its file.");
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Alerts);

  // It stays here now, since it was not saved.
  lab.say(saved(1));
  lab.stage.click("notice-Save again");
  lab.pass("the form stays", |stage| !stage.shows("alert-form"));
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Alerts);

  let sample = lab.open(Some((id(10), 1)));
  lab.type_name(&sample, "Flat");
  lab.stage.click("Servers");
  lab.stage.click("notice-Save");
  lab.pass("Mako stays", |stage| stage.read(|mako| mako.screen == Screen::Servers));
}

#[test]
fn it_hands_over_to_another_form_and_back() {
  let mut lab = Lab::new(1360.0);
  let first = lab.open(Some((id(10), 1)));
  lab.type_name(&first, "Flat");
  let (mako, window) = (lab.stage.mako.clone(), lab.stage.window);
  let second = lab.sample(None);
  let form = second.clone();
  lab
    .stage
    .cx
    .update_window(window, |_, window, cx| {
      mako.update(cx, |mako, cx| {
        let opener = mako.alerts.title().clone();
        let form = Form::new(Part::Outside, None, form, &opener, cx);
        mako.hand_over(form, window, cx);
      });
    })
    .unwrap();
  lab.stage.draw();
  assert!(!lab.stage.shows("alert-form-notice"));
  assert_eq!(lab.status(), "No changes");
  // What waits under this form is not lost without a question.
  lab.stage.click("Servers");
  lab.box_says("This change is not saved");
  lab.stage.click("notice-Keep editing");
  lab.stage.click("alert-form-cancel");
  assert_eq!(lab.status(), "Not saved yet");
  let name = lab.stage.cx.update(|cx| first.name.read(cx).value().to_string());
  assert_eq!(name, "Flat");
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
    stage.label("Alerts-tab-Rules").as_deref() == Some("Rules, 0")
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
      let opener = mako.alerts.title().clone();
      mako.alerts.form = mako.alerts.form.take().map(|form| form.removing(&opener));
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
  // A save gives up after 10 real seconds, and its news must not come between these presses on a slow computer.
  lab.stage.click_before_news("alert-form-save");
  assert!(lab.status().starts_with("Saving. This can take up to 10 seconds."));
  lab.stage.capture("form-saving");
  lab.stage.click_before_news("alert-form-save");
  lab.stage.click_before_news("alert-form-cancel");
  assert!(lab.status().starts_with("Saving. This can take up to 10 seconds."));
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
fn it_scrolls_to_the_question() {
  let mut lab = Lab::with_size(1360.0, 500.0);
  let sample = lab.open(Some((id(10), 1)));
  lab.type_name(&sample, "Flat");
  lab
    .stage
    .read(|mako| mako.scroll.set_offset(gpui_kit::Point::default()));
  lab.stage.draw();
  lab.stage.press(&["escape"]);
  lab.box_says("This change is not saved");
  lab.stage.draw();
  let bounds = lab.stage.find("alert-form-notice".into()).unwrap().bounds();
  assert!(bounds.top() >= px(0.0) && bounds.bottom() <= px(500.0), "{bounds:?}");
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
fn it_takes_no_key_for_a_page_while_the_user_types() {
  let mut lab = Lab::new(1360.0);
  let sample = lab.open(Some((id(10), 1)));
  let before = lab.stage.gone();
  lab.stage.press(&["s", "o", "q", "m", "?", "space"]);
  lab.type_secret(&sample);
  lab.stage.press(&["s", "o", "q", "m", "?"]);
  assert_eq!(lab.stage.gone(), before);
  assert!(!lab.stage.shows("alert-form-notice"));
}

#[test]
fn it_waits_with_the_way_out_while_a_change_is_on_its_way() {
  let mut lab = Lab::new(1360.0);
  let sample = lab.open(Some((id(10), 1)));
  lab.type_name(&sample, "Flat");
  lab.watcher.script().reaction = Reaction::Silent;
  lab.stage.click("alert-form-save");
  lab.stage.click("Servers");
  assert!(lab.status().ends_with("Mako goes on once it is saved."));
  let watcher = &lab.watcher;
  lab.stage.wait("nothing went out", |_| asked(watcher, "Flat") == 1);
  lab.watcher.leave();
  lab.box_says("Not known yet whether this is saved.");
  lab.stage.save("form-leave-unknown");
  lab.stage.click("notice-Stay");
  lab.box_says("The watcher did not answer.");
  lab.stage.click("Servers");
  lab.box_says("Not known yet whether this is saved.");
  lab.stage.click("notice-Leave");
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Servers);
}
