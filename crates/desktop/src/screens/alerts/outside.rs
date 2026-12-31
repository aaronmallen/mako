//! The address that the watcher calls each minute, so that somebody notices when the watcher itself stops.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
  AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement,
  Rgba, Role, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, base::A11yDisabledExt,
  component::input::InputEvent, div, prelude::FluentBuilder, px, relative,
};
use mako_config::Clock;
use mako_model::{CallFailure, CheckError, Edit, Field, ItemEdit, Origin, Outside, Problem, ShownItem, Watching};
use mako_monitor::{Shown, WatcherState};

use super::form::{Base, Fields, Form, Part, Removal};
use crate::{
  app::Mako,
  format,
  secret_field::{SecretField, SecretState, secret_input},
  widget::{button, heading, panel, panel_header, panel_title},
};

/// From this many characters on, the hint says how long the address is.
const COUNTS_FROM: usize = 200;
/// How long the calls fail before it is no longer chance. A service that waits for a call each minute has raised its
/// alarm by then.
const LONG: i64 = 10 * 60 * 1000;

/// The form with one field.
struct Address {
  /// What is wrong with the text. It goes as soon as the text changes.
  error: Rc<RefCell<Option<String>>>,
  field: Entity<SecretField>,
  /// Whether there is an address already.
  replaces: bool,
}

impl Fields for Address {
  fn compare(&self, _: &ShownItem, _: &App) -> Option<[String; 2]> {
    None
  }

  fn edit(&mut self, base: Base, cx: &mut App) -> Option<Edit> {
    let field = self.field.read(cx);
    let checked = match field.secret() {
      Some(address) => Outside {
        address,
      }
      .checked(),
      None => Err(CheckError::new(Field::Address, Problem::Missing)),
    };
    *self.error.borrow_mut() = checked.as_ref().err().map(|error| problem(&error.problem));
    let value = checked.ok()?;
    Some(Edit::Outside(match base {
      None => ItemEdit::Add(value),
      Some((id, version)) => ItemEdit::Replace {
        id,
        value,
        version,
      },
    }))
  }

  fn forget_secret(&mut self, cx: &mut App) {
    self.field.update(cx, SecretField::clear);
  }

  fn has_changed(&self, cx: &App) -> bool {
    self.field.read(cx).state() == SecretState::Typed
  }

  fn item(&self) -> String {
    "the outside address".into()
  }

  fn render(&self, mako: &Mako, window: &mut Window, cx: &mut Context<Mako>) -> AnyElement {
    let palette = &mako.palette;
    let (title, note) = if self.replaces {
      (
        "The new outside address",
        Some("The address in use cannot be shown or edited, since it can hold a secret. Type the new one in full."),
      )
    } else {
      ("Outside address", None)
    };
    let typed = self.field.read(cx).secret();
    let (is_plain, length) = typed.map_or((false, 0), |typed| {
      let typed = typed.expose().trim();
      let is_plain = typed
        .get(..7)
        .is_some_and(|start| start.eq_ignore_ascii_case("http://"));
      (is_plain, typed.chars().count())
    });
    let count = if length > COUNTS_FROM {
      format!(" ({} now)", format::count(length))
    } else {
      String::new()
    };
    let hint = format!(
      "http:// or https://, up to 2,000 characters{count}. It may be local, hold a user name and password, or have a \
       certificate of its own. Mako refuses none of these."
    );
    div()
      .flex()
      .flex_col()
      .gap(px(8.0))
      .child(heading(title, 11.0, palette))
      .children(note.map(|note| div().text_color(palette.muted).child(note)))
      .child(secret_input(
        &self.field,
        title.into(),
        SharedString::default(),
        palette,
        window,
        cx,
      ))
      .children(
        self
          .error
          .borrow()
          .clone()
          .map(|error| said("outside-error", error, palette.warn, Role::Alert)),
      )
      .child(said("outside-hint", hint, palette.muted, Role::Label))
      .when(is_plain, |form| {
        let warning = "This address starts with http://. Others on the network can read it on its way, with anything \
                       secret in it. Mako does not stop you.";
        form.child(said("outside-plain", warning, palette.warn, Role::Label))
      })
      .into_any_element()
  }

  fn set_locked(&mut self, is_locked: bool, cx: &mut App) {
    self.field.update(cx, |field, cx| field.set_locked(is_locked, cx));
  }

  fn show_error(&mut self, error: CheckError, _: &mut App) {
    *self.error.borrow_mut() = Some(problem(&error.problem));
  }

  fn start(&self, cx: &App) -> FocusHandle {
    self.field.focus_handle(cx)
  }
}

/// How the calls go.
struct Call {
  is_bad: bool,
  line: String,
  summary: String,
}

impl Mako {
  pub(crate) fn open_outside_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let base = self.outside_base();
    let fields = Address {
      error: Rc::default(),
      field: cx.new(|cx| SecretField::new(false, cx)),
      replaces: base.is_some(),
    };
    // The page shows what is in the field, such as how long it is.
    let error = fields.error.clone();
    cx.subscribe(&fields.field, move |_, _, _: &InputEvent, cx| {
      error.take();
      cx.notify();
    })
    .detach();
    let form = Form::new(Part::Outside, base, fields, &self.alerts.outside.main, cx);
    self.open_alert_form(form, window, cx);
  }

  pub(super) fn outside_part(
    &self,
    shown: &Shown,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> impl IntoElement + use<> {
    let (palette, part) = (&self.palette, &self.alerts.outside);
    let watching = &*shown.watching;
    let state = self.alerts.watcher.state();
    let settings = self.monitor.settings();
    let call = call(watching, state, settings.clock());
    if watching.setup.outside.is_none() && part.remove.is_focused(window) {
      window.focus(&part.main, cx);
    }
    let summary = if shown.is_old {
      format!("As of the last contact: {}", call.summary)
    } else {
      call.summary
    };
    let color = if call.is_bad { palette.warn } else { palette.muted };
    let header = panel_header(palette)
      .child(
        panel_title(None, "Outside address", palette)
          .id("outside-title")
          .aria_label("Outside address")
          .role(Role::Heading),
      )
      .children(self.saved_badge(Part::Outside))
      .child(
        div()
          .flex_auto()
          .w(palette.text_width(200.0))
          .min_w(px(0.0))
          .max_w_full()
          .child(said("outside-summary", summary, color, Role::Status)),
      );
    let form = self.render_form(Part::Outside, window, cx);
    let is_editing = self.alerts.form.as_ref().is_some_and(Form::is_edit) && form.is_some();
    let body =
      div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .line_height(relative(1.4))
        .px(px(20.0))
        .py(px(16.0))
        .when(!is_editing, |body| {
          let body = match watching.setup.outside.as_ref() {
          None => body
            .child(
              "If the watcher itself stops, no alert goes out and nobody notices. Mako cannot raise that alarm: it may \
               be closed, and the watcher is the thing that broke.",
            )
            .child(div().text_color(palette.muted).child(
              "So the watcher can call one address every minute. Give it an address of a service that raises the alarm \
               when the calls stop. Such services are often named a heartbeat or a dead man’s switch. The call holds \
               no data.",
            )),
          Some(outside) => {
            let line_color = if call.is_bad { palette.warn } else { palette.text };
            body
              .children(outside.value().as_ref().map(|origin| {
                said("outside-origin", start_of(origin), palette.strong, Role::Label)
              }))
              .child(
                div()
                  .text_color(palette.muted)
                  .child("Only the first part shows. The rest can hold a secret, so Mako never shows it again."),
              )
              .child(said("outside-call", call.line, line_color, Role::Label))
          }
        };
          body.when(form.is_none(), |body| body.child(self.outside_buttons(watching, cx)))
        })
        .children(form);
    panel(palette).child(header).child(body)
  }

  fn outside_base(&self) -> Base {
    let shown = self.alerts.watcher.shown().as_ref()?;
    let outside = shown.watching.setup.outside.as_ref()?;
    Some((outside.id(), outside.version()))
  }

  fn outside_buttons(&self, watching: &Watching, cx: &Context<Self>) -> impl IntoElement + use<> {
    let (palette, part) = (&self.palette, &self.alerts.outside);
    let can_change = *self.alerts.watcher.state() == WatcherState::Watching && watching.can_write;
    let is_set = watching.setup.outside.is_some();
    let label = if is_set { "Replace" } else { "Add an address" };
    let main = button("outside-main", label, palette)
      .max_w_full()
      .whitespace_normal()
      .h_auto()
      .min_h(px(44.0 * self.text_scale.max(1.0)))
      .when(!is_set, |button| button.border_color(palette.accent))
      .when(!can_change, |button| {
        button.border_color(palette.line).text_color(palette.muted)
      })
      .when(can_change, |button| {
        button.on_click(cx.listener(|this, _, window, cx| this.open_outside_form(window, cx)))
      })
      .child(label)
      .test_support()
      .track_focus(&part.main)
      .a11y_disabled(!can_change);
    let remove = is_set.then(|| {
      button("outside-remove", "Remove", palette)
        .when(!can_change, |button| button.text_color(palette.muted))
        .when(can_change, |button| {
          button.on_click(cx.listener(|this, _, window, cx| this.remove_outside(window, cx)))
        })
        .child("Remove")
        .test_support()
        .track_focus(&part.remove)
        .a11y_disabled(!can_change)
    });
    div().flex().flex_wrap().gap(px(12.0)).child(main).children(remove)
  }

  fn remove_outside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let base = self.outside_base();
    let part = &self.alerts.outside;
    let removal = Removal {
      edit: Box::new(|id, version, rules| {
        Edit::Outside(ItemEdit::Remove {
          id,
          rules,
          version,
        })
      }),
      item: "the outside address".into(),
      question: Box::new(|_| {
        "Remove the outside address? The watcher stops calling it, and the service behind it will raise its alarm \
         unless you pause it there."
          .into()
      }),
      rules: Vec::new(),
    };
    let form = Form::new(Part::Outside, base, removal, &part.remove, cx).removing(&part.main);
    self.open_alert_form(form, window, cx);
  }
}

/// What this part holds between two frames.
pub struct OutsidePart {
  /// The button that adds an address, or replaces the one that is there.
  main: FocusHandle,
  remove: FocusHandle,
}

impl OutsidePart {
  pub fn new(cx: &App) -> Self {
    Self {
      main: cx.focus_handle().tab_index(0).tab_stop(true),
      remove: cx.focus_handle().tab_index(0).tab_stop(true),
    }
  }
}

/// Whether the calls fail, or nothing makes them.
pub(super) fn is_failing(watching: &Watching, state: &WatcherState) -> bool {
  call(watching, state, &Clock::default()).is_bad
}

fn call(watching: &Watching, state: &WatcherState, clock: &Clock) -> Call {
  let words = |is_bad, summary: String, line: String| Call {
    is_bad,
    line,
    summary,
  };
  if watching.setup.outside.is_none() {
    return words(
      false,
      "Not set. Nobody hears it if the watcher itself stops.".into(),
      String::new(),
    );
  }
  let is_stopped = matches!(state, WatcherState::CannotRead(_) | WatcherState::Stopped);
  if is_stopped {
    return words(
      true,
      "Not called now: the watcher does not run.".into(),
      "The watcher does not run, so nothing calls this address. The service behind it will raise its alarm. That is \
       what it is for."
        .into(),
    );
  }
  let time = |at| format::moment(at, watching.now, clock);
  let Some(last) = watching.pings.last else {
    return words(
      false,
      "Set. The first call goes out now.".into(),
      "The watcher calls it once a minute, starting now. The result shows here.".into(),
    );
  };
  let Err(failure) = last.answer else {
    let at = time(last.at);
    return words(
      false,
      format!("Answers. Last call at {at}."),
      format!("The watcher calls it once a minute. The last call, at {at}, was answered."),
    );
  };
  let since = watching.pings.failing_since.unwrap_or(last.at);
  let (reason, start) = (reason(failure), time(since));
  let line = if last.at - since >= LONG {
    format!(
      "Every call since {start} failed: {reason}. The service behind it has most likely raised its alarm by now. \
       Replace the address if it moved."
    )
  } else {
    format!(
      "The last call, at {}, failed: {reason}. It fails since {start}. One miss can be chance. The watcher keeps \
       calling.",
      time(last.at)
    )
  };
  words(true, format!("Fails since {start}: {reason}."), line)
}

/// What is wrong with the address, in the words of this form.
fn problem(problem: &Problem) -> String {
  match problem {
    Problem::Missing => "Type an address.".into(),
    Problem::NotWeb => "The address must start with http:// or https://.".into(),
    Problem::Space => "An address cannot hold a space.".into(),
    Problem::TooLong {
      length,
      most,
    } => format!(
      "This address is {} characters long. The most is {}.",
      format::count(*length),
      format::count(*most)
    ),
    problem => format!("This address does not work: {problem}."),
  }
}

fn reason(failure: CallFailure) -> String {
  match failure {
    CallFailure::NoAnswer => "no answer in 10 seconds".into(),
    CallFailure::NoSuchAddress => "there is no such address".into(),
    CallFailure::Redirect => "it points to another address, which the watcher does not follow".into(),
    CallFailure::Status(status) => format!("it answered {status}"),
    failure => failure.to_string(),
  }
}

/// A line of text that a screen reader finds.
fn said<T: Into<SharedString>>(id: &'static str, text: T, color: Rgba, role: Role) -> impl IntoElement + use<T> {
  let text: SharedString = text.into();
  div()
    .id(id)
    .aria_label(text.clone())
    .role(role)
    .text_color(color)
    .child(text)
    .test_support()
}

fn start_of(origin: &Origin) -> String {
  format!("{origin}/…")
}
