//! What the user writes in the change log: entries of their own, and comments on those of Mako.

use std::sync::Arc;

use gpui_kit::{
  App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Role,
  SharedString, Stateful, StatefulInteractiveElement, Styled, TestSupportExt, Window,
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
  pub(super) fn add_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.docs.log.page.reset();
    self.write(self.docs.log.log(), Target::New, None, Some(today()), window, cx);
  }

  /// Opens the form for the comment on the entry that the keyboard is on.
  pub(super) fn comment_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(thing) = self.docs.log.here()
      && let ItemKind::Found {
        comment,
        entry,
      } = &thing.item.kind
      && thing.changes().is_some()
      && self.settings.docs().is_some()
      && self.can_write_log(&thing.key.log)
    {
      let log = thing.key.log.clone();
      self.write(log, Target::Comment(entry.clone()), comment.clone(), None, window, cx);
    }
  }

  /// The buttons under the words of the user: "Edit" and "Delete", or "Comment" for an entry of Mako that has none.
  pub(super) fn log_buttons(&self, thing: &Thing, can_write: bool, cx: &Context<Self>) -> Option<Div> {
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
        .text_size(px(18.0))
        .when(!can_write, |button| button.cursor_default().opacity(0.4))
    };
    let (key, at) = (&thing.key, thing.day);
    let [comment, edit, delete] = names;
    let write = {
      let (log, target, text) = (key.log.clone(), target.clone(), text.clone());
      cx.listener(move |this: &mut Self, _: &gpui_kit::ClickEvent, window, cx| {
        if can_write {
          let day = match target {
            Target::Comment(_) => None,
            _ => at,
          };
          this.write(log.clone(), target.clone(), text.clone(), day, window, cx);
        }
      })
    };
    let row = div().flex().flex_wrap().gap(px(8.0)).mt(px(4.0));
    let Some(text) = text else {
      return Some(
        row.child(
          quiet(format!("log comment {key}"), comment)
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
        day: at.unwrap_or_else(today),
        from: at,
        id,
      },
    };
    Some(
      row
        .child(
          quiet(format!("log edit {key}"), edit)
            .on_click(write)
            .child("Edit")
            .test_support()
            .a11y_disabled(!can_write),
        )
        .child(
          quiet(format!("log delete {key}"), delete)
            .on_click(cx.listener(move |this, _, window, cx| {
              if can_write {
                this.delete_words(log.clone(), place.clone(), text.clone(), noun, window, cx);
              }
            }))
            .child("Delete")
            .test_support()
            .a11y_disabled(!can_write),
        ),
    )
  }

  /// The form, where it is open.
  pub(super) fn log_form(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
    let palette = &self.palette;
    let writing = self.docs.log.writing.as_ref()?;
    let is_comment = matches!(writing.target, Target::Comment(_));
    let title = match (&writing.target, &writing.before) {
      (Target::Comment(_), None) => "Comment on this entry",
      (Target::Comment(_), Some(_)) => "Edit your comment",
      (Target::New, _) => "Add an entry",
      (Target::Yours(..), _) => "Edit your entry",
    };
    let is_dirty = writing.is_dirty(cx);
    let is_off = writing.is_saving || (!is_dirty && writing.field.read(cx).value().trim().is_empty());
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
      .h(px(130.0))
      .line_height(relative(1.4))
      .text_size(px(20.0));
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
            div().bg(palette.panel).border_2().border_color(palette.line).w(px(170.0)).child(
              Input::new(date)
                .appearance(false)
                .aria_label("Day it happened, such as 27 Dec 2026")
                .h(px(40.0))
                .text_size(px(19.0)),
            ),
          )
          .child(div().text_size(px(18.0)).child("A day, with no time."))
      }))
      .child(div().max_w_full().text_color(palette.muted).text_size(px(18.0)).child(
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
      .children(writing.ask.as_ref().map(|ask| self.log_ask(ask, writing.target.noun(), cx)))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(8.0))
          .items_center()
          .child(
            button("log-save", "Save", palette)
              .border_color(palette.accent)
              .on_click(cx.listener(|this, _, window, cx| this.save_entry(window, cx)))
              .px(px(14.0))
              .track_focus(&writing.focus)
              .when(is_off, |button| button.cursor_default().opacity(0.4))
              .child("Save")
              .test_support()
              .a11y_disabled(is_off),
          )
          .child(
            button("log-cancel", "Cancel", palette)
              .on_click(cx.listener(|this, _, window, cx| match &mut this.docs.log.writing {
                Some(writing) if writing.is_dirty(cx) && !writing.is_saving => {
                  writing.ask = Some(Ask::Discard);
                  cx.notify();
                }
                _ => this.close_entry(window, cx),
              }))
              .px(px(14.0))
              .when(writing.is_saving, |button| button.cursor_default().opacity(0.4))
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
  pub(super) fn log_writer(&self, can_write: bool, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let log = &self.docs.log;
    let is_adding = log
      .writing
      .as_ref()
      .is_some_and(|writing| writing.target == Target::New);
    let line = match (&log.said, can_write) {
      (_, false) => "You cannot write now: the change log may not be written.".to_owned(),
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
          return writer.children(self.log_form(cx));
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
                    this.add_entry(window, cx);
                  }
                }))
                .px(px(14.0))
                .tooltip(|window, cx| {
                  gpui_kit::component::tooltip::Tooltip::new("Press w to add an entry").build(window, cx)
                })
                .track_focus(&log.add_focus)
                .when(!can_write, |button| button.cursor_default().opacity(0.4))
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
            ),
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
              .on_click(cx.listener(|this, _, window, cx| this.undo_delete(window, cx)))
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
    let Some(writing) = &mut self.docs.log.writing else {
      self.docs.log.undo = None;
      self.docs.log.said = None;
      return true;
    };
    if !writing.is_dirty(cx) && !writing.is_saving {
      self.docs.log.writing = None;
      return true;
    }
    writing.leave = Some(leave);
    if !writing.is_saving {
      writing.ask = Some(Ask::Leave);
      window.focus(&writing.focus, cx);
    }
    cx.notify();
    false
  }

  /// Keeps words that are not saved in a file beside the log, when nobody can answer any more.
  pub(super) fn rescue_entry(&self, cx: &App) {
    let log = &self.docs.log;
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

  /// Saves what the form holds.
  pub(super) fn save_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(writing) = &mut self.docs.log.writing else {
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
    let (monitor, log) = (self.monitor.clone(), writing.log.clone());
    let saving = cx
      .background_executor()
      .spawn(async move { monitor.note(&log, &change) });
    cx.spawn_in(window, async move |this, cx| {
      let noted = saving.await;
      let _ = this.update_in(cx, |this, window, cx| {
        this.take_noted(noted, (typed, typed_day), window, cx)
      });
    })
    .detach();
  }

  /// Ends the form without a save, unless one is on its way. Its result is for this form alone.
  fn close_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(writing) = self.docs.log.writing.take_if(|writing| !writing.is_saving) else {
      return;
    };
    cx.notify();
    if let Some(leave) = writing.leave {
      return self.finish_leave(leave, window, cx);
    }
    match writing.key() {
      Some(key) => self.docs.log.focus_row(key, window, cx),
      None => window.focus(&self.docs.log.add_focus, cx),
    }
  }

  fn delete_words(
    &mut self,
    of: Arc<LogOf>,
    place: Place,
    text: String,
    noun: &'static str,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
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
        let log = &mut this.docs.log;
        // The log of another host is open now, and this is no news of it.
        if log.log() != of {
          return;
        }
        log.said = None;
        match noted {
          Ok(Noted::Done(_)) => {
            let focus = cx.focus_handle().tab_index(0).tab_stop(true);
            window.focus(&focus, cx);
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
        this.read_log_now(None, cx);
      });
    })
    .detach();
  }

  fn log_ask(&self, ask: &Ask, noun: &'static str, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let (title, body) = match ask {
      Ask::Conflict(theirs) => (
        format!("This {noun} changed outside Mako while you were writing"),
        format!(
          "In the file now:\n\"{}\"\n\nPick which text to keep. The other one is saved in the docs folder, in a file \
           named \"log (not kept, …).md\".",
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
        let mine = self.docs.log.writing.as_ref();
        let has_two = mine.is_some_and(|writing| writing.field.read(cx).value().trim() != theirs.text);
        let mut body = format!("Another Mako moved it to {to}. Mako changed nothing. Pick which day and text to keep.");
        if has_two {
          body.push_str(&format!(
            " The other text is saved in the docs folder, in a file named \"log (not kept, …).md\".\n\nIn the file \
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
    let choice = |id: &'static str, label: &'static str, act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
      button(id, label, palette)
        .on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
        .px(px(14.0))
        .child(label)
        .test_support()
    };
    let go_on = choice("log-go-on", "Keep writing", |this, window, cx| {
      if let Some(writing) = &mut this.docs.log.writing {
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
          choice("log-mine", "Keep mine", |this, window, cx| {
            this.settle_entry(true, window, cx)
          }),
          choice("log-theirs", theirs, |this, window, cx| {
            this.settle_entry(false, window, cx);
          }),
          go_on,
        ]
      }
      Ask::Discard => vec![discard(), go_on],
      Ask::Failed(_) => vec![choice("log-again", "Try again", Self::save_entry), go_on],
      Ask::Gone => vec![
        choice("log-write-again", "Save", |this, window, cx| {
          if let Some(writing) = &mut this.docs.log.writing {
            writing.before = None;
          }
          this.save_entry(window, cx);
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
  fn settle_entry(&mut self, keeps_mine: bool, window: &mut Window, cx: &mut Context<Self>) {
    let Some(writing) = &mut self.docs.log.writing else {
      return;
    };
    let Some(Ask::Conflict(theirs) | Ask::Moved(theirs)) = &writing.ask else {
      return;
    };
    let theirs = theirs.clone();
    let mine = writing.field.read(cx).value();
    let left = if keeps_mine { &theirs.text } else { mine.as_str() };
    // After a move alone, no words are left over.
    if theirs.text != mine.trim()
      && let Err(problem) = self.monitor.keep_aside(&writing.log, FILE, left)
    {
      writing.ask = Some(Ask::Failed(problem));
      return cx.notify();
    }
    if keeps_mine {
      writing.before = Some(theirs.text);
      writing.found = theirs.day;
      self.save_entry(window, cx);
    } else {
      self.read_log_now(None, cx);
      self.close_entry(window, cx);
    }
  }

  /// Goes on after a save. `saved` is the text and the day that were sent.
  fn take_noted(
    &mut self,
    noted: Result<Noted, Problem>,
    saved: (SharedString, SharedString),
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let Some(writing) = &mut self.docs.log.writing else {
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
    let said = if is_comment { "Comment saved." } else { "Entry saved." };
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
      return self.read_log_now(None, cx);
    }
    let leave = writing.leave.take();
    let log = &mut self.docs.log;
    log.writing = None;
    log.undo = None;
    log.said = Some(said.into());
    if let Some(leave) = leave {
      self.read_log_now(None, cx);
      return self.finish_leave(leave, window, cx);
    }
    log.focus_row(key.clone(), window, cx);
    // An entry can go to another day, but a comment is where the user wrote it.
    self.read_log_now((!is_comment).then_some(key), cx);
  }

  fn undo_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(undo) = &self.docs.log.undo else {
      return;
    };
    let (change, of, noun) = (undo.change.clone(), undo.log.clone(), undo.noun);
    let monitor = self.monitor.clone();
    let writing = cx.background_executor().spawn(async move {
      let noted = monitor.note(&of, &change);
      (of, noted)
    });
    cx.spawn_in(window, async move |this, cx| {
      let (of, noted) = writing.await;
      let _ = this.update_in(cx, |this, window, cx| {
        if this.docs.log.log() != of {
          return;
        }
        let mut key = None;
        match noted {
          Ok(Noted::Done(id)) => {
            this.docs.log.undo = None;
            this.docs.log.take_focus(window, cx);
            key = Some(Key {
              log: of,
              name: id.into(),
            });
          }
          Ok(Noted::Changed(_) | Noted::Twins) => {
            this.docs.log.said = Some(format!(
              "Somebody wrote another {noun} there meanwhile, so yours did not come back."
            ));
          }
          Err(problem) => {
            this.docs.log.said = Some(format!("Your {noun} did not come back: {}.", reason(&problem)));
          }
        }
        this.read_log_now(key, cx);
      });
    })
    .detach();
  }

  /// Opens the form with these words for a log.
  fn write(
    &mut self,
    of: Arc<LogOf>,
    target: Target,
    text: Option<String>,
    day: Option<Date>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    if self
      .docs
      .log
      .writing
      .as_ref()
      .is_some_and(|writing| writing.is_dirty(cx) || writing.is_saving)
    {
      // One form at a time. This leads back to the words that are not saved.
      if let Some(writing) = &mut self.docs.log.writing {
        if !writing.is_saving {
          writing.ask = Some(Ask::Leave);
        }
        window.focus(&writing.focus, cx);
      }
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
    let log = &mut self.docs.log;
    log.said = None;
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
      target,
    });
    cx.notify();
    // The form makes its entry taller, and only a frame tells how much.
    cx.on_next_frame(window, |this, _, cx| {
      this.docs.log.reveal_form();
      cx.notify();
    });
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
  noun: &'static str,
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
  target: Target,
}

impl Writing {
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
