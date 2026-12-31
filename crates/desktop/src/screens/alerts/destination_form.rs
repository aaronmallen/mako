//! The form that adds a destination or edits one, for each kind that Mako offers.

use std::sync::Arc;

use gpui_kit::{
  AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
  ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
  component::input::{InputEvent, InputState},
  div,
  prelude::FluentBuilder,
  px,
};
use mako_model::{
  CheckError, Delivery, Destination, Dsn, Edit, Field, Header, Item, ItemEdit, ItemId, Problem, Region, Service,
  ServiceKind, ShownDestination, ShownItem, ShownService, Watching,
};
use mako_monitor::{NameProblem, check_names};

use super::{
  form::{Base, Fields, Form, Part, labelled, text_box},
  said, words,
};
use crate::{
  app::Mako,
  format,
  palette::Palette,
  secret_field::{SecretField, SecretState, secret_input},
  widget::{heading, segment, text_link},
};

/// The kinds that the form offers so far, in the order in which it shows them.
const OFFERED: [ServiceKind; 4] = [
  ServiceKind::PagerDuty,
  ServiceKind::Discord,
  ServiceKind::Sentry,
  ServiceKind::Webhook,
];
/// Where the README says what a webhook gets.
const WEBHOOK_PAGE: &str = "https://aaronmallen.dev/aaron/mako/src/branch/main/docs/alerts.md";

/// The form of one destination.
struct DestinationFields(Entity<Draft>);

impl DestinationFields {
  /// The secret header of a webhook: the saved one with what becomes of it, or the fields of a new one.
  fn header_part(&self, draft: &Draft, palette: &Palette, window: &Window, cx: &Context<Mako>) -> Div {
    let saved = draft.saved_header();
    let modes = saved.map(|_| {
      let modes = [
        ("Keep it", HeaderMode::Keep),
        ("Replace it", HeaderMode::Replace),
        ("Remove it", HeaderMode::Remove),
      ];
      let buttons = modes.into_iter().enumerate().map(|(index, (label, mode))| {
        let form = self.0.clone();
        segment(
          SharedString::from(format!(
            "destination-form-header-{}",
            label.to_lowercase().replace(' ', "-")
          )),
          label,
          draft.header_mode == mode,
          index == 2,
          palette,
        )
        .when(draft.is_locked, |button| palette.disabled(button.cursor_default(), 0.6))
        .on_click(cx.listener(move |_, _, _, cx| {
          form.update(cx, |draft, _| {
            if !draft.is_locked {
              draft.header_mode = mode;
              draft.errors.header_name = None;
              draft.errors.header_value = None;
            }
          });
          cx.notify();
        }))
        .test_support()
      });
      div().flex().child(
        div()
          .border_2()
          .border_color(palette.line)
          .flex()
          .flex_wrap()
          .children(buttons),
      )
    });
    let errors = &draft.errors;
    let fields = draft.shows_header_fields().then(|| {
      div()
        .flex()
        .flex_wrap()
        .gap(px(12.0))
        .child(
          labelled("Name, not a secret", palette)
            .w(palette.text_width(260.0))
            .max_w_full()
            .child(text_box(
              "destination-form-header-name",
              &draft.header_name,
              "Name of the secret header",
              errors.header_name.is_some(),
              draft.is_locked,
              palette,
            ))
            .children(
              errors
                .header_name
                .clone()
                .map(|error| said("destination-form-header-name-error", error, palette.warn, Role::Alert)),
            ),
        )
        .child(
          labelled("Value, a secret", palette)
            .flex_auto()
            .w(palette.text_width(260.0))
            .min_w(px(0.0))
            .max_w_full()
            .child(
              div()
                .id("destination-form-header-value")
                .child(secret_input(
                  &draft.header_value,
                  "Value of the secret header".into(),
                  SharedString::default(),
                  palette,
                  window,
                  cx,
                ))
                .test_support(),
            ),
        )
    });
    // The value can be wrong also while the saved header stays, when the address changes.
    let value_error = errors
      .header_value
      .clone()
      .map(|error| said("destination-form-header-value-error", error, palette.warn, Role::Alert));
    labelled("Secret header, if your server wants one", palette)
      .children(saved.map(|name| {
        said(
          "destination-form-header-saved",
          format!("A header named “{name}” is saved. Its value cannot be shown."),
          palette.muted,
          Role::Label,
        )
      }))
      .children(modes)
      .children(fields)
      .children(value_error)
  }

  fn region_part(&self, draft: &Draft, palette: &Palette, cx: &Context<Mako>) -> Div {
    let regions = [("US", Region::Us), ("EU", Region::Eu)];
    let buttons = regions.into_iter().enumerate().map(|(index, (label, region))| {
      let form = self.0.clone();
      segment(
        SharedString::from(format!("destination-form-region-{label}")),
        label,
        draft.region == region,
        index == 1,
        palette,
      )
      .when(draft.is_locked, |button| palette.disabled(button.cursor_default(), 0.6))
      .on_click(cx.listener(move |_, _, _, cx| {
        form.update(cx, |draft, _| {
          if !draft.is_locked {
            draft.region = region;
            draft.errors.secret = None;
          }
        });
        cx.notify();
      }))
      .test_support()
    });
    labelled("Region of the PagerDuty account", palette).child(
      div()
        .flex()
        .child(div().border_2().border_color(palette.line).flex().children(buttons)),
    )
  }
}

impl Fields for DestinationFields {
  fn can_save(&self, cx: &App) -> bool {
    self.0.read(cx).saved.is_none() || self.has_changed(cx)
  }

  fn compare(&self, theirs: &ShownItem, cx: &App) -> Option<[String; 2]> {
    let ShownItem::Destination(theirs) = theirs else {
      return None;
    };
    let draft = self.0.read(cx);
    // Two secrets that differ cannot be shown, so neither side can. The sides also say nothing about a header.
    if draft.secret.read(cx).state() == SecretState::Typed
      || draft.header_changed(cx)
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
      draft.errors = destination.as_ref().err().cloned().unwrap_or_default();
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

  fn forget_secret(&mut self, cx: &mut App) {
    let draft = self.0.read(cx);
    for field in [draft.secret.clone(), draft.header_value.clone()] {
      field.update(cx, SecretField::clear);
    }
  }

  fn has_changed(&self, cx: &App) -> bool {
    let draft = self.0.read(cx);
    let name = draft.name.read(cx).value().trim().to_owned();
    let was = draft.saved.as_ref().map_or_else(
      || draft.completing.as_deref().unwrap_or_default(),
      |saved| saved.name().as_str(),
    );
    name != was
      || draft.secret.read(cx).state() == SecretState::Typed
      || draft.header_changed(cx)
      || draft.region_changed()
  }

  fn item(&self) -> String {
    "the destination".into()
  }

  fn render(&self, mako: &Mako, window: &mut Window, cx: &mut Context<Mako>) -> AnyElement {
    let (palette, draft) = (&mako.palette, self.0.read(cx));
    let kind = draft.kind;
    let title = if let Some(name) = &draft.completing {
      format!("Complete {name}")
    } else if draft.id.is_some() {
      "Edit the destination".into()
    } else {
      "A new destination".into()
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
      .when(is_off, |button| palette.disabled(button.cursor_default(), 0.6))
      .on_click(cx.listener(move |_, _, window, cx| {
        form.update(cx, |draft, cx| draft.pick(choice, window, cx));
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
    let moves = ((typed || draft.region_changed()) && draft.id.is_some() && open > 0).then(|| {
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
    let secret = draft.secret.read(cx).secret();
    let typed = secret.as_ref().map_or("", |secret| secret.expose().trim());
    let header = match (draft.saved_header(), draft.header_mode) {
      (Some(name), HeaderMode::Keep) => name.to_owned(),
      (Some(_), HeaderMode::Remove) => String::new(),
      _ => draft.header_name.read(cx).value().trim().to_owned(),
    };
    let is_plain = typed
      .get(..7)
      .is_some_and(|start| start.eq_ignore_ascii_case("http://"));
    let is_plain = is_plain && !(kind == ServiceKind::Sentry && draft.is_hosted);
    let plain = matches!(kind, ServiceKind::Sentry | ServiceKind::Webhook) && is_plain;
    let plain = plain.then(|| {
      let header = match kind {
        ServiceKind::Sentry => ", the key included",
        _ if header.is_empty() => "",
        _ => ", the secret header included",
      };
      format!(
        "This address starts with http://. Others on the network can read all that Mako sends there{header}. Mako \
         does not stop you."
      )
    });
    let has_user = typed.split_once("://").is_some_and(|(_, rest)| {
      rest
        .split(['/', '?', '#'])
        .next()
        .is_some_and(|authority| authority.contains('@'))
    });
    let authorization = has_user && header.eq_ignore_ascii_case("authorization");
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
      .children(draft.waits.as_ref().map(|rule| {
        let rule = if rule.is_empty() {
          "The rule".to_owned()
        } else {
          format!("The rule “{rule}”")
        };
        div()
          .border_1()
          .border_color(palette.line)
          .border_dashed()
          .px(px(12.0))
          .py(px(8.0))
          .child(said(
            "destination-form-waits",
            format!(
              "{rule} waits for this destination. What you typed there is kept. Save and Cancel both lead back to it."
            ),
            palette.text,
            Role::Label,
          ))
      }))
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
            .max_w(palette.text_width(560.0)),
          )
          .children(
            errors
              .name
              .clone()
              .map(|error| said("destination-form-name-error", error, palette.warn, Role::Alert)),
          ),
      )
      .when(kind == ServiceKind::PagerDuty, |form| {
        form.child(self.region_part(draft, palette, cx))
      })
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
              .max_w(palette.text_width(720.0))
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
      .when(kind == ServiceKind::Webhook, |form| {
        form.child(self.header_part(draft, palette, window, cx))
      })
      .children(plain.map(|text| said("destination-form-plain", text, palette.warn, Role::Status)))
      .child(said("destination-form-does", does(kind), palette.text, Role::Label))
      .when(kind == ServiceKind::Webhook, |form| {
        form
          .children(authorization.then(|| {
            said(
              "destination-form-authorization",
              "If the address holds a user name and password and the header is Authorization, the header is sent and \
             the other two are not.",
              palette.muted,
              Role::Label,
            )
          }))
          .child(
            div().flex().child(
              text_link("destination-form-readme", "What Mako sends to a webhook ↗", palette)
                .on_click(|_, _, cx| cx.open_url(WEBHOOK_PAGE))
                .test_support(),
            ),
          )
      })
      .children(moves.map(|text| said("destination-form-moves", text, palette.warn, Role::Status)))
      .children(new_note.map(|note| said("destination-form-no-test", note, palette.muted, Role::Label)))
      .into_any_element()
  }

  fn set_locked(&mut self, is_locked: bool, cx: &mut App) {
    let fields = self.0.update(cx, |draft, _| {
      draft.is_locked = is_locked;
      [draft.secret.clone(), draft.header_value.clone()]
    });
    for field in fields {
      field.update(cx, |field, cx| field.set_locked(is_locked, cx));
    }
  }

  fn show_error(&mut self, error: CheckError, cx: &mut App) {
    self.0.update(cx, |draft, cx| {
      let name = draft.name.read(cx).value().trim().to_owned();
      let header = draft.header_name.read(cx).value().trim().to_owned();
      draft.errors.name = None;
      draft.errors.take(draft.kind, error, &name, &header);
    });
  }

  fn start(&self, cx: &App) -> FocusHandle {
    let draft = self.0.read(cx);
    let needs_new = matches!(draft.health(), Some(Delivery::Gone | Delivery::Refused));
    let errors = &draft.errors;
    if errors.name.is_some() {
      draft.name.focus_handle(cx)
    } else if errors.secret.is_some() || (needs_new && errors.is_empty()) {
      draft.secret.focus_handle(cx)
    } else if errors.header_name.is_some() {
      draft.header_name.focus_handle(cx)
    } else if errors.header_value.is_some() {
      draft.header_value.focus_handle(cx)
    } else {
      draft.name.focus_handle(cx)
    }
  }

  fn typed_name(&self, cx: &App) -> Option<String> {
    Some(self.0.read(cx).name.read(cx).value().trim().to_owned())
  }
}

/// What the user typed, and what is wrong with it.
struct Draft {
  completing: Option<String>,
  errors: Errors,
  header_mode: HeaderMode,
  header_name: Entity<InputState>,
  header_value: Entity<SecretField>,
  id: Option<ItemId>,
  /// Whether the typed address belongs to Sentry's own service, which always goes over https.
  is_hosted: bool,
  is_locked: bool,
  kind: ServiceKind,
  name: Entity<InputState>,
  original_header: String,
  /// The region of a PagerDuty account.
  region: Region,
  /// The destination as it was when the form opened.
  saved: Option<ShownDestination>,
  /// The address or the key, whichever the kind needs.
  secret: Entity<SecretField>,
  /// The rule that waits for this destination, by the name that the user typed.
  waits: Option<String>,
  /// The kind before the user picked another one, whose typing is gone.
  was_kind: Option<ServiceKind>,
  watching: Arc<Watching>,
}

impl Draft {
  fn destination(&self, cx: &App) -> Result<Destination, Errors> {
    let name = self.name.read(cx).value().trim().to_owned();
    let mut errors = Errors {
      name: self.name_problem(&name),
      ..Errors::default()
    };
    let secret = self.secret.read(cx).secret();
    let service = match self.kind {
      ServiceKind::Discord => Service::Discord {
        address: secret,
      },
      ServiceKind::Sentry => Service::Sentry {
        dsn: secret,
      },
      ServiceKind::PagerDuty => {
        if self.region_changed() && secret.is_none() {
          errors.secret = Some(
            "The region changed, so paste the integration key again. Mako does not send a saved key to a new place."
              .into(),
          );
        }
        Service::PagerDuty {
          key: secret,
          region: self.region,
        }
      }
      ServiceKind::Webhook => Service::Webhook {
        address: secret,
        header: self.header(&mut errors, cx),
      },
    };
    // A wrong name would hide what is wrong with the rest, so the rest is checked under a good one.
    let checked_name = if errors.name.is_some() { "-" } else { &name };
    let destination = Destination::new(checked_name, service);
    let checked = destination.checked().and_then(|destination| {
      if self.saved.is_none() {
        destination.check_secrets()?;
      }
      Ok(destination)
    });
    match checked {
      Ok(destination) if errors.is_empty() => Ok(destination),
      Ok(_) => Err(errors),
      Err(error) => {
        let header = self.header_name.read(cx).value().trim().to_owned();
        errors.take(self.kind, error, &name, &header);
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

  /// The header of a webhook as the user left it. What is wrong with it goes into `errors`.
  fn header(&self, errors: &mut Errors, cx: &App) -> Option<Header> {
    let is_new_address = self.secret.read(cx).state() == SecretState::Typed;
    let saved = self.saved_header();
    match (saved, self.header_mode) {
      (Some(name), HeaderMode::Keep) => {
        if is_new_address {
          errors.header_value = Some(
            "The address changed, so type the header value again, or remove the header. Mako does not send a saved \
             secret to a new place."
              .into(),
          );
        }
        Some(Header {
          name: name.to_owned(),
          value: None,
        })
      }
      (Some(_), HeaderMode::Remove) => None,
      (saved, _) => {
        let name = self.header_name.read(cx).value().trim().to_owned();
        let value = self.header_value.read(cx).secret();
        let is_same = saved.is_some_and(|saved| saved.eq_ignore_ascii_case(&name));
        match (name.is_empty(), value) {
          (true, None) if saved.is_some() => {
            errors.header_name = Some("Type the header name, or keep or remove the saved header.".into());
            None
          }
          (true, None) => None,
          (true, Some(_)) => {
            errors.header_name = Some("A header value needs a header name.".into());
            None
          }
          (false, None) if is_same && !is_new_address => Some(Header {
            name,
            value: None,
          }),
          (false, None) => {
            errors.header_value = Some(if saved.is_some() {
              "The header name changed, so type its value again.".into()
            } else {
              "The header needs a value.".into()
            });
            None
          }
          (false, Some(value)) => Some(Header {
            name,
            value: Some(value),
          }),
        }
      }
    }
  }

  /// Whether a save would change the header of a webhook.
  fn header_changed(&self, cx: &App) -> bool {
    let has_name = self.header_name.read(cx).value().trim() != self.original_header;
    let has_value = self.header_value.read(cx).state() == SecretState::Typed;
    self.header_mode != HeaderMode::Keep || (self.shows_header_fields() && (has_name || has_value))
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
        format::count(length)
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
  fn pick(&mut self, kind: ServiceKind, window: &mut Window, cx: &mut App) {
    if self.is_locked || self.id.is_some() || kind == self.kind {
      return;
    }
    let was_typed = [&self.secret, &self.header_value].map(|field| {
      field.update(cx, |field, cx| {
        let was_typed = field.state() == SecretState::Typed;
        field.clear(cx);
        was_typed
      })
    });
    let has_name = !self.header_name.read(cx).value().is_empty();
    self.header_name.update(cx, |field, cx| field.set_value("", window, cx));
    self.was_kind = (was_typed.contains(&true) || has_name).then_some(self.kind);
    self.kind = kind;
    self.errors = Errors {
      name: self.errors.name.take(),
      ..Errors::default()
    };
  }

  /// Whether the user picked another region than the saved one.
  fn region_changed(&self) -> bool {
    match self.saved.as_ref().map(ShownDestination::service) {
      Some(ShownService::PagerDuty {
        region, ..
      }) => *region != self.region,
      _ => false,
    }
  }

  fn saved_header(&self) -> Option<&str> {
    match self.saved.as_ref()?.service() {
      ShownService::Webhook {
        header: Some(name), ..
      } => Some(name),
      _ => None,
    }
  }

  /// Whether the form shows the fields of the header. What they hold counts only then.
  fn shows_header_fields(&self) -> bool {
    self.kind == ServiceKind::Webhook && (self.saved_header().is_none() || self.header_mode == HeaderMode::Replace)
  }
}

#[derive(Clone, Default)]
struct Errors {
  header_name: Option<String>,
  header_value: Option<String>,
  name: Option<String>,
  secret: Option<String>,
}

impl Errors {
  const fn is_empty(&self) -> bool {
    self.header_name.is_none() && self.header_value.is_none() && self.name.is_none() && self.secret.is_none()
  }

  /// Puts what the watcher or the model said at its field.
  fn take(&mut self, kind: ServiceKind, error: CheckError, name: &str, header: &str) {
    let text = Some(match error.field {
      Field::Name => name_words(&error.problem, name),
      Field::HeaderName => header_name_words(&error.problem, header),
      Field::HeaderValue => header_value_words(&error.problem),
      _ => secret_words(kind, &error.problem),
    });
    match error.field {
      Field::Name => self.name = self.name.take().or(text),
      Field::HeaderName => self.header_name = text,
      Field::HeaderValue => self.header_value = text,
      _ => self.secret = text,
    }
  }
}

/// What becomes of the saved header of a webhook.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HeaderMode {
  Keep,
  Remove,
  Replace,
}

impl Mako {
  /// Opens the form for a new destination, on this kind.
  pub(super) fn add_destination(&mut self, kind: ServiceKind, window: &mut Window, cx: &mut Context<Self>) {
    let opener = self.alerts.destinations.add.clone();
    self.open_destination_form(None, kind, &opener, None, window, cx);
  }

  /// Opens the form for a new destination over the form of a rule, which waits for it.
  pub(super) fn add_destination_for_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let waits = self.alerts.form.as_ref().and_then(|form| form.fields().typed_name(cx));
    let opener = self.alerts.rules.add_destination.clone();
    self.open_destination_form(
      None,
      ServiceKind::Discord,
      &opener,
      Some(waits.unwrap_or_default()),
      window,
      cx,
    );
  }

  pub(super) fn edit_destination(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
    let row = self.alerts.destinations.rows.get(id);
    if let Some(opener) = row.map(|row| row.main.clone()).or_else(|| {
      self
        .settings
        .waiting()
        .destinations
        .iter()
        .any(|d| d.id() == id)
        .then(|| self.alerts.destinations.rows.title().clone())
    }) {
      self.open_destination_form(Some(id), ServiceKind::Discord, &opener, None, window, cx);
    }
  }

  fn open_destination_form(
    &mut self,
    id: Option<ItemId>,
    kind: ServiceKind,
    opener: &FocusHandle,
    waits: Option<String>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let Some(watching) = self.alerts.watcher.shown().as_ref().map(|shown| shown.watching.clone()) else {
      return;
    };
    let item = id.and_then(|id| watching.setup.destinations.iter().find(|item| item.id() == id));
    let pending = self
      .settings
      .waiting()
      .destinations
      .iter()
      .find(|p| Some(p.id()) == id && item.is_none())
      .map(Item::value);
    let base = id.map(|id| (id, item.map_or(0, Item::version)));
    let saved = item.map(Item::value).cloned();
    let kind = saved.as_ref().map_or(kind, |saved| shown_kind(saved.service()));
    let name = saved.as_ref().map_or(String::new(), |saved| saved.name().clone());
    use mako_config::setup::Service as Pending;
    let completing = pending.map(|p| p.name.clone());
    let name = completing.clone().unwrap_or(name);
    let (kind, header) = match pending.map(|p| &p.service) {
      Some(Pending::Discord) => (ServiceKind::Discord, None),
      Some(Pending::Sentry) => (ServiceKind::Sentry, None),
      Some(Pending::PagerDuty {
        ..
      }) => (ServiceKind::PagerDuty, None),
      Some(Pending::Webhook {
        header,
      }) => (ServiceKind::Webhook, header.clone()),
      None => (kind, None),
    };
    let name = cx.new(|cx| InputState::new(window, cx).default_value(name));
    let secret = cx.new(|cx| SecretField::new(saved.is_some(), cx));
    let original_header = header.unwrap_or_default();
    let header_name = cx.new(|cx| InputState::new(window, cx).default_value(original_header.clone()));
    let header_value = cx.new(|cx| SecretField::new(false, cx));
    let region = match saved.as_ref().map(ShownDestination::service) {
      Some(ShownService::PagerDuty {
        region, ..
      }) => *region,
      _ => match pending.map(|p| &p.service) {
        Some(Pending::PagerDuty {
          region,
        }) => *region,
        _ => Region::Us,
      },
    };
    let draft = cx.new(|_| Draft {
      completing,
      errors: Errors::default(),
      header_mode: HeaderMode::Keep,
      header_name: header_name.clone(),
      header_value: header_value.clone(),
      id,
      is_hosted: false,
      is_locked: false,
      kind,
      name: name.clone(),
      original_header,
      region,
      saved,
      secret: secret.clone(),
      waits: waits.clone(),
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
    let of_header = draft.clone();
    cx.subscribe(&header_name, move |_, _, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change) {
        of_header.update(cx, |draft, _| draft.errors.header_name = None);
        cx.notify();
      }
    })
    .detach();
    for (field, is_value) in [(&secret, false), (&header_value, true)] {
      let draft = draft.clone();
      cx.subscribe(field, move |_, _, _: &InputEvent, cx| {
        draft.update(cx, |draft, cx| {
          if is_value {
            draft.errors.header_value = None;
          } else {
            draft.errors.secret = None;
            // Not on each draw, since the parser makes copies that nothing wipes.
            draft.is_hosted = draft.kind == ServiceKind::Sentry
              && draft
                .secret
                .read(cx)
                .secret()
                .is_some_and(|secret| Dsn::parse(secret.expose()).is_ok_and(|dsn| dsn.is_hosted()));
          }
        });
        cx.notify();
      })
      .detach();
    }
    let form = Form::new(Part::Destinations, base, DestinationFields(draft), opener, cx);
    if waits.is_some() {
      // What was typed in the rule stays under this form, so nothing asks about it.
      self.hand_over(form, window, cx);
    } else {
      self.open_alert_form(form, window, cx);
    }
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

fn header_name_words(problem: &Problem, name: &str) -> String {
  match problem {
    Problem::ReservedHeader => format!(
      "Mako sets “{name}” itself, so it cannot be the secret header. The same holds for Host, Content-Length, \
       Content-Type, Transfer-Encoding, Connection and User-Agent."
    ),
    Problem::Missing => "A header value needs a header name.".into(),
    _ => "A header name holds only letters, digits and these signs: ! # $ % & ' * + - . ^ _ ` | ~".into(),
  }
}

fn header_value_words(problem: &Problem) -> String {
  match problem {
    Problem::Missing => "The header needs a value.".into(),
    Problem::TooLong {
      length, ..
    } => format!(
      "A header value has 4,000 characters at most. This one has {}.",
      format::count(*length)
    ),
    _ => "A header value holds only letters, digits, signs and spaces of plain ASCII.".into(),
  }
}

fn name_words(problem: &Problem, name: &str) -> String {
  match problem {
    Problem::Missing => "A destination needs a name.".into(),
    Problem::Taken => format!("Another destination is named “{name}”. Pick another name."),
    Problem::TooLong {
      length, ..
    } => format!(
      "A name has 100 characters at most. This one has {}.",
      format::count(*length)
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
    ShownService::Sentry {
      address: Some(origin),
    } => {
      let origin = origin.to_string();
      let site = origin.strip_prefix("https://").unwrap_or(&origin);
      format!("A DSN is saved for {site}. The rest cannot be shown.")
    }
    ShownService::PagerDuty {
      ..
    } => "A key is saved. It cannot be shown.".into(),
    ShownService::Webhook {
      address: Some(origin), ..
    } => format!("Saved: {origin}/… The rest cannot be shown, also not a user name and password in it."),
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
    ServiceKind::Webhook => (
      "Address",
      "Any http:// or https:// address of up to 2,000 characters, also on your own network.",
    ),
    ServiceKind::PagerDuty => (
      "Integration key",
      "In PagerDuty: Services, Service Directory, your service, the Integrations tab, “Add another integration”, \
       then “Events API V2”. The Integration Key is 32 letters and digits.",
    ),
    ServiceKind::Sentry => (
      "DSN",
      "In Sentry: the project, Settings, SDK Setup, “Client Keys (DSN)”. It looks like \
       https://key@o0.ingest.sentry.io/0.",
    ),
    ServiceKind::Discord => (
      "Webhook address",
      "In Discord: Edit Channel, Integrations, Webhooks, “New Webhook”, then “Copy Webhook URL”. It starts with \
       https://discord.com/api/webhooks/. For a forum channel, add ?thread_id= and the number of a thread.",
    ),
  }
}

/// What is wrong with the secret, in the words of its kind.
fn secret_words(kind: ServiceKind, problem: &Problem) -> String {
  match (kind, problem) {
    (ServiceKind::Sentry, Problem::Missing) => "Paste the DSN.".into(),
    (ServiceKind::Sentry, Problem::NoProject) => "This DSN has no project number at its end.".into(),
    (ServiceKind::Sentry, _) => "This is not a DSN. A DSN looks like https://key@o0.ingest.sentry.io/0.".into(),
    (ServiceKind::PagerDuty, Problem::Missing) => "Paste the integration key.".into(),
    (
      ServiceKind::PagerDuty,
      Problem::WrongLength {
        length, ..
      },
    ) => format!("An integration key has 32 letters and digits. This one has {length}."),
    (ServiceKind::PagerDuty, _) => "An integration key holds only letters and digits.".into(),
    (ServiceKind::Webhook, Problem::Missing) => "Type the address.".into(),
    (ServiceKind::Webhook, Problem::NotWeb | Problem::WrongAddress) => {
      "The address must start with http:// or https://.".into()
    }
    (ServiceKind::Webhook, Problem::Space) => "An address cannot hold a space.".into(),
    (
      ServiceKind::Webhook,
      Problem::TooLong {
        length,
        most,
      },
    ) => format!(
      "This address is {} characters long. The most is {}.",
      format::count(*length),
      format::count(*most)
    ),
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
