//! The notes about a host: reading them, writing them, and what to do with text that is not saved.

use std::{
  rc::Rc,
  sync::Arc,
  time::{Duration, Instant},
};

use gpui_kit::{
  App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Role,
  SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
  base::{
    A11yDisabledExt,
    input::{IndentInline, InputEvent, OutdentInline, TextareaState},
  },
  component::{input::Textarea, tooltip::Tooltip},
  div,
  prelude::FluentBuilder,
  px, relative,
};
use mako_config::DocsTab;
use mako_docs::{Notes, Problem, Saved, notes::STARTER};
use mako_monitor::{HostState, LogOf};

use super::{LogPlace, blank};
use crate::{
  app::Mako,
  diagram::drawings::Drawings,
  format,
  leave::Way,
  markdown::{Document, View},
  screens::Screen,
  scroll,
  updates::Action,
  widget::{button, heading, link, panel, panel_header, segment},
};

/// How many blocks of long notes show before the user asks for more.
const BLOCKS: usize = 300;
/// How often Mako looks for a change from outside while notes show.
const EVERY: Duration = Duration::from_secs(2);
/// The name of the file, as the user sees it.
const FILE: &str = "notes.md";

/// What Mako asks or says under the text.
enum Ask {
  /// The file holds another text now.
  Conflict(Notes),
  Discard,
  Failed(Problem),
  Leave,
}

struct Edit {
  ask: Option<Ask>,
  /// The file as it was when this edit started, or when it was saved last.
  before: Notes,
  field: Entity<TextareaState>,
  /// The text of the field at that time.
  from: SharedString,
  /// The end of the edit, once the text is saved.
  leave: Option<Leave>,
  preview: Option<Arc<Document>>,
  saved_at: Option<i64>,
  /// The text that is on its way to the file.
  saving: Option<SharedString>,
}

impl Edit {
  fn is_dirty(&self, cx: &App) -> bool {
    self.field.read(cx).value() != self.from
  }
}

/// Where the user wants to go from text that is not saved.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Leave {
  Close,
  Entry(Arc<super::log::Thing>),
  Go(Screen),
  Import,
  Live,
  News,
  Quit,
  Restart,
  Tab(DocsTab),
}

impl Mako {
  /// Starts to write the notes of the open host.
  pub(super) fn edit_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(edit) = &self.docs.notes.edit {
      edit.field.update(cx, |field, cx| field.focus(window, cx));
      return;
    }
    let Some(Ok(seen)) = &self.docs.notes.seen else {
      return;
    };
    let before = seen.notes.clone();
    // A file with the headings alone, or none, starts with them.
    let text = if before.is_empty() {
      STARTER.to_owned()
    } else {
      before.text()
    };
    let from = SharedString::from(text);
    let field = cx.new(|cx| TextareaState::new(window, cx).default_value(from.clone()));
    field.update(cx, |field, cx| {
      field.set_scrollbar_renderer(Some(scroll::field()));
      field.focus(window, cx);
    });
    cx.subscribe(&field, |this, _, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change) {
        if let Some(edit) = &mut this.docs.notes.edit {
          edit.saved_at = None;
        }
        cx.notify();
      }
    })
    .detach();
    self.docs.notes.line = None;
    self.docs.notes.edit = Some(Edit {
      ask: None,
      before,
      field,
      from,
      leave: None,
      preview: None,
      saved_at: None,
      saving: None,
    });
    cx.notify();
  }

  pub(super) fn finish_leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
    self.docs.notes.edit = None;
    match leave {
      Leave::Close => window.remove_window(),
      Leave::Entry(thing) => self.visit_entry(thing, window, cx),
      Leave::Go(screen) => self.go(screen, window, cx),
      Leave::Import => self.leave(Way::Import, window, cx),
      Leave::Live => self.show_docs(false, window, cx),
      Leave::News => self.leave(Way::News, window, cx),
      Leave::Quit => cx.quit(),
      Leave::Restart => self.run_update_action(Action::Restart, window, cx),
      Leave::Tab(tab) => self.show_tab(tab, window, cx),
    }
  }

  /// Looks for a change to the notes that show. The answer comes later, since a share can be slow.
  pub(crate) fn follow_notes(&mut self, cx: &mut Context<Self>) {
    let now = cx.background_executor().now();
    let notes = &mut self.docs.notes;
    let is_due = notes
      .asked
      .is_none_or(|(at, is_waiting)| !is_waiting && now.duration_since(at) >= EVERY);
    let is_shown = matches!(&self.screen, Screen::Host(name) if *name == notes.host);
    if !is_due || !is_shown || !self.docs.shows(DocsTab::Notes) || self.settings.docs().is_none() {
      return;
    }
    let (turn, look) = self.start_look(now);
    let reading = cx.background_executor().spawn(async move { look() });
    cx.spawn(async move |this, cx| {
      let read = reading.await;
      let _ = this.update(cx, |this, cx| this.take_look(turn, read, cx));
    })
    .detach();
  }

  /// Whether the user may leave the page now. With text that is not saved, Mako asks first and
  /// goes on after the answer.
  pub(crate) fn may_leave(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) -> bool {
    self.docs.notes.drawings.full = None;
    let Some(edit) = &mut self.docs.notes.edit else {
      return self.may_leave_log(leave, window, cx);
    };
    if !edit.is_dirty(cx) && edit.saving.is_none() {
      self.docs.notes.edit = None;
      return true;
    }
    edit.leave = Some(leave);
    // A save on its way goes on to the end, and then Mako leaves.
    if edit.saving.is_none() {
      edit.ask = Some(Ask::Leave);
      window.focus(&self.docs.notes.answer, cx);
    }
    cx.notify();
    false
  }

  pub(crate) fn note_diagrams(&mut self, cx: &mut Context<Self>) {
    let shown = self.docs.shows(DocsTab::Notes) && self.settings.docs().is_some();
    let notes = &mut self.docs.notes;
    let on_page = shown && matches!(&self.screen,Screen::Host(name) if name==&notes.host);
    if !on_page || notes.edit.as_ref().is_some_and(|edit| edit.ask.is_some()) {
      notes.drawings.full = None;
    }
    let document = if !on_page {
      None
    } else if let Some(edit) = &notes.edit {
      edit.preview.clone()
    } else {
      notes
        .seen
        .as_ref()
        .and_then(|seen| seen.as_ref().ok())
        .map(|seen| seen.document.clone())
    };
    let custom = self.palette.face.custom;
    let scale = self.text_scale * if custom { 0.8 } else { 1. };
    notes.drawings.sync(document, self.palette, &self.fonts, scale, cx);
  }

  /// The panel with the notes: to read, or to write.
  pub(super) fn notes_panel(&self, host: &HostState, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let notes = &self.docs.notes;
    let has_folder = self.settings.docs().is_some();
    let problems = self.docs_problems(cx);
    let can_edit =
      has_folder && notes.edit.is_none() && matches!(&notes.seen, Some(Ok(seen)) if !seen.notes.is_empty());
    let head = panel_header(palette)
      .child(heading("Notes", 13.0, palette))
      .when(can_edit, |head| {
        head.child(
          button("edit-notes", "Edit", palette)
            .ml_auto()
            .on_click(cx.listener(|this, _, window, cx| this.edit_notes(window, cx)))
            .tooltip(|window, cx| Tooltip::new("Press e to edit").build(window, cx))
            .track_focus(&notes.focus)
            .child("Edit")
            .test_support(),
        )
      });
    let panel = panel(palette).child(head);
    if !has_folder {
      return panel.child(self.docs_first_use(cx));
    }
    let panel = panel.children(
      problems
        .into_iter()
        .map(|problem| problem.mt(px(16.0)).mx(px(20.0)).test_support()),
    );
    match (&notes.edit, &notes.seen) {
      (Some(edit), _) => panel.child(self.notes_editor(edit, cx)),
      (None, Some(Ok(seen))) => panel.child(self.notes_read(seen, cx)),
      (None, Some(Err(problem))) => panel.child(self.notes_blocked(host, problem, cx)),
      (None, None) => panel.child(blank("notes-waiting", "Reading the notes…", "", palette)),
    }
  }

  /// Keeps text that is not saved in a file beside the notes, when the system ends Mako and nobody can answer.
  pub(crate) fn rescue_notes(&self, cx: &App) {
    self.rescue_entry(cx);
    let notes = &self.docs.notes;
    if let Some(edit) = notes.edit.as_ref().filter(|edit| edit.is_dirty(cx))
      && let Err(problem) =
        self
          .monitor
          .keep_aside(&LogOf::Host(notes.host.clone()), FILE, &edit.field.read(cx).value())
    {
      log::error!("{}: the notes that were not saved are lost: {problem}", notes.host);
    }
  }

  /// Saves what the user writes, in the notes or in the log.
  pub(crate) fn save_docs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let places = [LogPlace::Host, LogPlace::Changes];
    match places.into_iter().find(|at| self.docs.log_on(*at).is_writing()) {
      Some(at) => self.save_entry(at, window, cx),
      None => self.save_notes(window, cx),
    }
  }

  /// Saves the notes that the user writes.
  pub(crate) fn save_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let host = self.docs.notes.host.clone();
    let Some(edit) = &mut self.docs.notes.edit else {
      return;
    };
    let text = edit.field.read(cx).value();
    if edit.saving.is_some() || text == edit.from {
      return;
    }
    edit.ask = None;
    edit.saving = Some(text.clone());
    let (monitor, before) = (self.monitor.clone(), edit.before.clone());
    let saving = cx.background_executor().spawn(async move {
      let saved = monitor.save_notes(&host, &before, &text);
      saved.map(|saved| match saved {
        Saved::Changed(notes) => Err(notes),
        Saved::Done(notes) => Ok(Seen {
          document: Arc::new(Document::parse(&notes.text())),
          notes,
        }),
      })
    });
    cx.spawn_in(window, async move |this, cx| {
      let saved = saving.await;
      let _ = this.update_in(cx, |this, window, cx| this.take_saved(saved, window, cx));
    })
    .detach();
    cx.notify();
  }

  /// Ends the edit without a save, unless one is on its way. Its result is for this edit alone.
  fn close_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(edit) = self.docs.notes.edit.take_if(|edit| edit.saving.is_none()) else {
      return;
    };
    match edit.leave {
      Some(leave) => self.finish_leave(leave, window, cx),
      None => window.focus(&self.docs.notes.focus, cx),
    }
    cx.notify();
  }

  fn notes_ask(&self, edit: &Edit, ask: &Ask, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let name = &self.docs.notes.host;
    let (title, body) = match ask {
      Ask::Conflict(_) => (
        format!("{FILE} changed outside Mako while you were writing"),
        "Pick which text to keep. The other one is not lost: Mako saves it beside the notes in a file of its own, named \
         \"notes (not kept, …).md\"."
          .to_owned(),
      ),
      Ask::Discard => (
        "Discard your changes to these notes?".into(),
        "The file stays as it was.".into(),
      ),
      Ask::Failed(problem) => {
        (
          format!("The notes were not saved: {}", reason(problem)),
          help(problem).into(),
        )
      }
      Ask::Leave => (
        format!("The notes of {name} have changes that are not saved"),
        "Mako asks before you leave them.".into(),
      ),
    };
    let end = |text: &str| {
      let lines: Vec<&str> = text.trim().lines().collect();
      lines[lines.len().saturating_sub(4)..].join("\n")
    };
    let two = match ask {
      Ask::Conflict(theirs) => Some([
        ("Yours, not saved", end(&edit.field.read(cx).value())),
        ("In the file now", end(&theirs.text())),
      ]),
      _ => None,
    };
    let choice = |id: &'static str, label: &'static str, act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
      button(id, label, palette)
        .on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
        .when(id == "notes-go-on", |button| {
          button.track_focus(&self.docs.notes.answer)
        })
        .px(px(16.0))
        .child(label)
        .test_support()
    };
    let save: fn(&mut Self, &mut Window, &mut Context<Self>) = Self::save_notes;
    let discard = |label| choice("notes-discard", label, Self::close_notes);
    let keep_writing = choice("notes-go-on", "Keep writing", |this, window, cx| {
      if let Some(edit) = &mut this.docs.notes.edit {
        edit.ask = None;
        if edit.leave.take() == Some(Leave::News) {
          window.focus(&this.banner.news, cx);
        } else {
          edit.field.update(cx, |field, cx| field.focus(window, cx));
        }
      }
      cx.notify();
    });
    let buttons = match ask {
      Ask::Conflict(_) => vec![
        choice("notes-mine", "Keep mine", |this, window, cx| {
          this.settle_notes(true, window, cx)
        }),
        choice("notes-theirs", "Take the file’s", |this, window, cx| {
          this.settle_notes(false, window, cx);
        }),
        keep_writing,
      ],
      Ask::Discard => vec![discard("Discard"), keep_writing],
      Ask::Failed(_) => vec![choice("notes-again", "Try again", save), keep_writing],
      Ask::Leave => vec![
        choice("notes-save-first", "Save", save),
        discard("Discard"),
        keep_writing,
      ],
    };
    div()
      .id("notes-ask")
      .aria_label(format!("{title}. {body}"))
      .border_2()
      .border_color(palette.warn)
      .flex()
      .flex_col()
      .gap(px(10.0))
      .line_height(relative(1.4))
      .mt(px(16.0))
      .mx(px(20.0))
      .px(px(16.0))
      .py(px(14.0))
      .role(Role::AlertDialog)
      .child(div().text_color(palette.warn).child(title))
      .child(body)
      .children(two.map(|texts| {
        div()
          .flex()
          .flex_wrap()
          .gap(px(12.0))
          .children(texts.map(|(title, text)| {
            div()
              .border_2()
              .border_color(palette.grid)
              .flex_1()
              .min_w(palette.text_width(240.0))
              .max_w_full()
              .px(px(10.0))
              .py(px(8.0))
              .child(div().text_color(palette.strong).child(title))
              .child(
                div()
                  .text_color(palette.muted)
                  .text_size(palette.text_size(18.0))
                  .child(text),
              )
          }))
      }))
      .child(div().flex().flex_wrap().gap(px(8.0)).children(buttons))
      .test_support()
  }

  /// Says why these notes cannot be read.
  fn notes_blocked(&self, host: &HostState, problem: &Problem, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let name = host.host().name();
    let (title, body) = match problem {
      Problem::Broken(_) => (
        format!("Mako cannot read {FILE} as text"),
        "It leaves the file alone. Open the docs folder to look at it.".to_owned(),
      ),
      // The box above has these words already.
      Problem::Full | Problem::Gone | Problem::ReadOnly if self.docs_folder.has_problem() => return div().h(px(16.0)),
      Problem::TooLarge(_) => (
        format!("{FILE} is too large for Mako to open"),
        "It is over 1 MB. Open it in another program.".into(),
      ),
      Problem::Unanswered => (
        format!("Docs named {name} are in the folder already"),
        "Say on Servers whether they are of this host. Then the notes show here.".into(),
      ),
      problem => (
        "Mako cannot read the notes".into(),
        format::sentence(&format!("The reason: {}", reason(problem))),
      ),
    };
    let is_question = *problem == Problem::Unanswered;
    div().child(
      div()
        .id("notes-blocked")
        .aria_label(format!("{title}. {body}"))
        .border_2()
        .border_color(palette.warn)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .items_start()
        .line_height(relative(1.4))
        .m(px(20.0))
        .px(px(16.0))
        .py(px(12.0))
        .role(Role::Alert)
        .child(div().max_w_full().text_color(palette.warn).child(title))
        .child(div().max_w_full().child(body))
        .when(is_question, |notice| {
          notice.child(
            button("docs-answer", "Open Servers", palette)
              .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Servers, window, cx)))
              .child("Open Servers")
              .test_support(),
          )
        })
        .test_support(),
    )
  }

  fn notes_editor(&self, edit: &Edit, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let name = &self.docs.notes.host;
    let is_dirty = edit.is_dirty(cx);
    let is_deleted =
      edit.before.is_there() && matches!(&self.docs.notes.seen, Some(Ok(seen)) if !seen.notes.is_there());
    let status = if edit.saving.is_some() {
      "Saving…".to_owned()
    } else if is_deleted {
      format!("{FILE} was deleted outside Mako. Save writes it again.")
    } else if is_dirty {
      "Changes not saved".into()
    } else if let Some(at) = edit.saved_at {
      format!("Saved at {}", format::time(at, self.settings.clock()))
    } else {
      "No changes".into()
    };
    let is_warning = edit.saving.is_none() && (is_dirty || is_deleted);
    let is_saving = edit.saving.is_some();
    let can_save = is_dirty && !is_saving;
    let is_preview = edit.preview.is_some();
    let views = [("Write", false), ("Preview", true)].map(|(label, preview)| {
      segment(label, label, is_preview == preview, preview, palette)
        .on_click(cx.listener(move |this, _, window, cx| this.show_preview(preview, window, cx)))
        .test_support()
    });
    let cancel = if is_dirty { "Cancel" } else { "Close" };
    div()
      .flex()
      .flex_col()
      .child(
        div()
          .border_b_2()
          .border_color(palette.grid)
          .flex()
          .flex_wrap()
          .gap_x(px(16.0))
          .gap_y(px(8.0))
          .items_center()
          .px(px(20.0))
          .py(px(12.0))
          .child(
            div()
              .id("notes-views")
              .aria_label("Write or preview")
              .border_2()
              .border_color(palette.line)
              .flex()
              .role(Role::Group)
              .children(views),
          )
          .child(
            div()
              .id("notes-status")
              .aria_label(status.clone())
              .role(Role::Status)
              .text_color(if is_warning { palette.warn } else { palette.muted })
              .child(status)
              .test_support(),
          ),
      )
      .child(match &edit.preview {
        Some(document) => div()
          .id("notes-preview")
          .aria_label("Preview of the notes")
          .pt(px(16.0))
          .px(px(20.0))
          .role(Role::Group)
          .child(self.notes_view("preview", cx).render(document, self.docs.notes.count))
          .children(self.notes_more(document, cx))
          .into_any_element(),
        None => div()
          .pt(px(16.0))
          .px(px(20.0))
          .child(
            div()
              .bg(palette.ground)
              .border_2()
              .border_color(palette.line)
              .when(palette.face.proportional, |field| {
                field.font_family(crate::widget::TEXT_FONT)
              })
              // Tab goes to the next button and types nothing.
              .capture_action(cx.listener(|_, _: &IndentInline, window, cx| {
                window.focus_next(cx);
                cx.stop_propagation();
              }))
              .capture_action(cx.listener(|_, _: &OutdentInline, window, cx| {
                window.focus_prev(cx);
                cx.stop_propagation();
              }))
              .child(
                Textarea::new(&edit.field)
                  .appearance(false)
                  .aria_label(format!("Notes of {name}, as Markdown"))
                  .h(crate::widget::scaled(420.0))
                  .min_h(px(420.0))
                  .line_height(relative(1.4))
                  .text_size(palette.text_size(20.0)),
              ),
          )
          .into_any_element(),
      })
      .child(
        div()
          .line_height(relative(1.4))
          .pt(px(10.0))
          .px(px(20.0))
          .text_color(palette.muted)
          .text_size(palette.text_size(18.0))
          .child(
            "Markdown: # heading, **bold**, - list, - [ ] task, `code`. A blank line starts a new paragraph. Tab moves \
             on, and Esc goes to the buttons.",
          ),
      )
      .children(edit.ask.as_ref().map(|ask| self.notes_ask(edit, ask, cx)))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(8.0))
          .px(px(20.0))
          .py(px(16.0))
          .child(
            button("save-notes", "Save", palette)
              .border_color(palette.accent)
              .px(px(16.0))
              .track_focus(&self.docs.notes.focus)
              .when(!can_save, |button| palette.disabled(button.cursor_default(), 0.4))
              .on_click(cx.listener(|this, _, window, cx| this.save_notes(window, cx)))
              .child("Save")
              .test_support()
              .a11y_disabled(!can_save),
          )
          .child(
            button("cancel-notes", cancel, palette)
              .on_click(cx.listener(move |this, _, window, cx| {
                match &mut this.docs.notes.edit {
                  Some(edit) if edit.is_dirty(cx) && edit.saving.is_none() => edit.ask = Some(Ask::Discard),
                  _ => this.close_notes(window, cx),
                }
                cx.notify();
              }))
              .px(px(16.0))
              .when(is_saving, |button| palette.disabled(button.cursor_default(), 0.4))
              .child(cancel)
              .test_support()
              .a11y_disabled(is_saving),
          ),
      )
  }

  /// The button that shows more of long notes.
  fn notes_more(&self, document: &Document, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    let (count, all) = (self.docs.notes.count, document.len());
    (all > count).then(|| {
      let label = format!("Show {BLOCKS} more parts of {}", format::count(all));
      link("notes-more".into(), label, &self.palette)
        .on_click(cx.listener(|this, _, _, cx| {
          this.docs.notes.count += BLOCKS;
          cx.notify();
        }))
        .test_support()
    })
  }

  fn notes_read(&self, seen: &Seen, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let body = div().children(self.docs.notes.line.clone().map(|line| {
      div()
        .id("notes-line")
        .aria_label(line.clone())
        .border_b_2()
        .border_color(palette.grid)
        .line_height(relative(1.4))
        .px(px(20.0))
        .py(px(10.0))
        .role(Role::Status)
        .text_color(palette.muted)
        .child(line)
        .test_support()
    }));
    if !seen.notes.is_empty() {
      return body.child(
        div()
          .px(px(20.0))
          .py(px(16.0))
          .child(
            self
              .notes_view("notes", cx)
              .render(&seen.document, self.docs.notes.count),
          )
          .children(self.notes_more(&seen.document, cx)),
      );
    }
    body.child(
      div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .items_start()
        .line_height(relative(1.4))
        .px(px(20.0))
        .py(px(28.0))
        .child(div().text_color(palette.strong).child("No notes yet for this host"))
        .child(div().max_w_full().text_color(palette.muted).child(
          "Write what a machine cannot know: what this host is for and how to fix it. The page starts with four \
           headings.",
        ))
        .child(
          button("start-notes", "Start the notes", palette)
            .border_color(palette.accent)
            .on_click(cx.listener(|this, _, window, cx| this.edit_notes(window, cx)))
            .px(px(16.0))
            .track_focus(&self.docs.notes.focus)
            .child("Start the notes")
            .test_support(),
        ),
    )
  }

  fn notes_view<'a>(&'a self, id: &'static str, cx: &Context<Self>) -> View<'a> {
    let this = cx.entity().downgrade();
    View {
      copied: self.docs.notes.copied.as_deref(),
      drawings: Some((&self.docs.notes.drawings, this.clone())),
      id,
      on_copy: Rc::new(move |code, _, cx| {
        let _ = this.update(cx, |this, cx| {
          this.docs.notes.copied = Some(code.to_owned());
          cx.notify();
        });
      }),
      palette: &self.palette,
    }
  }

  /// Answers which of two texts stays. The other one goes in a file beside the notes first.
  fn settle_notes(&mut self, keeps_mine: bool, window: &mut Window, cx: &mut Context<Self>) {
    let host = self.docs.notes.host.clone();
    let Some(edit) = &mut self.docs.notes.edit else {
      return;
    };
    let Some(Ask::Conflict(theirs)) = &edit.ask else {
      return;
    };
    let theirs = theirs.clone();
    let mine = edit.field.read(cx).value();
    if keeps_mine && theirs.text() == mine.as_str() {
      // The file has this text already, so nothing is left over.
      edit.ask = None;
      edit.saving = Some(mine);
      let seen = Seen {
        document: Arc::new(Document::parse(&theirs.text())),
        notes: theirs,
      };
      return self.take_saved(Ok(Ok(seen)), window, cx);
    }
    let left = if keeps_mine { theirs.text() } else { mine.to_string() };
    edit.ask = None;
    edit.saving = Some(mine);
    let (monitor, field) = (self.monitor.clone(), edit.field.clone());
    let keeping = cx.background_executor().spawn(async move {
      let kept = monitor.keep_aside(&LogOf::Host(host), FILE, &left);
      kept.map(|_| theirs)
    });
    cx.spawn_in(window, async move |this, cx| {
      let kept = keeping.await;
      let _ = this.update_in(cx, |this, window, cx| {
        this.take_kept(&field, kept, keeps_mine, window, cx);
      });
    })
    .detach();
    cx.notify();
  }

  fn show_preview(&mut self, is_preview: bool, window: &mut Window, cx: &mut Context<Self>) {
    let Some(edit) = &mut self.docs.notes.edit else {
      return;
    };
    if is_preview {
      edit.preview = Some(Arc::new(Document::parse(&edit.field.read(cx).value())));
    } else {
      edit.preview = None;
      edit.field.update(cx, |field, cx| field.focus(window, cx));
    }
    cx.notify();
  }

  /// Counts a new look at the notes, and returns its number and what reads the file.
  fn start_look(&mut self, now: Instant) -> (u64, impl FnOnce() -> Result<Seen, Problem> + Send + use<>) {
    let notes = &mut self.docs.notes;
    notes.asked = Some((now, true));
    notes.turn += 1;
    let (monitor, host) = (self.monitor.clone(), notes.host.clone());
    let known = notes.seen.as_ref().and_then(|seen| seen.as_ref().ok()).cloned();
    let look = move || {
      monitor.notes(&host).map(|notes| match known {
        Some(known) if known.notes == notes => known,
        _ => Seen {
          document: Arc::new(Document::parse(&notes.text())),
          notes,
        },
      })
    };
    (notes.turn, look)
  }

  /// Goes on once the text that does not stay is in a file of its own, or could not go there.
  fn take_kept(
    &mut self,
    field: &Entity<TextareaState>,
    kept: Result<Notes, Problem>,
    keeps_mine: bool,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let Some(edit) = self.docs.notes.edit.as_mut().filter(|edit| edit.field == *field) else {
      return;
    };
    let mine = edit.saving.take();
    cx.notify();
    let theirs = match kept {
      Ok(theirs) => theirs,
      Err(problem) => {
        edit.ask = Some(Ask::Failed(problem));
        return;
      }
    };
    if keeps_mine {
      // The text can be the one from the start, and still the file lacks it.
      edit.from = SharedString::from(theirs.text());
      edit.before = theirs;
      self.save_notes(window, cx);
    } else if mine.as_ref() != Some(&field.read(cx).value()) {
      // The user went on writing meanwhile, and those words are in no file.
      edit.ask = Some(Ask::Conflict(theirs));
    } else {
      self.docs.notes.drop_look(cx.background_executor().now());
      self.docs.notes.seen = Some(Ok(Seen {
        document: Arc::new(Document::parse(&theirs.text())),
        notes: theirs,
      }));
      self.close_notes(window, cx);
    }
  }

  /// Takes the answer of a look, unless it is too late.
  fn take_look(&mut self, turn: u64, read: Result<Seen, Problem>, cx: &mut Context<Self>) {
    let notes = &mut self.docs.notes;
    // Any other answer is of a host that the user left, of another folder, or from before a save ended.
    if notes.turn != turn || notes.asked.is_none() {
      return;
    }
    notes.asked = Some((cx.background_executor().now(), false));
    // The save that runs says what the file has now.
    if notes.edit.as_ref().is_none_or(|edit| edit.saving.is_none()) {
      self.take_notes(read, cx);
    }
  }

  /// Takes what Mako read from the file.
  fn take_notes(&mut self, read: Result<Seen, Problem>, cx: &mut Context<Self>) {
    let now = format::time(mako_model::now(), self.settings.clock());
    let notes = &mut self.docs.notes;
    let before = match &notes.seen {
      Some(Ok(seen)) => Some(seen.notes.clone()),
      _ => None,
    };
    if let (Some(before), Ok(read)) = (&before, &read) {
      if *before == read.notes {
        return;
      }
      notes.line = Some(if read.notes.is_there() {
        format!("{FILE} changed outside Mako at {now}. This is the new text.")
      } else {
        format!("{FILE} was deleted outside Mako.")
      });
    } else if notes.seen.as_ref().is_some_and(|seen| match (seen, &read) {
      (Err(before), Err(now)) => before == now,
      _ => false,
    }) {
      return;
    }
    notes.seen = Some(read);
    cx.notify();
  }

  /// Goes on after a save.
  fn take_saved(&mut self, saved: Result<Result<Seen, Notes>, Problem>, window: &mut Window, cx: &mut Context<Self>) {
    let now = mako_model::now();
    let notes = &mut self.docs.notes;
    notes.drop_look(cx.background_executor().now());
    let Some(edit) = &mut notes.edit else {
      return;
    };
    let text = edit.saving.take();
    match saved {
      Ok(Ok(seen)) => {
        edit.before = seen.notes.clone();
        edit.from = text.unwrap_or_default();
        edit.saved_at = Some(now);
        notes.seen = Some(Ok(seen));
        notes.line = None;
        if let Some(leave) = edit.leave.take() {
          if edit.is_dirty(cx) {
            // The user went on writing while Mako saved.
            edit.leave = Some(leave);
            edit.ask = Some(Ask::Leave);
          } else {
            self.finish_leave(leave, window, cx);
          }
        }
      }
      Ok(Err(changed)) => edit.ask = Some(Ask::Conflict(changed)),
      Err(problem) => edit.ask = Some(Ask::Failed(problem)),
    }
    if self.docs.notes.edit.as_ref().is_some_and(|edit| edit.ask.is_some())
      && self.docs.notes.drawings.full.take().is_some()
    {
      window.focus(&self.docs.notes.answer, cx);
    }
    cx.notify();
  }

  /// Answers the question about two texts, and has the user write this before the answer is done.
  #[cfg(test)]
  pub(crate) fn answer_conflict(
    &mut self,
    keeps_mine: bool,
    then: &'static str,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    self.settle_notes(keeps_mine, window, cx);
    let field = self.docs.notes.edit.as_ref().unwrap().field.clone();
    field.update(cx, |field, cx| field.set_value(then, window, cx));
  }

  #[cfg(test)]
  pub(crate) fn fail_save(&mut self, conflict: bool, window: &mut Window, cx: &mut Context<Self>) {
    let edit = self.docs.notes.edit.as_mut().unwrap();
    edit.saving = Some(edit.field.read(cx).value());
    let result = if conflict {
      Ok(Err(edit.before.clone()))
    } else {
      Err(Problem::Full)
    };
    self.take_saved(result, window, cx);
  }

  /// Starts a look that reads the file now, and returns what brings its answer.
  #[cfg(test)]
  pub(crate) fn hold_look(&mut self, cx: &Context<Self>) -> impl FnOnce(&mut Self, &mut Context<Self>) + use<> {
    let (turn, look) = self.start_look(cx.background_executor().now());
    let read = look();
    move |this, cx| this.take_look(turn, read, cx)
  }
}

pub struct NotesScreen {
  answer: FocusHandle,
  /// When Mako last asked for the notes, and whether the answer is on its way.
  asked: Option<(Instant, bool)>,
  /// The block of code that was copied last.
  pub(crate) copied: Option<String>,
  count: usize,
  pub(crate) drawings: Drawings,
  edit: Option<Edit>,
  /// The focus of the button that starts an edit or saves it.
  pub(super) focus: FocusHandle,
  host: String,
  /// What happened to the file outside Mako.
  line: Option<String>,
  seen: Option<Result<Seen, Problem>>,
  /// Which read of the notes this is, so that a late answer of an older one does not count.
  turn: u64,
}

impl NotesScreen {
  pub fn new(cx: &App) -> Self {
    Self {
      answer: cx.focus_handle().tab_index(0).tab_stop(true),
      asked: None,
      copied: None,
      count: BLOCKS,
      drawings: Drawings::default(),
      edit: None,
      focus: cx.focus_handle().tab_index(0).tab_stop(true),
      host: String::new(),
      line: None,
      seen: None,
      turn: 0,
    }
  }

  /// Reads the notes again from the start, as after a change of folder.
  pub fn forget(&mut self) {
    self.asked = None;
    self.line = None;
    self.seen = None;
  }

  pub const fn is_editing(&self) -> bool {
    self.edit.is_some()
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    let edit = self.edit.as_ref();
    edit.is_some_and(|edit| edit.field.focus_handle(cx).is_focused(window))
  }

  /// Turns to the notes of another host.
  pub fn open(&mut self, host: &str) {
    self.edit = None;
    if self.host != host {
      host.clone_into(&mut self.host);
      self.forget();
    }
    self.line = None;
    self.copied = None;
    self.count = BLOCKS;
  }

  /// Lets the answer of a look on its way count for nothing. The next look comes as usual.
  fn drop_look(&mut self, now: Instant) {
    self.turn += 1;
    if let Some((at, is_waiting)) = &mut self.asked {
      (*at, *is_waiting) = (now, false);
    }
  }

  #[cfg(test)]
  pub fn field(&self) -> Option<Entity<TextareaState>> {
    self.edit.as_ref().map(|edit| edit.field.clone())
  }

  /// The text that Mako read last.
  #[cfg(test)]
  pub fn text(&self) -> Option<String> {
    Some(self.seen.as_ref()?.as_ref().ok()?.notes.text())
  }
}

/// The notes as Mako read them last.
#[derive(Clone)]
struct Seen {
  document: Arc<Document>,
  notes: Notes,
}

/// What to do when a save fails.
pub(super) const fn help(problem: &Problem) -> &'static str {
  match problem {
    Problem::Busy(_) => {
      "Another program writes to the file again and again. Mako changed nothing in it. Your text is still here. Wait \
       until that program is done, then try again."
    }
    Problem::Full => "Your text is still here. Make room, then try again.",
    Problem::ReadOnly => "Your text is still here. Let Mako write to the folder, then try again.",
    Problem::TooLarge(_) => {
      "Your text is still here. Mako opens no notes over 1 MB. Make them shorter, then try again."
    }
    _ => "Your text is still here. Try again in a moment.",
  }
}

/// A problem in the middle of a sentence.
pub(super) fn reason(problem: &Problem) -> String {
  match problem {
    Problem::Broken(file) => format!("{file} is not text any more"),
    Problem::Busy(_)
    | Problem::Full
    | Problem::InTheWay(_)
    | Problem::Newer
    | Problem::Other(_)
    | Problem::TooLarge(_)
    | Problem::Unanswered => problem.to_string(),
    Problem::Gone => "Mako cannot find the docs folder".into(),
    Problem::ReadOnly => "Mako may not write to the docs folder".into(),
  }
}
