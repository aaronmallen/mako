//! The one way in which each form on the Alerts page saves, fails and clashes.

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui_kit::{
  AnyElement, App, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role,
  SharedString, StatefulInteractiveElement, Styled, Task, TestSupportExt, Window,
  base::A11yDisabledExt,
  canvas,
  component::input::{Input, InputState},
  div, point,
  prelude::FluentBuilder,
  px, relative,
};
use mako_model::{CheckError, Edit, EditRefusal, Instruction, Item, ItemId, ListKind, Rule, ShownItem, Watching};
use mako_monitor::{AskNow, ChangeNews, WatcherState};

use super::Page;
use crate::{app::Mako, leave::Way, palette::Palette, screens::Screen, widget::button};

/// How long "Saved" shows beside the title of a part.
const SAVED: i64 = 4000;

/// What came of a form that another one waited for.
pub enum Back {
  Cancelled,
  NotSaved,
  /// The new item, and its name.
  Saved(ListKind, ItemId, String),
}

/// The item that a form changes and the version that the user saw, or nothing for a new item.
pub type Base = Option<(ItemId, u64)>;

/// What a form holds above its buttons.
pub trait Fields {
  /// Takes in what came of a form for a new item that this form waited for.
  fn came_back(&mut self, _: Back, _: &mut App) {}

  /// Whether the watcher can get it as it is. A new item can be good from the start.
  fn can_save(&self, cx: &App) -> bool {
    self.has_changed(cx)
  }

  /// What the user has and what the watcher has, for a clash. It is nothing when one of the two cannot be shown.
  fn compare(&self, theirs: &ShownItem, cx: &App) -> Option<[String; 2]>;

  /// The change, or nothing when a field is wrong. That field then says so.
  fn edit(&mut self, base: Base, cx: &mut App) -> Option<Edit>;

  /// Takes in what the watcher has now. It gives the version of the item when the item is as the user saw it, but for
  /// what the form says about it.
  fn follow(&mut self, _: &Arc<Watching>, _: &mut App) -> Option<u64> {
    None
  }

  /// Takes out something that the item names and that is gone from the watcher.
  fn forget_gone(&mut self, _: ListKind, _: ItemId, _: &mut App) {}

  /// Overwrites a secret that was typed, if there is one.
  fn forget_secret(&mut self, cx: &mut App);

  /// Whether there is anything to save.
  fn has_changed(&self, cx: &App) -> bool;

  /// What the form is about, as it stands in a sentence.
  fn item(&self) -> String;

  fn render(&self, mako: &Mako, window: &mut Window, cx: &mut Context<Mako>) -> AnyElement;

  /// Stops all changes while the form saves.
  fn set_locked(&mut self, is_locked: bool, cx: &mut App);

  /// Shows what the watcher said about a field.
  fn show_error(&mut self, error: CheckError, cx: &mut App);

  /// Where the focus goes first: a field that is wrong, or else the first one.
  fn start(&self, cx: &App) -> FocusHandle;

  /// The name that the user gave the item, if it has one.
  fn typed_name(&self, _: &App) -> Option<String> {
    None
  }

  /// Asks again with these rules, since more of them name the item than the user saw.
  fn use_rules(&mut self, _: Vec<Item<Rule>>) {}
}

/// The form that is open on the page.
pub struct Form {
  after_removal: Option<FocusHandle>,
  ask_now: AskNow,
  base: Base,
  fields: Box<dyn Fields>,
  fields_focus: FocusHandle,
  focus: FocusHandle,
  /// Whether a save of it went wrong.
  has_failed: bool,
  /// Whether the page has yet to scroll to the form.
  hides: Rc<Cell<bool>>,
  /// Whether it removes the item, and asks for a second press.
  is_removal: bool,
  notice: Option<Notice>,
  notice_focus: FocusHandle,
  /// Whether the box has yet to scroll into view.
  notice_hides: Rc<Cell<bool>>,
  /// Where the focus goes once the form is gone.
  opener: FocusHandle,
  part: Part,
  stage: Stage,
  /// Waits for what comes of a change. Mako stops asking when this goes.
  task: Task<()>,
  /// Whether the form under this one heard what came of it.
  told_under: bool,
  /// The form that handed over to this one. It comes back when this one closes.
  under: Option<Box<Self>>,
  /// Where the focus was when Mako asked what to do with what was typed.
  was_at: Option<FocusHandle>,
  /// Where the user wants to go once this form is settled.
  way: Option<Way>,
}

impl Form {
  pub fn new(part: Part, base: Base, fields: impl Fields + 'static, opener: &FocusHandle, cx: &App) -> Self {
    Self {
      after_removal: None,
      ask_now: AskNow::default(),
      base,
      fields: Box::new(fields),
      fields_focus: cx.focus_handle(),
      focus: cx.focus_handle(),
      has_failed: false,
      hides: Rc::new(Cell::new(true)),
      is_removal: false,
      notice: None,
      notice_focus: cx.focus_handle(),
      notice_hides: Rc::default(),
      opener: opener.clone(),
      part,
      stage: Stage::Open,
      task: Task::ready(()),
      told_under: false,
      under: None,
      was_at: None,
      way: None,
    }
  }

  pub fn fields(&self) -> &dyn Fields {
    self.fields.as_ref()
  }

  /// Takes in how the watcher does while the form is open. What was typed stays. It returns whether that changed
  /// anything.
  pub fn follow(&mut self, state: &WatcherState) -> bool {
    // A change that went out hears by itself what came of it.
    if self.stage != Stage::Open {
      return false;
    }
    // The question whether to leave stays up, or nobody could leave while the watcher comes and goes.
    if matches!(self.notice, Some(Notice::Discard | Notice::Leave)) {
      return false;
    }
    let notice = match state {
      WatcherState::Watching => {
        let is_over = matches!(&self.notice, Some(Notice::NotSent { .. }));
        if is_over {
          self.notice = None;
        }
        return is_over;
      }
      state => Notice::NotSent {
        state: state.clone(),
      },
    };
    let has_changed = match (&self.notice, &notice) {
      (
        Some(Notice::NotSent {
          state: old,
        }),
        Notice::NotSent {
          state: new,
        },
      ) => old != new,
      _ => true,
    };
    if has_changed {
      self.notice = Some(notice);
    }
    has_changed
  }

  /// Whether the keyboard is somewhere in it.
  pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
    self.focus.contains_focused(window, cx)
  }

  /// Whether this form, or one that waits under it, holds something for this part of the page that is not saved.
  pub fn has_unsaved_on(&self, page: Page, cx: &App) -> bool {
    let is_unsaved = self.part.page() == page && !self.is_removal && self.fields.has_changed(cx);
    is_unsaved || self.under.as_ref().is_some_and(|under| under.has_unsaved_on(page, cx))
  }

  /// Whether it shows fields to type in, and not the question of a removal.
  pub const fn is_edit(&self) -> bool {
    !self.is_removal
  }

  /// Whether the focus is in one of the fields, so that no key means anything but itself.
  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.fields_focus.contains_focused(window, cx)
  }

  /// The item that it changes. A new one has none.
  pub fn item(&self) -> Option<ItemId> {
    self.base.map(|(id, _)| id)
  }

  pub const fn part(&self) -> Part {
    self.part
  }

  /// Makes this a form that removes the item once the user confirms that. The focus then goes to `after`, since what
  /// opened the form goes with the item.
  pub fn removing(self, after: &FocusHandle) -> Self {
    Self {
      after_removal: Some(after.clone()),
      is_removal: true,
      ..self
    }
  }

  /// Shows the form what the watcher has now, and each one that waits under it.
  pub fn see(&mut self, watching: &Arc<Watching>, cx: &mut App) {
    let version = self.fields.follow(watching, cx);
    if let (Stage::Open, Some((id, _)), Some(version)) = (self.stage, self.base, version) {
      self.base = Some((id, version));
    }
    if let Some(under) = &mut self.under {
      under.see(watching, cx);
    }
  }

  /// Whether this form, or one that waits under it, holds something that is not saved.
  fn has_unsaved(&self, cx: &App) -> bool {
    let is_unsaved = self.stage != Stage::Open || (!self.is_removal && self.fields.has_changed(cx));
    is_unsaved || self.under.as_ref().is_some_and(|under| under.has_unsaved(cx))
  }
}

type MakeEdit = Box<dyn Fn(ItemId, u64, Vec<ItemId>) -> Edit>;
type MakeQuestion = Box<dyn Fn(&[Item<Rule>]) -> String>;

impl Mako {
  /// Asks whether to drop what was typed, or closes the form when there is nothing to lose.
  pub(crate) fn cancel_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(form) = &mut self.alerts.form else {
      return;
    };
    if form.stage == Stage::Open && !form.is_removal && form.fields.has_changed(cx) {
      self.show_notice(Notice::Discard, window, cx);
    } else {
      self.close_alert_form(window, cx);
    }
  }

  /// Leaves a field with `Esc`, or asks when what was typed is not saved. It returns whether there was anything to do.
  pub(crate) fn escape_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let Some(form) = self.alerts.form.as_ref().filter(|form| self.alerts.shows(form)) else {
      return false;
    };
    match form.notice {
      Some(Notice::Discard | Notice::Leave) => self.press_notice(Press::KeepEditing, window, cx),
      Some(Notice::LeaveUnknown) => self.press_notice(Press::Stay, window, cx),
      _ if form.is_typing(window, cx) && form.has_unsaved(cx) => self.leave(Way::Up, window, cx),
      _ => return false,
    }
    true
  }

  /// Opens a form over the one that is open, which comes back as it was when the new one closes.
  pub(crate) fn hand_over(&mut self, mut form: Form, window: &mut Window, cx: &mut Context<Self>) {
    form.under = self.alerts.form.take().map(Box::new);
    self.show_alert_form(form, window, cx);
  }

  /// Takes in what came of the change that the form sent.
  pub(super) fn hear_change(&mut self, news: ChangeNews, window: &mut Window, cx: &mut Context<Self>) {
    let shown = self.alerts.watcher.shown().as_ref().map(|shown| shown.watching.clone());
    let state = self.alerts.watcher.state().clone();
    let Some(form) = &mut self.alerts.form else {
      return;
    };
    let now = |id: Option<ItemId>| shown.as_ref()?.setup.item(id?);
    let theirs = now(form.base.map(|(id, _)| id));
    form.stage = if news == ChangeNews::NoAnswer {
      Stage::Unknown
    } else {
      Stage::Open
    };
    form.fields.set_locked(form.stage != Stage::Open, cx);
    let is_leaving = form.way.is_some();
    if form.stage == Stage::Open && !matches!(news, ChangeNews::Saved(_) | ChangeNews::SavedNotShown(_)) {
      form.way = None;
    }
    let notice = match news {
      ChangeNews::CannotTell => {
        form.fields.forget_secret(cx);
        // What the user saw may be what they saved themselves.
        if let Some(theirs) = &theirs {
          form.base = Some((theirs.id(), theirs.version()));
        }
        Notice::CannotTell(theirs)
      }
      ChangeNews::MovedOn(saved) => match now(Some(saved.item)) {
        None if form.is_removal => return self.finish_form(None, window, cx),
        theirs => {
          form.base = theirs.as_ref().map(|theirs| (theirs.id(), theirs.version()));
          Notice::MovedOn(theirs)
        }
      },
      ChangeNews::NoAnswer if is_leaving => Notice::LeaveUnknown,
      ChangeNews::NoAnswer => Notice::NoAnswer,
      // The report about the watcher can come a moment later than this.
      ChangeNews::NotRunning if state == WatcherState::Watching => Notice::NotSent {
        state: WatcherState::Stopped,
      },
      ChangeNews::NotRunning => Notice::NotSent {
        state,
      },
      ChangeNews::NotSaved => Notice::NotSaved,
      ChangeNews::NotSent(state) => Notice::NotSent {
        state,
      },
      ChangeNews::Refused(why) => match why {
        EditRefusal::CannotWrite => Notice::CannotWrite,
        EditRefusal::Check(error) => {
          form.fields.show_error(error, cx);
          Notice::Refused(error.to_string())
        }
        EditRefusal::Gone {
          id,
          list,
        } => {
          form.fields.forget_gone(list, id, cx);
          Notice::Refused("this names something that is gone from the watcher".into())
        }
        EditRefusal::Moved(None) if form.is_removal => return self.finish_form(None, window, cx),
        EditRefusal::Moved(None) => Notice::Removed,
        EditRefusal::Moved(Some(theirs)) if form.base.is_none() => Notice::Added(theirs),
        EditRefusal::Moved(Some(theirs)) => Notice::Changed(theirs),
        EditRefusal::SecretAgain(field) => {
          Notice::Refused(format!("the saved {field} would go to a new place, so type it again"))
        }
        EditRefusal::StillUsed(rules) => {
          form.fields.use_rules(rules);
          Notice::StillUsed
        }
      },
      ChangeNews::Saved(saved) | ChangeNews::SavedNotShown(saved) => {
        return self.finish_form(Some(saved.item), window, cx);
      }
    };
    self.show_notice(notice, window, cx);
  }

  /// Keeps the user here while something is not saved, and asks what to do with it. Otherwise it gives the way back.
  pub(crate) fn hold_for_form(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) -> Option<Way> {
    let Some(form) = &mut self.alerts.form else {
      return Some(way);
    };
    if matches!(way, Way::Screen(Screen::Alerts)) || !form.has_unsaved(cx) {
      return Some(way);
    }
    let page = form.part.page();
    if form.way.is_none() {
      form.was_at = window.focused(cx).filter(|_| self.alerts.tabs.chosen() == page);
    }
    self.alerts.tabs.open(page);
    form.way = Some(way);
    match form.stage {
      Stage::Open => self.show_notice(Notice::Leave, window, cx),
      // Mako goes on as soon as the watcher answers.
      Stage::Saving => {}
      Stage::Unknown => self.show_notice(Notice::LeaveUnknown, window, cx),
    }
    cx.activate(true);
    window.activate_window();
    cx.notify();
    None
  }

  /// Opens a form, and asks first when another one holds something that is not saved.
  pub(crate) fn open_alert_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
    self.leave(Way::Form(Box::new(form)), window, cx);
  }

  /// The form, for the part of the page that it belongs to.
  pub(super) fn render_form(&self, part: Part, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
    let (palette, form) = (
      &self.palette,
      self.alerts.form.as_ref().filter(|form| form.part == part)?,
    );
    let is_watching = *self.alerts.watcher.state() == WatcherState::Watching;
    let is_busy = form.stage != Stage::Open;
    let is_changed = form.is_removal || form.fields.can_save(cx);
    let can_save = !is_busy && is_changed && is_watching;
    let (status, status_color) = match (form.stage, is_changed) {
      (Stage::Saving, _) if form.way.is_some() => (
        "Saving. This can take up to 10 seconds. Mako goes on once it is saved.",
        palette.muted,
      ),
      (Stage::Saving, _) if form.is_removal => ("Removing. This can take up to 10 seconds.", palette.muted),
      (Stage::Saving, _) => (
        "Saving. This can take up to 10 seconds. The fields cannot change meanwhile.",
        palette.muted,
      ),
      (Stage::Unknown, _) if form.is_removal => ("Not known yet whether this is removed", palette.warn),
      (Stage::Unknown, _) => ("Not known yet whether this is saved", palette.warn),
      (Stage::Open, _) if form.is_removal => ("", palette.muted),
      (Stage::Open, true) => ("Not saved yet", palette.warn),
      (Stage::Open, false) => ("No changes", palette.muted),
    };
    let (save, cancel) = match (form.is_removal, form.stage) {
      (true, Stage::Saving) => ("Removing…", "Keep it"),
      (true, _) => ("Confirm: remove", "Keep it"),
      (false, Stage::Saving) => ("Saving…", "Cancel"),
      (false, _) => ("Save", "Cancel"),
    };
    let edge = if form.is_removal { palette.warn } else { palette.accent };
    let bar = div()
      .flex()
      .flex_wrap()
      .gap(px(12.0))
      .items_center()
      .child(
        button("alert-form-save", save, palette)
          .max_w_full()
          .whitespace_normal()
          .h_auto()
          .min_h(px(44.0 * self.text_scale.max(1.0)))
          .border_color(edge)
          .when(!can_save, |button| {
            button.border_color(palette.line).text_color(palette.muted)
          })
          .on_click(cx.listener(|this, _, window, cx| this.save_form(window, cx)))
          .child(save)
          .a11y_disabled(!can_save)
          .test_support(),
      )
      .child(
        button("alert-form-cancel", cancel, palette)
          .max_w_full()
          .whitespace_normal()
          .h_auto()
          .min_h(px(44.0 * self.text_scale.max(1.0)))
          .when(form.stage == Stage::Saving, |button| button.text_color(palette.muted))
          .on_click(cx.listener(|this, _, window, cx| {
            let is_saving = this
              .alerts
              .form
              .as_ref()
              .is_some_and(|form| form.stage == Stage::Saving);
            if !is_saving {
              this.cancel_form(window, cx);
            }
          }))
          .child(cancel)
          .a11y_disabled(form.stage == Stage::Saving)
          .test_support(),
      )
      .when(!status.is_empty(), |bar| {
        bar.child(
          div()
            .id("alert-form-status")
            .aria_label(status)
            .flex_auto()
            .w(palette.text_width(200.0))
            .min_w(px(0.0))
            .max_w_full()
            .role(Role::Status)
            .text_color(status_color)
            .child(status)
            .test_support(),
        )
      });
    let notice = form.notice.as_ref().map(|notice| self.notice_box(form, notice, cx));
    let fields = form.fields.render(self, window, cx);
    Some(
      div()
        .id("alert-form")
        .border_2()
        .border_color(edge)
        .flex()
        .flex_col()
        .gap(px(14.0))
        .line_height(relative(1.4))
        .min_w(px(0.0))
        .px(px(16.0))
        .py(px(14.0))
        .test_support()
        .relative()
        .track_focus(&form.focus)
        .child(self.scroll_into_view(&form.hides))
        .child(
          // A form that removes has no field to start at, so the focus goes to its question.
          div()
            .when(form.is_removal && form.notice.is_none(), |fields| {
              fields.track_focus(&form.notice_focus)
            })
            .child(div().track_focus(&form.fields_focus).child(fields)),
        )
        .children(notice)
        .child(bar)
        .into_any_element(),
    )
  }

  pub(super) fn save_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let is_watching = *self.alerts.watcher.state() == WatcherState::Watching;
    let Some(form) = &mut self.alerts.form else {
      return;
    };
    if form.stage != Stage::Open || !is_watching || !(form.is_removal || form.fields.can_save(cx)) {
      return;
    }
    let Some(edit) = form.fields.edit(form.base, cx) else {
      form.notice = None;
      form.way = None;
      let start = form.fields.start(cx);
      window.focus(&start, cx);
      cx.notify();
      return;
    };
    form.stage = Stage::Saving;
    form.notice = None;
    form.fields.set_locked(true, cx);
    let mut change = self.monitor.change_watcher(Instruction::Edit(edit));
    form.ask_now = change.ask_now();
    form.task = cx.spawn_in(window, async move |this, cx| {
      while let Some(news) = change.next().await {
        let is_open = this.update_in(cx, |this, window, cx| this.hear_change(news, window, cx));
        if is_open.is_err() {
          return;
        }
      }
    });
    cx.notify();
  }

  /// The badge that says for a moment that a part was saved.
  pub(super) fn saved_badge(&self, part: Part) -> Option<impl IntoElement + use<>> {
    let palette = &self.palette;
    let is_saved = self.alerts.saved.is_some_and(|(saved, _)| saved == part);
    let text = if part == Part::Destinations {
      self.alerts.destinations.completed.clone()
    } else {
      None
    }
    .unwrap_or_else(|| "Saved".into());
    is_saved.then(|| {
      div()
        .id("alert-saved")
        .aria_label(text.clone())
        .border_2()
        .border_color(palette.good)
        .px(px(10.0))
        .py(px(2.0))
        .role(Role::Status)
        .text_color(palette.good)
        .text_size(palette.text_size(18.0))
        .child(text)
        .test_support()
    })
  }

  /// Lies over a part of the page and scrolls to it once, since it can come up where the user does not look.
  pub(in crate::screens) fn scroll_into_view(&self, hides: &Rc<Cell<bool>>) -> impl IntoElement + use<> {
    let (hides, scroll) = (hides.clone(), self.scroll.clone());
    canvas(
      move |bounds, window, cx| {
        if hides.take() {
          let (page, offset) = (scroll.bounds(), scroll.offset());
          let below = (bounds.bottom() - page.bottom()).min(bounds.top() - page.top());
          let by = below.max(px(0.0)) + (bounds.top() - page.top()).min(px(0.0));
          if by != px(0.0) {
            scroll.set_offset(point(offset.x, offset.y - by));
            window.defer(cx, |window, _| window.refresh());
          }
        }
      },
      |_, (), _, _| {},
    )
    .absolute()
    .size_full()
  }

  pub(crate) fn show_alert_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
    let start = if form.is_removal {
      form.notice_focus.clone()
    } else {
      form.fields.start(cx)
    };
    self.alerts.tabs.open(form.part.page());
    self.alerts.form = Some(form);
    window.focus(&start, cx);
    cx.notify();
  }

  /// Closes the form, and goes where the user wanted to go meanwhile.
  fn close_alert_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(form) = self.alerts.form.take() {
      let is_shown = self.alerts.shows(&form);
      self.alerts.form = form.under.map(|mut under| {
        if !form.told_under {
          let back = if form.has_failed {
            Back::NotSaved
          } else {
            Back::Cancelled
          };
          under.fields.came_back(back, cx);
        }
        *under
      });
      // The user can be on another tab by the time the watcher answers, and stays there.
      if is_shown {
        if let Some(under) = &self.alerts.form {
          self.alerts.tabs.open(under.part.page());
        }
        window.focus(&form.opener, cx);
      }
      cx.notify();
      // A form that waited under this one can hold something too.
      if let Some(way) = form.way {
        self.leave(way, window, cx);
      }
    }
  }

  fn finish_form(&mut self, saved: Option<ItemId>, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(form) = &mut self.alerts.form {
      match form.after_removal.take() {
        Some(after) => form.opener = after,
        None => {
          self.alerts.saved = Some((form.part, mako_model::now()));
          self.alerts.destinations.completed = match (form.part, form.base, self.alerts.watcher.shown()) {
            (Part::Destinations, Some((id, 0)), Some(shown)) => {
              form
                .fields
                .typed_name(cx)
                .map(|name| match super::destinations::open_alerts(&shown.watching, id) {
                  0 => format!("{name} is complete. Send a test to see that it arrives."),
                  1 => format!("{name} is complete. Its 1 open alert goes out now."),
                  n => format!("{name} is complete. Its {n} open alerts go out now."),
                })
            }
            _ => None,
          };
          match (saved, form.under.as_mut()) {
            // The form under this one waited for the new item, and the focus goes back there.
            (Some(saved), Some(under)) if form.part == Part::Destinations => {
              let name = form.fields.typed_name(cx).unwrap_or_default();
              under
                .fields
                .came_back(Back::Saved(ListKind::Destinations, saved, name), cx);
              form.told_under = true;
            }
            (Some(saved), _) => match form.part {
              Part::Destinations => self.alerts.destinations.rows.land(saved, &form.opener),
              Part::Rules => self.alerts.rules.rows.land(saved, &form.opener),
              Part::Outside => {}
            },
            (None, _) => {}
          }
        }
      }
    }
    self.close_alert_form(window, cx);
  }

  fn notice_box(&self, form: &Form, notice: &Notice, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let theirs = match notice {
      Notice::Added(theirs)
      | Notice::Changed(theirs)
      | Notice::CannotTell(Some(theirs))
      | Notice::MovedOn(Some(theirs)) => Some(theirs),
      _ => None,
    };
    let panes = theirs.and_then(|theirs| form.fields.compare(theirs, cx));
    let words = notice.words(form, theirs.is_some() && panes.is_none());
    let color = match (notice, words.is_bad) {
      (Notice::Discard, _) => palette.line,
      (_, true) => palette.bad,
      (_, false) => palette.warn,
    };
    let spoken = format!("{}. {}", words.title, words.body.join(" "));
    let buttons = words.buttons.iter().enumerate().map(|(index, (label, press))| {
      let press = *press;
      button(SharedString::from(format!("notice-{label}")), *label, palette)
        .max_w_full()
        .whitespace_normal()
        .h_auto()
        .min_h(px(44.0 * self.text_scale.max(1.0)))
        .when(index == 0, |button| button.border_color(palette.accent))
        .on_click(cx.listener(move |this, _, window, cx| this.press_notice(press, window, cx)))
        .child(*label)
        .test_support()
    });
    let panes = panes.map(|panes| {
      let titles = ["Yours, not saved", "On the watcher now"];
      let panes = titles.into_iter().zip(panes).enumerate().map(|(index, (title, text))| {
        div()
          .id(("notice-pane", index))
          .aria_label(format!("{title}: {text}"))
          .border_2()
          .border_color(palette.grid)
          .flex()
          .flex_auto()
          .flex_col()
          .gap(px(4.0))
          .w(palette.text_width(220.0))
          .min_w(px(0.0))
          .max_w_full()
          .px(px(12.0))
          .py(px(8.0))
          .child(
            div()
              .text_color(palette.muted)
              .text_size(palette.text_size(18.0))
              .child(title),
          )
          .children(text.lines().map(|line| div().child(line.to_owned())))
          .test_support()
      });
      div().flex().flex_wrap().gap(px(12.0)).children(panes)
    });
    div()
      .id("alert-form-notice")
      .aria_label(spoken)
      .border_2()
      .border_color(color)
      .flex()
      .flex_col()
      .gap(px(8.0))
      .px(px(14.0))
      .py(px(12.0))
      .role(Role::Alert)
      .test_support()
      .track_focus(&form.notice_focus)
      .relative()
      .child(self.scroll_into_view(&form.notice_hides))
      .child(
        div()
          .text_color(if *notice == Notice::Discard {
            palette.strong
          } else {
            color
          })
          .child(words.title),
      )
      .children(words.body.into_iter().map(|line| div().child(line)))
      .children(panes)
      .child(div().flex().flex_wrap().gap(px(8.0)).children(buttons))
  }

  fn press_notice(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
    let state = self.alerts.watcher.state().clone();
    let Some(form) = &mut self.alerts.form else {
      return;
    };
    match press {
      Press::AskNow => form.ask_now.ask(),
      Press::Close => self.close_alert_form(window, cx),
      Press::KeepEditing => {
        form.notice = None;
        form.way = None;
        let start = form.was_at.take().unwrap_or_else(|| form.fields.start(cx));
        form.follow(&state);
        window.focus(&start, cx);
        cx.notify();
      }
      Press::Leave => {
        let way = form.way.take();
        // The ones under it go too, since the user chose to drop what they typed.
        form.under = None;
        self.close_alert_form(window, cx);
        if let Some(way) = way {
          self.go_on(way, window, cx);
        }
      }
      Press::Stay => {
        form.way = None;
        form.was_at = None;
        self.show_notice(Notice::NoAnswer, window, cx);
      }
      Press::KeepMine => {
        if let Some(Notice::Added(theirs) | Notice::Changed(theirs)) = &form.notice {
          form.base = Some((theirs.id(), theirs.version()));
        }
        self.save_form(window, cx);
      }
      Press::Save if state != WatcherState::Watching => {
        form.way = None;
        self.show_notice(
          Notice::NotSent {
            state,
          },
          window,
          cx,
        );
      }
      Press::Save => self.save_form(window, cx),
      Press::SaveAsNew => {
        form.base = None;
        self.save_form(window, cx);
      }
    }
  }

  fn show_notice(&mut self, notice: Notice, window: &mut Window, cx: &mut Context<Self>) {
    let is_shown = self.alerts.form.as_ref().is_some_and(|form| self.alerts.shows(form));
    if let Some(form) = &mut self.alerts.form {
      form.has_failed |= matches!(
        notice,
        Notice::CannotTell(_)
          | Notice::CannotWrite
          | Notice::NoAnswer
          | Notice::NotSaved
          | Notice::NotSent { .. }
          | Notice::Refused(_)
      );
      form.notice = Some(notice);
      form.notice_hides.set(true);
      if is_shown {
        window.focus(&form.notice_focus, cx);
      }
      cx.notify();
    }
  }
}

/// What the box above the buttons says.
#[derive(Clone, Debug, PartialEq)]
enum Notice {
  /// Another Mako added one while this form for a new one was open.
  Added(ShownItem),
  CannotTell(Option<ShownItem>),
  CannotWrite,
  /// Another Mako changed the item.
  Changed(ShownItem),
  Discard,
  /// The user wants to go elsewhere, and what they typed is not saved.
  Leave,
  /// The user wants to go elsewhere while nobody knows whether the change was saved.
  LeaveUnknown,
  /// It was saved, and another Mako changed it since.
  MovedOn(Option<ShownItem>),
  NoAnswer,
  NotSaved,
  NotSent {
    state: WatcherState,
  },
  Refused(String),
  Removed,
  /// More rules name the item than the user saw.
  StillUsed,
}

impl Notice {
  /// `is_hidden` says that another Mako has something there that cannot be shown.
  fn words(&self, form: &Form, is_hidden: bool) -> Words {
    let item = form.fields.item();
    let words = |title: &str, body: &[&str], buttons: &[(&'static str, Press)]| Words {
      body: body.iter().map(ToString::to_string).collect(),
      buttons: buttons.to_vec(),
      is_bad: false,
      title: title.to_owned(),
    };
    let again = ("Save again", Press::Save);
    let mine = if form.is_removal {
      "Remove it anyway"
    } else {
      "Keep mine"
    };
    let other = if form.is_removal { "Keep it" } else { "Take the other" };
    match self {
      Self::Added(_) => words(
        &format!("Another Mako set {item} first"),
        &[if is_hidden {
          "There was none when this form opened, and there is one now. It cannot be shown."
        } else {
          "There was none when this form opened, and there is one now."
        }],
        &[("Replace it with mine", Press::KeepMine), ("Keep theirs", Press::Close)],
      ),
      Self::CannotTell(_) => words(
        "The watcher no longer knows whether it saved this",
        &[if is_hidden {
          "Too many other changes came since. A secret cannot be shown, so Mako cannot compare. Type it again and save, \
           to be sure."
        } else {
          "Too many other changes came since. Compare what is on the watcher now with yours, and save again if they \
           differ."
        }],
        &[again],
      ),
      Self::CannotWrite => words(
        "The watcher could not write its file",
        &[
          "The disk may be full. Nothing changed. The top of this page shows the same trouble. Make room, then save \
           again.",
        ],
        &[again],
      ),
      Self::Changed(_) => words(
        &format!("Another Mako changed {item} while this form was open"),
        &[if is_hidden {
          "It was changed. What it is now cannot be shown, since it can hold a secret."
        } else {
          "Nothing was saved. Pick which one stands."
        }],
        &[
          (mine, Press::KeepMine),
          (other, Press::Close),
          ("Keep editing", Press::KeepEditing),
        ][..if form.is_removal { 2 } else { 3 }],
      ),
      Self::Discard => words(
        "Discard what you typed?",
        &["Nothing on the watcher changes."],
        &[("Discard", Press::Close), ("Keep editing", Press::KeepEditing)],
      ),
      Self::Leave if form.under.is_some() => words(
        "This change is not saved",
        &[&format!(
          "Neither {item} nor {} that waits for it is saved. Save {item} before you go on, or drop both.",
          form
            .under
            .as_ref()
            .map_or_else(String::new, |under| under.fields.item())
        )],
        &[
          ("Save", Press::Save),
          ("Discard", Press::Leave),
          ("Keep editing", Press::KeepEditing),
        ],
      ),
      Self::Leave => words(
        "This change is not saved",
        &["Save it before you go on, or drop it."],
        &[
          ("Save", Press::Save),
          ("Discard", Press::Leave),
          ("Keep editing", Press::KeepEditing),
        ],
      ),
      Self::LeaveUnknown => words(
        "Not known yet whether this is saved",
        &["The watcher did not answer. If you leave now, Mako stops asking, and you have to look for yourself later."],
        &[("Stay", Press::Stay), ("Leave", Press::Leave)],
      ),
      Self::MovedOn(theirs) => words(
        "Saved, but another Mako changed it since",
        &[match theirs {
          None => "It is gone from the watcher now. Save again if yours should stand.",
          Some(_) if is_hidden => "What is there now cannot be shown. Save again if yours should stand.",
          Some(_) => "What is on the watcher now shows beside yours.",
        }],
        &[(mine, Press::KeepMine), (other, Press::Close)],
      ),
      Self::NoAnswer => words(
        "The watcher did not answer",
        &[
          "Your change may or may not be saved. Mako asks the watcher as soon as it reaches it, and tells you here. \
           Until then the fields cannot change.",
        ],
        &[("Ask now", Press::AskNow)],
      ),
      Self::NotSaved => words("The watcher says: not saved", &["Your text is still here."], &[again]),
      Self::NotSent {
        state,
      } => not_sent(state),
      Self::Refused(why) => words(
        "The watcher refused this change",
        &[&format!("It says: “{why}”. Nothing changed.")],
        &[],
      ),
      Self::Removed => words(
        &format!("Another Mako removed {item} while this form was open"),
        &["Nothing was saved."],
        &[
          ("Save mine as new", Press::SaveAsNew),
          ("Leave it removed", Press::Close),
        ],
      ),
      Self::StillUsed => words(
        &format!("More rules use {item} now"),
        &["Nothing was removed. The question above names the rules of now."],
        &[(mine, Press::Save), ("Keep it", Press::Close)],
      ),
    }
  }
}

/// The part of the page that a form belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part {
  Destinations,
  Outside,
  Rules,
}

impl Part {
  /// The tab that shows it.
  pub const fn page(self) -> Page {
    match self {
      Self::Destinations => Page::Destinations,
      Self::Outside => Page::Watcher,
      Self::Rules => Page::Rules,
    }
  }
}

/// What a button in the box does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Press {
  AskNow,
  Close,
  KeepEditing,
  /// Saves over what is there now.
  KeepMine,
  /// Drops what was typed and goes where the user wanted.
  Leave,
  Save,
  SaveAsNew,
  /// Goes back to waiting for the watcher.
  Stay,
}

/// The question before an item goes.
pub struct Removal {
  /// Makes the change, with the rules that the user saw.
  pub edit: MakeEdit,
  /// What goes, as it stands in a sentence.
  pub item: String,
  /// Asks, and says what the change does to these rules.
  pub question: MakeQuestion,
  /// The rules that name it.
  pub rules: Vec<Item<Rule>>,
}

impl Fields for Removal {
  fn compare(&self, _: &ShownItem, _: &App) -> Option<[String; 2]> {
    None
  }

  fn edit(&mut self, base: Base, _: &mut App) -> Option<Edit> {
    let rules = self.rules.iter().map(Item::id).collect();
    base.map(|(id, version)| (self.edit)(id, version, rules))
  }

  fn forget_secret(&mut self, _: &mut App) {}

  fn has_changed(&self, _: &App) -> bool {
    false
  }

  fn item(&self) -> String {
    self.item.clone()
  }

  fn render(&self, mako: &Mako, _: &mut Window, _: &mut Context<Mako>) -> AnyElement {
    let question = (self.question)(&self.rules);
    div()
      .id("removal-question")
      .aria_label(question.clone())
      .role(Role::Label)
      .text_color(mako.palette.warn)
      .child(question)
      .test_support()
      .into_any_element()
  }

  fn set_locked(&mut self, _: bool, _: &mut App) {}

  fn show_error(&mut self, _: CheckError, _: &mut App) {}

  fn start(&self, cx: &App) -> FocusHandle {
    cx.focus_handle()
  }

  fn use_rules(&mut self, rules: Vec<Item<Rule>>) {
    self.rules = rules;
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
  Open,
  Saving,
  /// The answer got lost, and Mako does not know yet what came of it.
  Unknown,
}

/// A notice in words.
struct Words {
  body: Vec<String>,
  buttons: Vec<(&'static str, Press)>,
  is_bad: bool,
  title: String,
}

/// Whether "Saved" has shown for long enough.
pub const fn is_saved_over(at: i64, now: i64) -> bool {
  now - at >= SAVED
}

pub(super) fn labelled(label: &'static str, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_col()
    .gap(px(6.0))
    .min_w(px(0.0))
    .child(div().text_color(palette.muted).child(label))
}

pub(super) fn text_box(
  id: &'static str,
  field: &Entity<InputState>,
  label: &str,
  is_wrong: bool,
  is_locked: bool,
  palette: &Palette,
) -> impl IntoElement + Styled + use<> {
  div()
    .id(id)
    .bg(palette.ground)
    .border_2()
    .border_color(if is_wrong { palette.warn } else { palette.line })
    .child(
      Input::new(field)
        .appearance(false)
        .aria_label(label.to_owned())
        .disabled(is_locked)
        .h(crate::widget::scaled(40.0))
        .min_h(px(40.0))
        .text_size(palette.text_size(19.0)),
    )
    .test_support()
}

/// Why a change could not go out, and what to do.
fn not_sent(state: &WatcherState) -> Words {
  let words = |title: &str, body: &str, is_bad, press| Words {
    body: vec![body.to_owned()],
    buttons: vec![press],
    is_bad,
    title: title.to_owned(),
  };
  match state {
    WatcherState::Connecting
    | WatcherState::NoAnswer {
      ..
    }
    | WatcherState::Watching => words(
      "Mako cannot reach the watcher",
      "Nothing was saved. What you typed stays. Save works again once the watcher answers.",
      false,
      ("Save again", Press::Save),
    ),
    WatcherState::CannotRead(_) | WatcherState::MakoTooOld | WatcherState::Stopped => words(
      "The watcher stopped, so this change cannot be saved",
      "The Watcher panel says why and what to do. What you typed stays.",
      true,
      ("Close", Press::Close),
    ),
  }
}
