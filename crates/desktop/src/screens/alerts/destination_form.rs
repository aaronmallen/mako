//! The form that adds a destination or edits one, for each kind that Mako offers.

use std::sync::Arc;

use gpui_kit::{
  AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
  ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
  component::input::{Input, InputEvent, InputState},
  div,
  prelude::FluentBuilder,
  px,
};
use mako_model::{
  CheckError, Delivery, Destination, Edit, Field, Item, ItemEdit, ItemId, Problem, Service, ServiceKind,
  ShownDestination, ShownItem, ShownService, Watching,
};
use mako_monitor::{NameProblem, check_names};

use super::{
  form::{Base, Fields, Form, Part},
  said, words,
};
use crate::{
  app::Mako,
  format,
  palette::Palette,
  secret_field::{SecretField, SecretState, secret_input},
  widget::{heading, segment},
};

/// The kinds that the form offers so far, in the order in which it shows them.
const OFFERED: [ServiceKind; 1] = [ServiceKind::Discord];

/// What the user typed, and what is wrong with it.
struct Draft {
  errors: Errors,
  id: Option<ItemId>,
  is_locked: bool,
  kind: ServiceKind,
  name: Entity<InputState>,
  /// The destination as it was when the form opened.
  saved: Option<ShownDestination>,
  /// The address or the key, whichever the kind needs.
  secret: Entity<SecretField>,
  /// The kind before the user picked another one, whose typing is gone.
  was_kind: Option<ServiceKind>,
  watching: Arc<Watching>,
}

#[derive(Default)]
struct Errors {
  name: Option<String>,
  secret: Option<String>,
}

impl Draft {
  fn destination(&self, cx: &App) -> Result<Destination, Errors> {
    let name = self.name.read(cx).value().trim().to_owned();
    let mut errors = Errors {
      name: self.name_problem(&name),
      secret: None,
    };
    let secret = self.secret.read(cx).secret();
    let service = match self.kind {
      ServiceKind::Discord | ServiceKind::PagerDuty | ServiceKind::Sentry | ServiceKind::Webhook => Service::Discord {
        address: secret,
      },
    };
    // A wrong name would hide what is wrong with the rest, so the rest is checked under a good one.
    let checked_name = if errors.name.is_some() { "-" } else { &name };
    let destination = Destination::new(checked_name, service);
    let checked = destination.checked().and_then(|destination| {
      if self.id.is_none() {
        destination.check_secrets()?;
      }
      Ok(destination)
    });
    match checked {
      Ok(destination) if errors.name.is_none() => Ok(destination),
      Ok(_) => Err(errors),
      Err(error) => {
        match error.field {
          Field::Name => errors.name = errors.name.or_else(|| Some(name_words(&error.problem, &name))),
          _ => errors.secret = Some(secret_words(self.kind, &error.problem)),
        }
        Err(errors)
      }
    }
  }

  fn follow(&mut self, watching: &Arc<Watching>) -> Option<u64> {
    self.watching = watching.clone();
    let now = watching
      .setup
      .destinations
      .iter()
      .find(|item| Some(item.id()) == self.id)?;
    (Some(now.value()) == self.saved.as_ref()).then(|| now.version())
  }

  fn health(&self) -> Option<Delivery> {
    let id = self.id?;
    let health = self
      .watching
      .destinations
      .iter()
      .find(|health| health.destination == id);
    health.map(|health| health.delivery)
  }

  fn name_problem(&self, name: &str) -> Option<String> {
    let others = self.watching.setup.destinations.iter();
    let taken: Vec<_> = others
      .filter(|item| Some(item.id()) != self.id)
      .map(|item| item.value().name().as_str())
      .collect();
    let problem = check_names(&[name.to_owned()], &taken).remove(0)?;
    Some(match problem {
      NameProblem::Missing => "A destination needs a name.".into(),
      NameProblem::Taken | NameProblem::Twice => format!("Another destination is named “{name}”. Pick another name."),
      NameProblem::TooLong {
        length,
      } => format!(
        "A name has 100 characters at most. This one has {}.",
        format::thousands(length)
      ),
    })
  }

  /// How many open alerts send here.
  fn open_alerts(&self) -> usize {
    let Some(id) = self.id else {
      return 0;
    };
    let watching = &self.watching;
    let sends_here = |rule: ItemId| {
      let rule = watching.setup.rules.iter().find(|item| item.id() == rule);
      rule.is_some_and(|rule| rule.value().destinations().contains(&id))
    };
    watching.alerts.iter().filter(|alert| sends_here(alert.rule)).count()
  }

  /// Picks another kind. The name stays, and the rest goes.
  fn pick(&mut self, kind: ServiceKind, cx: &mut App) {
    if self.is_locked || self.id.is_some() || kind == self.kind {
      return;
    }
    let was_typed = self.secret.update(cx, |field, cx| {
      let was_typed = field.state() == SecretState::Typed;
      field.clear(cx);
      was_typed
    });
    self.was_kind = was_typed.then_some(self.kind);
    self.kind = kind;
    self.errors.secret = None;
  }
}

/// The form of one destination.
struct DestinationFields(Entity<Draft>);

impl Fields for DestinationFields {
  fn can_save(&self, cx: &App) -> bool {
    self.0.read(cx).id.is_none() || self.has_changed(cx)
  }

  fn compare(&self, theirs: &ShownItem, cx: &App) -> Option<[String; 2]> {
    let ShownItem::Destination(theirs) = theirs else {
      return None;
    };
    let draft = self.0.read(cx);
    // Two secrets that differ cannot be shown, so neither side can.
    if draft.secret.read(cx).state() == SecretState::Typed
      || draft.saved.as_ref()?.service() != theirs.value().service()
    {
      return None;
    }
    let lines = |name: &str, service: &ShownService| format!("{name}\n{}", words::service(service));
    let mine = draft.name.read(cx).value().trim().to_owned();
    let theirs = theirs.value();
    Some([lines(&mine, theirs.service()), lines(theirs.name(), theirs.service())])
  }

  fn edit(&mut self, base: Base, cx: &mut App) -> Option<Edit> {
    let destination = self.0.read(cx).destination(cx);
    self.0.update(cx, |draft, cx| {
      draft.errors = destination
        .as_ref()
        .err()
        .map_or_else(Errors::default, |errors| Errors {
          name: errors.name.clone(),
          secret: errors.secret.clone(),
        });
      cx.notify();
    });
    let value = destination.ok()?;
    Some(Edit::Destination(match base {
      None => ItemEdit::Add(value),
      Some((id, version)) => ItemEdit::Replace {
        id,
        value,
        version,
      },
    }))
  }

  fn follow(&mut self, watching: &Arc<Watching>, cx: &mut App) -> Option<u64> {
    self.0.update(cx, |draft, _| draft.follow(watching))
  }

  fn forget_secret(&mut self, cx: &mut App) -> bool {
    let secret = self.0.read(cx).secret.clone();
    secret.update(cx, |field, cx| {
      let was_typed = field.state() == SecretState::Typed;
      field.clear(cx);
      was_typed
    })
  }

  fn has_changed(&self, cx: &App) -> bool {
    let draft = self.0.read(cx);
    let name = draft.name.read(cx).value().trim().to_owned();
    let was = draft.saved.as_ref().map_or("", |saved| saved.name().as_str());
    name != was || draft.secret.read(cx).state() == SecretState::Typed
  }

  fn item(&self) -> String {
    "the destination".into()
  }

  fn render(&self, mako: &Mako, window: &mut Window, cx: &mut Context<Mako>) -> AnyElement {
    let (palette, draft) = (&mako.palette, self.0.read(cx));
    let kind = draft.kind;
    let title = if draft.id.is_some() {
      "Edit the destination"
    } else {
      "A new destination"
    };
    let kinds = OFFERED.into_iter().enumerate().map(|(index, choice)| {
      let form = self.0.clone();
      let label = kind_name(choice);
      let is_off = draft.is_locked || (draft.id.is_some() && choice != kind);
      segment(
        SharedString::from(format!("destination-form-kind-{label}")),
        label,
        choice == kind,
        index + 1 == OFFERED.len(),
        palette,
      )
      .when(is_off, |button| button.cursor_default().opacity(0.6))
      .on_click(cx.listener(move |_, _, _, cx| {
        form.update(cx, |draft, cx| draft.pick(choice, cx));
        cx.notify();
      }))
      .test_support()
    });
    let kind_note = if draft.id.is_some() {
      Some("The kind cannot change once saved. Add a new destination for another kind.".to_owned())
    } else {
      draft
        .was_kind
        .map(|was| format!("What you typed for {} is dropped. The name stays.", kind_name(was)))
    };
    let typed = draft.secret.read(cx).state() == SecretState::Typed;
    let saved = draft.saved.as_ref().map(|saved| saved_words(saved.service()));
    let placeholder = if saved.is_some() {
      "Leave empty to keep what is saved"
    } else {
      ""
    };
    let (label, find) = secret_hint(kind);
    let needs_new = matches!(draft.health(), Some(Delivery::Gone | Delivery::Refused));
    let open = draft.open_alerts();
    let moves = (typed && draft.id.is_some() && open > 0).then(|| {
      let alerts = if open == 1 {
        "1 alert is open".to_owned()
      } else {
        format!("{open} alerts are open")
      };
      format!(
        "Saving moves this destination to a new place while {alerts}. They start again at the new place. {} For 10 \
         minutes the watcher tries, then it forgets the old key, and the list says how many may stay open there.",
        old_place(kind)
      )
    });
    let errors = &draft.errors;
    let new_note = draft.id.is_none().then_some(
      "There is no test before saving: the test runs from the watcher, with what it has saved. After Save, “Send a \
       test” is next.",
    );
    div()
      .flex()
      .flex_col()
      .gap(px(14.0))
      .child(heading(title, 11.0, palette))
      .child(
        labelled("Kind", palette)
          .child(
            div().flex().child(
              div()
                .border_2()
                .border_color(palette.line)
                .flex()
                .flex_wrap()
                .children(kinds),
            ),
          )
          .children(kind_note.map(|note| said("destination-form-kind-note", note, palette.muted, Role::Status))),
      )
      .child(
        labelled("Name", palette)
          .child(
            text_box(
              "destination-form-name",
              &draft.name,
              "Name of the destination",
              errors.name.is_some(),
              draft.is_locked,
              palette,
            )
            .max_w(px(560.0)),
          )
          .children(
            errors
              .name
              .clone()
              .map(|error| said("destination-form-name-error", error, palette.warn, Role::Alert)),
          ),
      )
      .child(
        labelled(label, palette)
          .children(saved.map(|saved| said("destination-form-saved", saved, palette.muted, Role::Label)))
          .when(needs_new, |field| {
            let note = match draft.health() {
              Some(Delivery::Gone) => "The service says that this address is gone. Paste a new one.",
              _ => "The service refuses what is saved. Paste a new one.",
            };
            field.child(said("destination-form-needs-new", note, palette.warn, Role::Label))
          })
          .child(
            div()
              .id("destination-form-secret")
              .max_w(px(720.0))
              .child(secret_input(
                &draft.secret,
                label.into(),
                placeholder.into(),
                palette,
                window,
                cx,
              ))
              .test_support(),
          )
          .children(
            errors
              .secret
              .clone()
              .map(|error| said("destination-form-secret-error", error, palette.warn, Role::Alert)),
          )
          .child(said(
            "destination-form-hidden",
            "It is hidden as you type or paste it, and Mako never shows it again.",
            palette.muted,
            Role::Label,
          ))
          .child(said("destination-form-find", find, palette.muted, Role::Label)),
      )
      .child(said("destination-form-does", does(kind), palette.text, Role::Label))
      .children(moves.map(|text| said("destination-form-moves", text, palette.warn, Role::Status)))
      .children(new_note.map(|note| said("destination-form-no-test", note, palette.muted, Role::Label)))
      .into_any_element()
  }

  fn set_locked(&mut self, is_locked: bool, cx: &mut App) {
    let secret = self.0.update(cx, |draft, _| {
      draft.is_locked = is_locked;
      draft.secret.clone()
    });
    secret.update(cx, |field, cx| field.set_locked(is_locked, cx));
  }

  fn show_error(&mut self, error: CheckError, cx: &mut App) {
    self.0.update(cx, |draft, cx| {
      let name = draft.name.read(cx).value().trim().to_owned();
      match error.field {
        Field::Name => draft.errors.name = Some(name_words(&error.problem, &name)),
        _ => draft.errors.secret = Some(secret_words(draft.kind, &error.problem)),
      }
    });
  }

  fn start(&self, cx: &App) -> FocusHandle {
    let draft = self.0.read(cx);
    let needs_new = matches!(draft.health(), Some(Delivery::Gone | Delivery::Refused));
    if draft.errors.name.is_some() {
      draft.name.focus_handle(cx)
    } else if draft.errors.secret.is_some() || needs_new {
      draft.secret.focus_handle(cx)
    } else {
      draft.name.focus_handle(cx)
    }
  }
}

impl Mako {
  pub(super) fn add_destination(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let opener = self.alerts.destinations.add.clone();
    self.open_destination_form(None, &opener, window, cx);
  }

  pub(super) fn edit_destination(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
    let row = self.alerts.destinations.rows.get(id);
    if let Some(opener) = row.map(|row| row.main.clone()) {
      self.open_destination_form(Some(id), &opener, window, cx);
    }
  }

  fn open_destination_form(
    &mut self,
    id: Option<ItemId>,
    opener: &FocusHandle,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let Some(watching) = self.alerts.watcher.shown().as_ref().map(|shown| shown.watching.clone()) else {
      return;
    };
    let item = id.and_then(|id| watching.setup.destinations.iter().find(|item| item.id() == id));
    let base = item.map(|item| (item.id(), item.version()));
    let saved = item.map(Item::value).cloned();
    let kind = saved.as_ref().map_or(OFFERED[0], |saved| shown_kind(saved.service()));
    let name = saved.as_ref().map_or(String::new(), |saved| saved.name().clone());
    let name = cx.new(|cx| InputState::new(window, cx).default_value(name));
    let secret = cx.new(|cx| SecretField::new(saved.is_some(), cx));
    let draft = cx.new(|_| Draft {
      errors: Errors::default(),
      id,
      is_locked: false,
      kind,
      name: name.clone(),
      saved,
      secret: secret.clone(),
      was_kind: None,
      watching,
    });
    // An error goes as soon as its field changes.
    let of_name = draft.clone();
    cx.subscribe(&name, move |_, _, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change) {
        of_name.update(cx, |draft, _| draft.errors.name = None);
        cx.notify();
      }
    })
    .detach();
    let of_secret = draft.clone();
    cx.subscribe(&secret, move |_, _, _: &InputEvent, cx| {
      of_secret.update(cx, |draft, _| draft.errors.secret = None);
      cx.notify();
    })
    .detach();
    let form = Form::new(Part::Destinations, base, DestinationFields(draft), opener, cx);
    self.open_alert_form(form, window, cx);
  }
}

/// What the destination does, in a sentence.
const fn does(kind: ServiceKind) -> &'static str {
  match kind {
    ServiceKind::Discord => "The channel gets one message when an alert starts and one when it ends.",
    ServiceKind::PagerDuty => {
      "An alert opens an incident, and its end closes it, as far as your settings in PagerDuty let it."
    }
    ServiceKind::Sentry => {
      "An alert makes an issue, and its end adds an event to it. Mako cannot close the issue: you resolve it in \
       Sentry. If you resolve it before the alert ends, the last event opens it again."
    }
    ServiceKind::Webhook => "Your server gets one JSON message when an alert starts and one when it ends.",
  }
}

pub(super) const fn kind_name(kind: ServiceKind) -> &'static str {
  match kind {
    ServiceKind::Discord => "Discord",
    ServiceKind::PagerDuty => "PagerDuty",
    ServiceKind::Sentry => "Sentry",
    ServiceKind::Webhook => "Webhook",
  }
}

fn labelled(label: &'static str, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_col()
    .gap(px(6.0))
    .min_w(px(0.0))
    .child(div().text_color(palette.muted).child(label))
}

fn name_words(problem: &Problem, name: &str) -> String {
  match problem {
    Problem::Missing => "A destination needs a name.".into(),
    Problem::Taken => format!("Another destination is named “{name}”. Pick another name."),
    Problem::TooLong {
      length, ..
    } => format!(
      "A name has 100 characters at most. This one has {}.",
      format::thousands(*length)
    ),
    problem => format!("This name does not work: {problem}."),
  }
}

/// Where the old alerts end, once the destination moves.
const fn old_place(kind: ServiceKind) -> &'static str {
  match kind {
    ServiceKind::Discord => "The old channel gets the end messages.",
    ServiceKind::PagerDuty => "At the old key, its open incidents close if PagerDuty takes the ends within 10 minutes.",
    ServiceKind::Sentry => "The old issues get their last event and stay open.",
    ServiceKind::Webhook => "The old address gets the end messages.",
  }
}

/// What is saved, as far as it can be shown.
fn saved_words(service: &ShownService) -> String {
  match service {
    ShownService::Discord {
      address: Some(origin),
    } => {
      let origin = origin.to_string();
      let site = origin.strip_prefix("https://").unwrap_or(&origin);
      format!("Saved: {site}. The rest cannot be shown.")
    }
    _ => "An address is saved. It cannot be shown.".into(),
  }
}

/// The label of the secret field, and where to find what goes in it.
const fn secret_hint(kind: ServiceKind) -> (&'static str, &'static str) {
  match kind {
    ServiceKind::Discord | ServiceKind::PagerDuty | ServiceKind::Sentry | ServiceKind::Webhook => (
      "Webhook address",
      "In Discord: Edit Channel, Integrations, Webhooks, “New Webhook”, then “Copy Webhook URL”. It starts with \
       https://discord.com/api/webhooks/. For a forum channel, add ?thread_id= and the number of a thread.",
    ),
  }
}

/// What is wrong with the secret, in the words of its kind.
fn secret_words(kind: ServiceKind, problem: &Problem) -> String {
  match (kind, problem) {
    (_, Problem::Missing) => "Paste the webhook address.".into(),
    (_, Problem::NotDiscord | Problem::NotWeb | Problem::WrongAddress) => {
      "This is not a Discord webhook address. It starts with https://discord.com/api/webhooks/.".into()
    }
    (_, Problem::PlainHttp) => "A Discord webhook address starts with https://, not http://.".into(),
    (_, Problem::CutShort) => {
      "The address is cut short: the number or the code after it is missing. Copy it again with “Copy Webhook URL”."
        .into()
    }
    (_, problem) => format!("This address does not work: {problem}."),
  }
}

const fn shown_kind(service: &ShownService) -> ServiceKind {
  match service {
    ShownService::Discord {
      ..
    } => ServiceKind::Discord,
    ShownService::PagerDuty {
      ..
    } => ServiceKind::PagerDuty,
    ShownService::Sentry {
      ..
    } => ServiceKind::Sentry,
    ShownService::Webhook {
      ..
    } => ServiceKind::Webhook,
  }
}

fn text_box(
  id: &'static str,
  field: &Entity<InputState>,
  label: &'static str,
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
        .aria_label(label)
        .disabled(is_locked)
        .h(px(40.0))
        .text_size(px(19.0)),
    )
    .test_support()
}
