//! What the user writes in the change log: entries of their own, and comments on those of Mako.

use std::sync::Arc;

use gpui_kit::{
  App, AppContext, ClipboardItem, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
  ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, TestSupportExt, Window,
  base::{
    A11yDisabledExt,
    input::{IndentInline, OutdentInline, TextareaState},
  },
  component::input::{Input, InputState, Textarea},
  div,
  prelude::FluentBuilder,
  px, relative,
};
use jiff::civil::Date;
use mako_docs::{Change, ItemKind, Noted, Place, Problem, Theirs};
use mako_model::Entry;
use mako_monitor::LogOf;

use super::{
  LogPlace,
  log::{Key, LogScreen, Thing, day_name, short_day, today, when},
  notes::{Leave, help, reason},
};
use crate::{app::Mako, format, scroll, widget::button};

/// The name of the file, as the user sees it.
const FILE: &str = "log.md";

/// What Mako asks or says in the form.
enum Ask {
  /// The file has these words in their place now.
  Conflict(Theirs),
  Discard,
  Failed(Problem),
  /// Somebody deleted them from the file.
  Gone,
  Leave,
  /// Somebody moved the entry to another day.
  Moved(Theirs),
  /// Two entries are the same.
  Twins,
}

impl LogScreen {
  /// Goes from the text to the buttons of the form. It returns whether the user was in the text.
  pub fn leave_text(&self, window: &mut Window, cx: &mut App) -> bool {
    let Some(writing) = self.writing.as_ref().filter(|writing| writing.is_typing(window, cx)) else {
      return false;
    };
    window.focus(&writing.focus, cx);
    true
  }

  /// Lets the save of the text end in this problem.
  #[cfg(test)]
  pub fn fail(&mut self, problem: Problem) {
    if let Some(writing) = &mut self.writing {
      writing.ask = Some(Ask::Failed(problem));
    }
  }

  #[cfg(test)]
  pub fn field(&self) -> Option<Entity<TextareaState>> {
    self.writing.as_ref().map(|writing| writing.field.clone())
  }
}

impl Mako {
  /// Opens the form for a new entry.
  pub(crate) fn add_entry(&mut self, at: LogPlace, window: &mut Window, cx: &mut Context<Self>) {
    self.docs.log_on(at).page.reset();
    self.write(
      (at, self.docs.log_on(at).log()),
      Target::New,
      None,
      Some(today()),
      window,
      cx,
    );
  }

  /// Opens the form for the comment on the entry that the keyboard is on.
  pub(super) fn comment_here(&mut self, at: LogPlace, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(thing) = self.docs.log_on(at).here()
      && let ItemKind::Found {
        comment,
        entry,
      } = &thing.item.kind
      && thing.changes().is_some()
      && self.settings.docs().is_some()
      && self.can_write_log(&thing.key.log)
    {
      let log = thing.key.log.clone();
      self.write(
        (at, log),
        Target::Comment(entry.clone()),
        comment.clone(),
        None,
        window,
        cx,
      );
    }
  }

  /// The buttons under the words of the user: "Edit" and "Delete", or "Comment" for an entry of Mako that has none.
  pub(super) fn log_buttons(
    &self,
    at: LogPlace,
    thing: &Thing,
    can_write: bool,
    id: &str,
    cx: &Context<Self>,
  ) -> Option<Div> {
    let palette = &self.palette;
    let clock = self.settings.clock();
    let day = thing
      .day
      .map_or_else(|| "no date".to_owned(), |day| day_name(day, today()));
    let (target, text, names) = match &thing.item.kind {
      ItemKind::Found {
        comment,
        entry,
      } => {
        thing.changes()?;
        let on = format!("on the entry of {day}, {}", when(entry, clock));
        let names = [
          format!("Comment {on}"),
          format!("Edit your comment {on}"),
          format!("Delete your comment {on}"),
        ];
        (Target::Comment(entry.clone()), comment.clone(), names)
      }
      ItemKind::Yours {
        id,
        text,
      } => {
        let names = [
          String::new(),
          format!("Edit your entry of {day}"),
          format!("Delete your entry of {day}"),
        ];
        (Target::Yours(thing.key.clone(), id.clone()), Some(text.clone()), names)
      }
      ItemKind::Lost {
        ..
      }
      | ItemKind::Typed(_) => return None,
    };
    let quiet = |id: String, name: String| {
      button(SharedString::from(id), name, palette)
        .bg(palette.panel)
        .border_color(palette.grid)
        .text_color(palette.muted)
        .text_size(palette.text_size(18.0))
        .when(!can_write, |button| palette.disabled(button.cursor_default(), 0.4))
    };
    let (key, found) = (&thing.key, thing.day);
    let [comment, edit, delete] = names;
    let write = {
      let (log, target, text) = (key.log.clone(), target.clone(), text.clone());
      cx.listener(move |this: &mut Self, _: &gpui_kit::ClickEvent, window, cx| {
        if can_write {
          let day = match target {
            Target::Comment(_) => None,
            _ => found,
          };
          this.write((at, log.clone()), target.clone(), text.clone(), day, window, cx);
        }
      })
    };
    let row = div().flex().flex_wrap().gap(px(8.0)).mt(px(4.0));
    let Some(text) = text else {
      return Some(
        row.child(
          quiet(format!("log comment {id}"), comment)
            .on_click(write)
            .child(crate::icon::pen(14.0, palette.muted))
            .child("Comment")
            .test_support()
            .a11y_disabled(!can_write),
        ),
      );
    };
    let (log, noun) = (key.log.clone(), target.noun());
    let place = match target {
      Target::Comment(entry) => Place::Comment(entry),
      Target::New => return None,
      Target::Yours(_, id) => Place::Yours {
        day: found.unwrap_or_else(today),
        from: found,
        id,
      },
    };
    Some(
      row
        .child(
          quiet(format!("log edit {id}"), edit)
            .on_click(write)
            .child("Edit")
            .test_support()
            .a11y_disabled(!can_write),
        )
        .child(
          quiet(format!("log delete {id}"), delete)
            .on_click(cx.listener(move |this, _, window, cx| {
              if can_write {
                this.delete_words((at, log.clone()), place.clone(), text.clone(), noun, window, cx);
              }
            }))
            .child("Delete")
            .test_support()
            .a11y_disabled(!can_write),
        ),
    )
  }

  /// The form, where it is open.
  pub(super) fn log_form(&self, at: LogPlace, cx: &Context<Self>) -> Option<Stateful<Div>> {
    let palette = &self.palette;
    let writing = self.docs.log_on(at).writing.as_ref()?;
    let is_comment = matches!(writing.target, Target::Comment(_));
    let title = match (&writing.target, &writing.before) {
      (Target::Comment(_), None) => "Comment on this entry",
      (Target::Comment(_), Some(_)) => "Edit your comment",
      (Target::New, _) => "Add an entry",
      (Target::Yours(..), _) => "Edit your entry",
    };
    let is_dirty = writing.is_dirty(cx);
    let blocked = self.write_block(at);
    let is_off =
      blocked.is_some() || writing.is_saving || (!is_dirty && writing.field.read(cx).value().trim().is_empty());
    let status = if writing.is_saving {
      "Saving…"
    } else if is_dirty {
      "Not saved"
    } else {
      ""
    };
    let field = Textarea::new(&writing.field)
      .appearance(false)
      .aria_label(if is_comment { "Your comment" } else { "What changed" })
      .h(crate::widget::scaled(130.0))
      .min_h(px(130.0))
      .line_height(relative(1.4))
      .text_size(palette.text_size(20.0));
    let form = div()
      .id("log-form")
      .aria_label(title)
      .bg(palette.ground)
      .border_2()
      .border_color(palette.accent)
      .flex()
      .flex_col()
      .gap(px(10.0))
      .line_height(relative(1.4))
      .min_w(px(0.0))
      .px(px(14.0))
      .py(px(12.0))
      .role(Role::Form)
      .track_focus(&writing.form)
      .child(div().text_color(palette.strong).child(title))
      .when(at == LogPlace::Changes, |form| {
        let about = div().flex().flex_wrap().items_center().gap(px(8.0)).child("About");
        let about = if writing.can_choose() { about.child(self.host_picker(true, cx)) } else { about.child(subject(&writing.log).to_owned()) };
        form.child(about).children(writing.rename.clone()).when_some(blocked, |form, why| {
          let text = writing.field.read(cx).value();
          form.child(div().id("log-blocked").role(Role::Status).aria_label(why.clone()).text_color(palette.warn).child(why).test_support())
            .child(button("log-copy", "Copy the text", palette).on_click(cx.listener(move |_, _, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string())))).child("Copy the text").test_support())
        })
      })
      .child(
        div()
          .bg(palette.panel)
          .border_2()
          .border_color(palette.line)
          // Tab goes to the next field and types nothing.
          .capture_action(cx.listener(|_, _: &IndentInline, window, cx| {
            window.focus_next(cx);
            cx.stop_propagation();
          }))
          .capture_action(cx.listener(|_, _: &OutdentInline, window, cx| {
            window.focus_prev(cx);
            cx.stop_propagation();
          }))
          .child(field),
      )
      .children(writing.date.as_ref().map(|date| {
        div()
          .flex()
          .flex_wrap()
          .gap(px(8.0))
          .items_center()
          .text_color(palette.muted)
          .child("Day it happened")
          .child(
            div().bg(palette.panel).border_2().border_color(palette.line).w(palette.text_width(170.0)).max_w_full().child(
              Input::new(date)
                .appearance(false)
                .aria_label("Day it happened, such as 27 Dec 2026")
                .h(crate::widget::scaled(40.0)).min_h(px(40.0))
                .text_size(palette.text_size(19.0)),
            ),
          )
          .child(div().text_size(palette.text_size(18.0)).child("A day, with no time."))
      }))
      .child(div().max_w_full().text_color(palette.muted).text_size(palette.text_size(18.0)).child(
        "Plain text. Line breaks stay. Markdown is not rendered here, so the log reads the same in Mako and in the file.",
      ))
      .children(writing.error.map(|error| {
        div()
          .id("log-error")
          .aria_label(error)
          .max_w_full()
          .role(Role::Alert)
          .text_color(palette.warn)
          .child(error)
          .test_support()
      }))
      .children(writing.ask.as_ref().map(|ask| self.log_ask(at, ask, writing.target.noun(), cx)))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(8.0))
          .items_center()
          .child(
            button("log-save", "Save", palette)
              .border_color(palette.accent)
              .on_click(cx.listener(move |this, _, window, cx| this.save_entry(at, window, cx)))
              .px(px(14.0))
              .track_focus(&writing.focus)
              .when(is_off, |button| palette.disabled(button.cursor_default(), 0.4))
              .child("Save")
              .test_support()
              .a11y_disabled(is_off),
          )
          .child(
            button("log-cancel", "Cancel", palette)
              .on_click(cx.listener(move |this, _, window, cx| match &mut this.docs.log_on_mut(at).writing {
                Some(writing) if writing.is_dirty(cx) && !writing.is_saving => {
                  writing.ask = Some(Ask::Discard);
                  cx.notify();
                }
                _ => this.close_entry(at, window, cx),
              }))
              .px(px(14.0))
              .when(writing.is_saving, |button| palette.disabled(button.cursor_default(), 0.4))
              .child("Cancel")
              .test_support()
              .a11y_disabled(writing.is_saving),
          )
          .child(
            div()
              .id("log-status")
              .aria_label(status)
              .role(Role::Status)
              .text_color(palette.muted)
              .child(status)
              .test_support(),
          ),
      );
    Some(form)
  }

  /// The way to add an entry, or the form for it, and what went from the log last.
  pub(super) fn log_writer(&self, at: LogPlace, can_write: bool, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let log = self.docs.log_on(at);
    let is_adding = log
      .writing
      .as_ref()
      .is_some_and(|writing| writing.target == Target::New || (at == LogPlace::Changes && !log.has_form_row()));
    let line = match (&log.said, can_write) {
      (Some(said), false) if at == LogPlace::Changes => said.clone(),
      (_, false) if at == LogPlace::Changes && self.settings.docs().is_none() => {
        "Pick a docs folder to add an entry.".into()
      }
      (_, false) if at == LogPlace::Changes => self.cannot_write(&LogOf::Lab).unwrap_or_default(),
      (_, false) => "You cannot write now: the change log may not be written.".to_owned(),
      (Some(said), true) if log.hidden.is_some() => format!("{said} The filters hide it."),
      (Some(said), true) => said.clone(),
      (None, true) => "For what Mako cannot see: a new power supply, a setting on the router.".into(),
    };
    div()
      .flex()
      .flex_col()
      .gap(px(10.0))
      .pt(px(12.0))
      .px(px(20.0))
      .map(|writer| {
        if is_adding {
          return writer.children(self.log_form(at, cx));
        }
        writer.child(
          div()
            .flex()
            .flex_wrap()
            .gap_x(px(14.0))
            .gap_y(px(8.0))
            .items_center()
            .child(
              button("log-add", "Add an entry", palette)
                .border_color(palette.accent)
                .on_click(cx.listener(move |this, _, window, cx| {
                  if can_write {
                    this.add_entry(at, window, cx);
                  }
                }))
                .px(px(14.0))
                .tooltip(|window, cx| {
                  gpui_kit::component::tooltip::Tooltip::new("Press w to add an entry").build(window, cx)
                })
                .track_focus(&log.add_focus)
                .when(!can_write, |button| palette.disabled(button.cursor_default(), 0.4))
                .child("+ Add an entry")
                .test_support()
                .a11y_disabled(!can_write),
            )
            .child(
              div()
                .id("log-said")
                .aria_label(line.clone())
                .line_height(relative(1.4))
                .max_w_full()
                .role(Role::Status)
                .text_color(palette.muted)
                .child(line)
                .test_support(),
            )
            .when(log.hidden.is_some(), |line| {
              line.child(
                button("changes-show", "Show it", palette)
                  .on_click(cx.listener(|this, _, window, cx| this.show_saved(window, cx)))
                  .child("Show it")
                  .test_support(),
              )
            }),
        )
      })
      .children(log.undo.as_ref().map(|undo| {
        let line = format!("Your {} was deleted.", undo.noun);
        div()
          .id("log-deleted")
          .aria_label(line.clone())
          .border_2()
          .border_color(palette.grid)
          .flex()
          .flex_wrap()
          .gap_x(px(14.0))
          .gap_y(px(8.0))
          .items_center()
          .px(px(12.0))
          .py(px(8.0))
          .role(Role::Status)
          .child(line)
          .child(
            button("log-undo", "Undo", palette)
              .on_click(cx.listener(move |this, _, window, cx| this.undo_delete(at, window, cx)))
              .px(px(14.0))
              .track_focus(&undo.focus)
              .child("Undo")
              .test_support(),
          )
          .test_support()
      }))
  }

  /// Whether the user may leave the log now, as `may_leave` says of the notes.
  pub(super) fn may_leave_log(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) -> bool {
    for at in [LogPlace::Host, LogPlace::Changes] {
      let log = self.docs.log_on_mut(at);
      let Some(writing) = &mut log.writing else {
        log.undo = None;
        log.said = None;
        continue;
      };
      if !writing.is_dirty(cx) && !writing.is_saving {
        log.writing = None;
        continue;
      }
      writing.leave = Some(leave);
      if !writing.is_saving {
        writing.ask = Some(Ask::Leave);
        window.focus(&writing.focus, cx);
      }
      cx.notify();
      return false;
    }
    true
  }

  /// Keeps words that are not saved in a file beside their log, when nobody can answer any more.
  pub(super) fn rescue_entry(&self, cx: &App) {
    for at in [LogPlace::Host, LogPlace::Changes] {
      let log = self.docs.log_on(at);
      if let Some(writing) = log.writing.as_ref().filter(|writing| writing.is_dirty(cx))
        && let Err(problem) = self
          .monitor
          .keep_aside(&writing.log, FILE, &writing.field.read(cx).value())
      {
        let name = match &*writing.log {
          LogOf::Host(host) => host,
          LogOf::Lab => "the lab",
        };
        log::error!("{name}: the words that were not saved are lost: {problem}");
      }
    }
  }

  /// Saves what the form holds.
  pub(crate) fn save_entry(&mut self, at: LogPlace, window: &mut Window, cx: &mut Context<Self>) {
    if self.write_block(at).is_some() {
      return;
    }
    let Some(writing) = &mut self.docs.log_on_mut(at).writing else {
      return;
    };
    if writing.is_saving {
      return;
    }
    let typed = writing.field.read(cx).value();
    let typed_day = writing.day(cx);
    writing.ask = None;
    writing.error = None;
    if typed.trim().is_empty() {
      writing.error = Some(match writing.target {
        Target::Comment(_) => "Write the comment first.",
        _ => "Write what changed first.",
      });
    }
    let day = format::read_day(&typed_day, today());
    if writing.date.is_some() && writing.error.is_none() {
      writing.error = match day {
        None => Some("Mako cannot read this date. Pick a day, such as 27 Dec 2026."),
        Some(day) if day > today() => {
          Some("That day has not come yet. The log holds what happened, so pick today or a day before.")
        }
        Some(_) => None,
      };
    }
    cx.notify();
    if writing.error.is_some() {
      return;
    }
    let day = day.unwrap_or_else(today);
    let change = Change {
      before: writing.before.clone(),
      place: match &writing.target {
        Target::Comment(entry) => Place::Comment(entry.clone()),
        Target::New => Place::Yours {
          day,
          from: None,
          id: String::new(),
        },
        Target::Yours(_, id) => Place::Yours {
          day,
          from: writing.found,
          id: id.clone(),
        },
      },
      text: Some(typed.trim().to_owned()),
    };
    writing.is_saving = true;
    let (monitor, log, form) = (self.monitor.clone(), writing.log.clone(), writing.form.clone());
    let saving = cx
      .background_executor()
      .spawn(async move { monitor.note(&log, &change) });
    cx.spawn_in(window, async move |this, cx| {
      let noted = saving.await;
      let _ = this.update_in(cx, |this, window, cx| {
        this.take_noted((at, &form), noted, (typed, typed_day), window, cx)
      });
    })
    .detach();
  }

  /// Ends the form without a save, unless one is on its way. Its result is for this form alone.
  fn close_entry(&mut self, at: LogPlace, window: &mut Window, cx: &mut Context<Self>) {
    let Some(writing) = self.docs.log_on_mut(at).writing.take_if(|writing| !writing.is_saving) else {
      return;
    };
    cx.notify();
    if let Some(leave) = writing.leave {
      return self.finish_leave(leave, window, cx);
    }
    match writing.key() {
      Some(key) => self.docs.log_on_mut(at).focus_row(key, window, cx),
      None => window.focus(&self.docs.log_on(at).add_focus, cx),
    }
  }

  fn delete_words(
    &mut self,
    (at, of): (LogPlace, Arc<LogOf>),
    place: Place,
    text: String,
    noun: &'static str,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let noun = match (at, noun) {
      (LogPlace::Host, _) => noun.to_owned(),
      (_, "comment") => format!("comment on {}", subject(&of)),
      _ => format!("entry for {}", subject(&of)),
    };
    let change = Change {
      before: Some(text.clone()),
      place: place.clone(),
      text: None,
    };
    let monitor = self.monitor.clone();
    let deleting = cx.background_executor().spawn(async move {
      let noted = monitor.note(&of, &change);
      (of, noted)
    });
    cx.spawn_in(window, async move |this, cx| {
      let (of, noted) = deleting.await;
      let _ = this.update_in(cx, |this, window, cx| {
        let is_shown = this.shows_log(at);
        let log = this.docs.log_on_mut(at);
        // The log of another host is open now, and this is no news of it.
        if !log.has(&of) || (at == LogPlace::Changes && !is_shown) {
          return;
        }
        log.hidden = None;
        log.said = None;
        match noted {
          Ok(Noted::Done(_)) => {
            let focus = cx.focus_handle().tab_index(0).tab_stop(true);
            if is_shown {
              window.focus(&focus, cx);
            }
            log.undo = Some(Undo {
              change: Change {
                before: None,
                place,
                text: Some(text),
              },
              focus,
              log: of,
              noun,
            });
            // The line with "Undo" is above the log.
            log.page.reset();
          }
          Ok(Noted::Changed(theirs)) => {
            let to = match (&place, theirs) {
              (
                Place::Yours {
                  from, ..
                },
                Some(theirs),
              ) if theirs.day != *from => theirs.day,
              _ => None,
            };
            log.said = Some(match to {
              Some(day) => format!(
                "Your {noun} moved to {} outside Mako, so it was not deleted.",
                short_day(day, today())
              ),
              None => {
                format!("Your {noun} changed outside Mako, so it was not deleted. The log shows the new text.")
              }
            });
          }
          Ok(Noted::Twins) => {
            log.said = Some(
              "Two entries of that day have the same words, so Mako deleted neither. Change the words of one of them in \
               log.md first."
                .into(),
            );
          }
          Err(problem) => log.said = Some(format!("Your {noun} was not deleted: {}.", reason(&problem))),
        }
        this.read_log_now(at, None, cx);
      });
    })
    .detach();
  }

  fn end_conflict(
    &mut self,
    at: LogPlace,
    theirs: Theirs,
    keeps_mine: bool,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    if !keeps_mine {
      self.read_log_now(at, None, cx);
      return self.close_entry(at, window, cx);
    }
    if let Some(writing) = &mut self.docs.log_on_mut(at).writing {
      writing.before = Some(theirs.text);
      writing.found = theirs.day;
    }
    self.save_entry(at, window, cx);
  }

  fn log_ask(&self, at: LogPlace, ask: &Ask, noun: &'static str, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let where_to = match self.docs.log_on(at).writing.as_ref().map(|writing| &*writing.log) {
      Some(LogOf::Lab) => "the docs folder as “lab-log (not kept, …).md”".into(),
      Some(LogOf::Host(name)) if at == LogPlace::Changes => format!("the folder of {name} as “log (not kept, …).md”"),
      _ => "the docs folder, in a file named \"log (not kept, …).md\"".into(),
    };
    let (title, body) = match ask {
      Ask::Conflict(theirs) => (
        format!("This {noun} changed outside Mako while you were writing"),
        format!(
          "In the file now:\n\"{}\"\n\nPick which text to keep. The other one is saved in {where_to}.",
          theirs.text
        ),
      ),
      Ask::Discard => ("Discard what you wrote?".into(), "Nothing in the file changes.".into()),
      Ask::Failed(problem) => {
        (
          format!("Your {noun} was not saved: {}", reason(problem)),
          help(problem).into(),
        )
      }
      Ask::Gone => (
        format!("This {noun} was deleted outside Mako while you were writing"),
        "Save writes it again with your text. Discard lets it stay deleted.".into(),
      ),
      Ask::Leave => (
        format!("Your {noun} is not saved"),
        "Mako asks before you leave it.".into(),
      ),
      Ask::Moved(theirs) => {
        let to = theirs
          .day
          .map_or_else(|| "a place with no day".into(), |day| short_day(day, today()));
        let mine = self.docs.log_on(at).writing.as_ref();
        let has_two = mine.is_some_and(|writing| writing.field.read(cx).value().trim() != theirs.text);
        let mut body = format!("Another Mako moved it to {to}. Mako changed nothing. Pick which day and text to keep.");
        if has_two {
          body.push_str(&format!(
            " The other text is saved in {where_to}.\n\nIn the file \
             now:\n\"{}\"",
            theirs.text
          ));
        }
        (
          format!("This {noun} moved to another day while you were writing"),
          body,
        )
      }
      Ask::Twins => (
        "Mako cannot tell two entries apart".into(),
        "Two entries of that day have the same words. Mako changed neither. Change the words of one of them in log.md, \
         then open this one again. Your text is still here."
          .into(),
      ),
    };
    let choice =
      |id: &'static str, label: &'static str, act: fn(&mut Self, LogPlace, &mut Window, &mut Context<Self>)| {
        button(id, label, palette)
          .on_click(cx.listener(move |this, _, window, cx| act(this, at, window, cx)))
          .px(px(14.0))
          .child(label)
          .test_support()
      };
    let go_on = choice("log-go-on", "Keep writing", |this, at, window, cx| {
      if let Some(writing) = &mut this.docs.log_on_mut(at).writing {
        writing.ask = None;
        if writing.leave.take() == Some(Leave::News) {
          window.focus(&this.banner.news, cx);
        } else {
          writing.field.update(cx, |field, cx| field.focus(window, cx));
        }
      }
      cx.notify();
    });
    let discard = || choice("log-discard", "Discard", Self::close_entry);
    let buttons = match ask {
      Ask::Conflict(_) | Ask::Moved(_) => {
        let theirs = if matches!(ask, Ask::Moved(_)) {
          "Take the other"
        } else {
          "Take the file’s"
        };
        vec![
          choice("log-mine", "Keep mine", |this, at, window, cx| {
            this.settle_entry(at, true, window, cx)
          }),
          choice("log-theirs", theirs, |this, at, window, cx| {
            this.settle_entry(at, false, window, cx);
          }),
          go_on,
        ]
      }
      Ask::Discard => vec![discard(), go_on],
      Ask::Failed(_) => vec![choice("log-again", "Try again", Self::save_entry), go_on],
      Ask::Gone => vec![
        choice("log-write-again", "Save", |this, at, window, cx| {
          if let Some(writing) = &mut this.docs.log_on_mut(at).writing {
            writing.before = None;
          }
          this.save_entry(at, window, cx);
        }),
        discard(),
        go_on,
      ],
      Ask::Leave => vec![choice("log-save-first", "Save", Self::save_entry), discard(), go_on],
      Ask::Twins => vec![go_on, discard()],
    };
    div()
      .id("log-ask")
      .aria_label(format!("{title}. {body}"))
      .border_2()
      .border_color(palette.warn)
      .flex()
      .flex_col()
      .gap(px(8.0))
      .px(px(14.0))
      .py(px(12.0))
      .role(Role::AlertDialog)
      .child(div().max_w_full().text_color(palette.warn).child(title))
      .child(div().max_w_full().child(body))
      .child(div().flex().flex_wrap().gap(px(8.0)).children(buttons))
      .test_support()
  }

  /// Answers which of two texts stays. The other one goes in a file beside the log first.
  fn settle_entry(&mut self, at: LogPlace, keeps_mine: bool, window: &mut Window, cx: &mut Context<Self>) {
    let Some(writing) = &mut self.docs.log_on_mut(at).writing else {
      return;
    };
    let Some(Ask::Conflict(theirs) | Ask::Moved(theirs)) = &writing.ask else {
      return;
    };
    let theirs = theirs.clone();
    let mine = writing.field.read(cx).value();
    // After a move alone, no words are left over.
    if theirs.text == mine.trim() {
      return self.end_conflict(at, theirs, keeps_mine, window, cx);
    }
    let left = if keeps_mine {
      theirs.text.clone()
    } else {
      mine.to_string()
    };
    let ask = writing.ask.take();
    writing.is_saving = true;
    let (monitor, log, form) = (self.monitor.clone(), writing.log.clone(), writing.form.clone());
    let keeping = cx
      .background_executor()
      .spawn(async move { monitor.keep_aside(&log, FILE, &left) });
    cx.spawn_in(window, async move |this, cx| {
      let kept = keeping.await;
      let _ = this.update_in(cx, |this, window, cx| {
        let writing = this.docs.log_on_mut(at).writing.as_mut();
        let Some(writing) = writing.filter(|writing| writing.form == form) else {
          return;
        };
        writing.is_saving = false;
        cx.notify();
        if let Err(problem) = kept {
          writing.ask = Some(Ask::Failed(problem));
        } else if !keeps_mine && writing.field.read(cx).value() != mine {
          // The user went on writing meanwhile, and those words are in no file.
          writing.ask = ask;
        } else {
          this.end_conflict(at, theirs, keeps_mine, window, cx);
        }
      });
    })
    .detach();
    cx.notify();
  }

  /// Goes on after a save from this form. `saved` is the text and the day that were sent.
  fn take_noted(
    &mut self,
    (at, form): (LogPlace, &FocusHandle),
    noted: Result<Noted, Problem>,
    saved: (SharedString, SharedString),
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let is_shown = self.shows_log(at);
    let writing = self.docs.log_on_mut(at).writing.as_mut();
    let Some(writing) = writing.filter(|writing| writing.form == *form) else {
      return;
    };
    writing.is_saving = false;
    cx.notify();
    let id = match noted {
      Ok(Noted::Done(id)) => id,
      Ok(Noted::Changed(Some(theirs))) => {
        let has_moved =
          writing.before.is_some() && matches!(writing.target, Target::Yours(..)) && theirs.day != writing.found;
        writing.ask = Some(if has_moved {
          Ask::Moved(theirs)
        } else {
          Ask::Conflict(theirs)
        });
        return;
      }
      Ok(Noted::Changed(None)) => {
        writing.ask = Some(Ask::Gone);
        return;
      }
      Ok(Noted::Twins) => {
        writing.ask = Some(Ask::Twins);
        return;
      }
      Err(problem) => {
        writing.ask = Some(Ask::Failed(problem));
        return;
      }
    };
    let is_comment = matches!(writing.target, Target::Comment(_));
    let said = match (at, is_comment) {
      (LogPlace::Changes, false) => format!("Entry saved for {}.", subject(&writing.log)),
      (LogPlace::Changes, true) => format!("Comment saved on {}.", subject(&writing.log)),
      (_, true) => "Comment saved.".into(),
      (_, false) => "Entry saved.".into(),
    };
    let key = Key {
      log: writing.log.clone(),
      name: id.clone().into(),
    };
    if (writing.field.read(cx).value(), writing.day(cx)) != saved {
      // The user went on writing while Mako saved.
      if !is_comment {
        writing.target = Target::Yours(key, id);
      }
      writing.before = Some(saved.0.trim().to_owned());
      writing.found = format::read_day(&saved.1, today());
      writing.from = saved;
      writing.ask = writing.leave.is_some().then_some(Ask::Leave);
      return self.read_log_now(at, None, cx);
    }
    let leave = writing.leave.take();
    let log = self.docs.log_on_mut(at);
    log.writing = None;
    log.undo = None;
    log.said = Some(said);
    if let Some(leave) = leave {
      self.read_log_now(at, None, cx);
      return self.finish_leave(leave, window, cx);
    }
    log.set_current(key.clone());
    if is_shown {
      log.take_focus(window, cx);
    }
    // An entry can go to another day, but a comment is where the user wrote it.
    self.read_log_now(at, (!is_comment).then_some(key), cx);
  }

  fn undo_delete(&mut self, at: LogPlace, window: &mut Window, cx: &mut Context<Self>) {
    let Some(undo) = &self.docs.log_on(at).undo else {
      return;
    };
    let (change, of, noun) = (undo.change.clone(), undo.log.clone(), undo.noun.clone());
    let monitor = self.monitor.clone();
    let writing = cx.background_executor().spawn(async move {
      let noted = monitor.note(&of, &change);
      (of, noted)
    });
    cx.spawn_in(window, async move |this, cx| {
      let (of, noted) = writing.await;
      let _ = this.update_in(cx, |this, window, cx| {
        let is_shown = this.shows_log(at);
        let log = this.docs.log_on_mut(at);
        if !log.has(&of) || (at == LogPlace::Changes && !is_shown) {
          return;
        }
        let mut key = None;
        match noted {
          Ok(Noted::Done(id)) => {
            log.undo = None;
            log.said = None;
            if is_shown {
              log.take_focus(window, cx);
            }
            key = Some(Key {
              log: of,
              name: id.into(),
            });
          }
          Ok(Noted::Changed(_) | Noted::Twins) => {
            log.said = Some(format!(
              "Somebody wrote another {noun} there meanwhile, so yours did not come back."
            ));
          }
          Err(problem) => {
            log.said = Some(format!("Your {noun} did not come back: {}.", reason(&problem)));
          }
        }
        this.read_log_now(at, key, cx);
      });
    })
    .detach();
  }

  /// Opens the form with these words for a log.
  fn write(
    &mut self,
    (at, of): (LogPlace, Arc<LogOf>),
    target: Target,
    text: Option<String>,
    day: Option<Date>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let open = self.docs.log_on_mut(at).writing.as_mut();
    if let Some(writing) = open.filter(|writing| writing.is_dirty(cx) || writing.is_saving) {
      // One form at a time. This leads back to the words that are not saved.
      if !writing.is_saving {
        writing.ask = Some(Ask::Leave);
      }
      window.focus(&writing.focus, cx);
      return cx.notify();
    }
    let hint = match target {
      Target::Comment(_) => "Why did this change?",
      _ => "What changed that Mako cannot see?",
    };
    let from = SharedString::from(text.clone().unwrap_or_default());
    let field = cx.new(|cx| {
      TextareaState::new(window, cx)
        .default_value(from.clone())
        .placeholder(hint)
    });
    field.update(cx, |field, cx| {
      field.set_scrollbar_renderer(Some(scroll::field()));
      field.focus(window, cx);
    });
    cx.observe(&field, |_, _, cx| cx.notify()).detach();
    let has_date = !matches!(target, Target::Comment(_));
    let found = day;
    let day = SharedString::from(day.map_or_else(String::new, |day| day.strftime("%-d %b %Y").to_string()));
    let date = has_date.then(|| {
      let date = cx.new(|cx| {
        InputState::new(window, cx)
          .default_value(day.clone())
          .placeholder("27 Dec 2026")
      });
      cx.observe(&date, |_, _, cx| cx.notify()).detach();
      date
    });
    let log = self.docs.log_on_mut(at);
    log.said = None;
    log.hidden = None;
    if at == LogPlace::Changes {
      log.about.select(Some((*of).clone()), self.settings.hosts());
    }
    log.writing = Some(Writing {
      ask: None,
      before: text,
      date,
      error: None,
      field,
      focus: cx.focus_handle().tab_index(0).tab_stop(true),
      form: cx.focus_handle(),
      found,
      from: (from, day),
      is_saving: false,
      leave: None,
      log: of,
      rename: None,
      target,
    });
    cx.notify();
    // The form makes its entry taller, and only a frame tells how much.
    cx.on_next_frame(window, move |this, _, cx| {
      this.docs.log_on(at).reveal_form();
      cx.notify();
    });
  }

  fn write_block(&self, at: LogPlace) -> Option<String> {
    if at == LogPlace::Host {
      return None;
    }
    let log = &self.docs.changes;
    let writing = log.writing.as_ref()?;
    if log.about.of.is_none() {
      return Some("Pick what it is about.".into());
    }
    self.cannot_write(&writing.log)
  }
}

/// What the user writes.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Target {
  Comment(Entry),
  New,
  /// An entry of theirs, by its key on the screen and its ID in the file.
  Yours(Key, String),
}

impl Target {
  const fn noun(&self) -> &'static str {
    match self {
      Self::Comment(_) => "comment",
      Self::New | Self::Yours(..) => "entry",
    }
  }
}

/// Words that went from the log, for the user to take back.
pub(super) struct Undo {
  change: Change,
  focus: FocusHandle,
  /// The log that they were in.
  log: Arc<LogOf>,
  noun: String,
}

/// The form that is open.
pub(super) struct Writing {
  ask: Option<Ask>,
  /// What the file had when the form opened, or nothing for something new.
  before: Option<String>,
  /// The day of an entry, as the user types it.
  date: Option<Entity<InputState>>,
  error: Option<&'static str>,
  field: Entity<TextareaState>,
  /// The focus of the button that saves.
  focus: FocusHandle,
  /// The focus of the whole form, which keeps it alive while it is out of view.
  form: FocusHandle,
  /// The day that the entry is under in the file, as far as Mako knows.
  found: Option<Date>,
  /// The text and the day at the start.
  from: (SharedString, SharedString),
  is_saving: bool,
  /// Where the user goes once this is saved.
  leave: Option<Leave>,
  /// The log that it goes to.
  log: Arc<LogOf>,
  rename: Option<String>,
  target: Target,
}

impl Writing {
  pub(super) fn can_choose(&self) -> bool {
    self.target == Target::New && !self.is_saving
  }

  pub(super) fn choose(&mut self, of: LogOf) {
    if self.can_choose() {
      self.log = Arc::new(of);
      self.rename = None;
    }
  }

  pub(super) fn follow(&mut self, of: Option<&LogOf>) {
    if let Some(of) = of
      && *self.log != *of
    {
      self.rename = Some(format!("{} is now called {}.", subject(&self.log), subject(of)));
      self.log = Arc::new(of.clone());
      if let Target::Yours(key, _) = &mut self.target {
        key.log = self.log.clone();
      }
    }
  }

  pub fn form(&self) -> &FocusHandle {
    &self.form
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    let is_dated = self
      .date
      .as_ref()
      .is_some_and(|date| date.focus_handle(cx).is_focused(window));
    is_dated || self.field.focus_handle(cx).is_focused(window)
  }

  /// The key of the entry that has the form, or nothing for a new one.
  pub fn key(&self) -> Option<Key> {
    match &self.target {
      Target::Comment(entry) => Some(Key {
        log: self.log.clone(),
        name: entry.id().clone().into(),
      }),
      Target::New => None,
      Target::Yours(key, _) => Some(key.clone()),
    }
  }

  fn day(&self, cx: &App) -> SharedString {
    self
      .date
      .as_ref()
      .map_or_else(SharedString::default, |date| date.read(cx).value())
  }

  fn is_dirty(&self, cx: &App) -> bool {
    self.field.read(cx).value() != self.from.0 || self.day(cx) != self.from.1
  }
}

fn subject(of: &LogOf) -> &str {
  match of {
    LogOf::Host(name) => name,
    LogOf::Lab => "the whole lab",
  }
}
