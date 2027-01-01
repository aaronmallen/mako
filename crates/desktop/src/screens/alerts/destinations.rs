//! The places that alerts go to, and how each does.

use std::collections::HashMap;

use gpui_kit::{
  AnyElement, App, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Rgba, Role, SharedString,
  StatefulInteractiveElement, Styled, Task, TestSupportExt, Window, base::A11yDisabledExt, div, prelude::FluentBuilder,
  px, relative,
};
use mako_config::{Clock, setup::Service};
use mako_model::{
  CallFailure, Delivery, DestinationHealth, Edit, EditRefusal, Instruction, Item, ItemEdit, ItemId, ListKind, Lost,
  Origin, Region, Rule, ServiceKind, ShownDestination, ShownService, Watching,
};
use mako_monitor::{ChangeNews, Shown, WatcherState};

use super::{
  form::{Form, Part, Removal},
  hosts::{name, row, tag},
  old_places::OldPlaces,
  rows::Rows,
  said,
  trial::Trials,
  words,
};
use crate::{
  app::Mako,
  format,
  palette::Palette,
  ui::{self, button, marked},
  widget::{panel, panel_header, panel_title},
};

/// From this age on, a message that waits is one that did not arrive at first. The watcher waits as long after a failure.
const LATE: i64 = 10_000;

/// What this part holds between two frames.
pub struct DestinationsPart {
  /// The button that adds one.
  pub(super) add: FocusHandle,
  asked: Option<ItemId>,
  pub(super) completed: Option<String>,
  dismissals: HashMap<ItemId, Dismissal>,
  pub(super) old_places: OldPlaces,
  removing: bool,
  pub(super) rows: Rows,
  pub(super) trials: Trials,
}

impl DestinationsPart {
  pub fn new(cx: &App) -> Self {
    Self {
      add: cx.focus_handle().tab_index(0).tab_stop(true),
      asked: None,
      completed: None,
      dismissals: HashMap::new(),
      old_places: OldPlaces::default(),
      removing: false,
      rows: Rows::new(cx),
      trials: Trials::new(),
    }
  }

  /// Takes in a new list.
  pub fn follow(&mut self, old: Option<&Shown>, new: Option<&Shown>, cx: &App) {
    let destinations = |shown: Option<&Shown>| -> Vec<ItemId> {
      let destinations = shown.map(|shown| shown.watching.setup.destinations.iter());
      destinations.into_iter().flatten().map(Item::id).collect()
    };
    self.old_places.follow(new.map(|shown| &*shown.watching), cx);
    let (old, new) = (destinations(old), destinations(new));
    self.rows.follow(&old, &new, cx);
    self.dismissals.retain(|id, _| new.contains(id));
    for id in new {
      self.dismissals.entry(id).or_insert_with(|| Dismissal::new(cx));
    }
  }

  pub(super) const fn title(&self) -> &FocusHandle {
    self.rows.title()
  }

  /// Moves the focus on from what is gone, to the row that it was in or to the next one.
  fn move_on(&self, watching: &Watching, can_dismiss: bool, window: &mut Window, cx: &mut App) {
    self.rows.move_on(window, cx);
    for item in &watching.setup.destinations {
      let (Some(row), Some(dismissal)) = (self.rows.get(item.id()), self.dismissals.get(&item.id())) else {
        continue;
      };
      let has_lost = health(watching, item.id()).is_some_and(|health| health.lost.is_some());
      let is_lost = dismissal.focus.is_focused(window) && !(has_lost && can_dismiss);
      if is_lost || row.remove.is_focused(window) {
        window.focus(&row.row, cx);
      }
    }
  }
}

/// The button that clears the messages that never arrived, and what came of it.
struct Dismissal {
  focus: FocusHandle,
  /// What went wrong, or what is not known yet.
  note: Option<String>,
  /// Hears what comes of it while it is on its way.
  task: Option<Task<()>>,
}

impl Dismissal {
  fn new(cx: &App) -> Self {
    Self {
      focus: cx.focus_handle().tab_index(0).tab_stop(true),
      note: None,
      task: None,
    }
  }
}

impl Mako {
  pub(super) fn destinations_part(
    &self,
    shown: &Shown,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> impl IntoElement + use<> {
    let (palette, part) = (&self.palette, &self.alerts.destinations);
    let watching = &*shown.watching;
    let items = &watching.setup.destinations;
    let can_test = *self.alerts.watcher.state() == WatcherState::Watching && !shown.is_old;
    let can_change = can_test && watching.can_write;
    part.move_on(watching, can_change, window, cx);
    let failing = failing(watching);
    let missing = &self.settings.waiting().destinations;
    let mut summary = match items.len() + missing.len() {
      0 => "None yet. Without one, no alert leaves the watcher.".to_owned(),
      1 => "1 destination.".to_owned(),
      count => format!("{count} destinations."),
    };
    match missing.len() {
      0 => {}
      _ if items.is_empty() => summary += " None is complete.",
      1 => summary += " 1 is not complete.",
      n => summary += &format!(" {n} are not complete."),
    }
    match failing {
      0 => {}
      1 => summary += " 1 does not take messages now.",
      failing => summary += &format!(" {failing} do not take messages now."),
    }
    if shown.is_old {
      summary = format!("As of the last contact: {summary}");
    }
    let color = if failing == 0 && missing.is_empty() {
      palette.muted
    } else {
      palette.warn
    };
    let header = panel_header(palette)
      .child(
        panel_title(None, "Destinations", palette)
          .id("destinations-title")
          .aria_label("Destinations")
          .focus_visible(Styled::underline)
          .role(Role::Heading)
          .test_support()
          .track_focus(part.rows.title()),
      )
      // Each row says by itself when it starts to fail, so this is not read out too.
      .child(
        div()
          .flex_auto()
          .line_height(relative(1.4))
          .w(palette.text_width(200.0))
          .min_w(px(0.0))
          .max_w_full()
          .child(said("destinations-summary", summary, color, Role::Label)),
      )
      .children(self.saved_badge(Part::Destinations))
      .when(!shown.is_old, |header| {
        let can_add = can_change && items.len() < ListKind::Destinations.most() && self.alerts.form.is_none();
        let label = if items.len() >= ListKind::Destinations.most() {
          "Add a destination. The watcher holds 20 destinations, which is the most. Remove one to add another."
        } else {
          "Add a destination"
        };
        header.child(
          button("destinations-add", label, palette)
            .max_w_full()
            .whitespace_normal()
            .h_auto()
            .min_h(px(44.0 * self.text_scale.max(1.0)))
            .when(!can_add, |button| ui::off(button, palette))
            .when(can_add, |button| {
              button.on_click(cx.listener(|this, _, window, cx| {
                this.add_destination(ServiceKind::Discord, window, cx);
              }))
            })
            .child("+ Add a destination")
            .test_support()
            .track_focus(&part.add)
            .a11y_disabled(!can_add),
        )
      });
    let lead = if shown.is_old {
      Some((
        "Mako cannot reach the watcher. These are the destinations as Mako last knew them. Nothing can be pressed now.",
        palette.warn,
      ))
    } else if !watching.can_write {
      Some((
        "The watcher cannot write its file, so nothing can be added, changed or removed now. The top of this page says \
         what to do.",
        palette.warn,
      ))
    } else if items.len() >= ListKind::Destinations.most() {
      Some((
        "The watcher holds 20 destinations, which is the most. Remove one to add another.",
        palette.muted,
      ))
    } else {
      None
    };
    let lead = lead.map(|(text, color)| {
      div().px(px(20.0)).pt(px(14.0)).line_height(relative(1.4)).child(said(
        "destinations-lead",
        text,
        color,
        Role::Label,
      ))
    });
    let open = self
      .alerts
      .form
      .as_ref()
      .filter(|form| form.part() == Part::Destinations);
    let open = open.and_then(Form::item);
    let mut form = self.render_form(Part::Destinations, window, cx);
    // Only the question of a removal stands at its destination.
    let is_edit = self.alerts.form.as_ref().is_some_and(Form::is_edit);
    let is_above = is_edit || items.iter().all(|item| Some(item.id()) != open);
    let above = is_above.then(|| form.take()).flatten();
    let rows: Vec<_> = items
      .iter()
      .map(|item| {
        let form = if Some(item.id()) == open { form.take() } else { None };
        self.destination_row(item, shown, can_test, can_change, form, cx)
      })
      .collect();
    let old_places = self.old_places(watching, can_change, cx);
    panel(palette)
      .child(header)
      .children(lead)
      .children(above.map(|form| div().px(px(20.0)).pt(px(14.0)).child(form)))
      .children(old_places)
      .children(
        (items.is_empty() && missing.is_empty()).then(|| self.kinds(can_change && self.alerts.form.is_none(), cx)),
      )
      .children(rows)
      .children(
        missing
          .iter()
          .map(|item| self.waiting_row(item, watching, can_change, cx)),
      )
  }

  fn destination_row(
    &self,
    item: &Item<ShownDestination>,
    shown: &Shown,
    can_test: bool,
    can_change: bool,
    form: Option<AnyElement>,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let (palette, watching, id, destination) = (&self.palette, &*shown.watching, item.id(), item.value());
    let (number, service) = (String::from(id), destination.service());
    let kind = words::service(service);
    let clock = self.settings.clock();
    let state = State::of(item, watching, clock);
    let rules = watching.setup.rules.iter();
    let rules = match rules.filter(|rule| rule.value().destinations().contains(&id)).count() {
      0 => "no rule uses it".to_owned(),
      1 => "1 rule uses it".to_owned(),
      count => format!("{count} rules use it"),
    };
    let place = place(service);
    let is_plain = origin(service).is_some_and(Origin::is_plain);
    let plain = "http: others on the network can read what it sends";
    let mut spoken = format!("{}, {kind}, {place}. ", destination.name());
    if is_plain {
      spoken += &format!("{plain}. ");
    }
    spoken += joined(&[&format!("{rules}. {}.", state.title), &state.help]).as_str();
    // The time of the last message changes with each one, which nobody has to hear.
    let is_steady = state.title.starts_with("Works,");
    let role = if is_steady { Role::Label } else { Role::Status };
    let line = div()
      .id(SharedString::from(format!("destination-state-{number}")))
      .aria_label(format!("{}: {}", destination.name(), state.title))
      .role(role)
      .text_color(state.tone.color(palette))
      .child(state.title)
      .test_support();
    let help = (!state.help.is_empty()).then(|| {
      said(
        SharedString::from(format!("destination-help-{number}")),
        state.help,
        palette.muted,
        Role::Label,
      )
    });
    let lost = health(watching, id).and_then(|health| health.lost);
    let lost = lost.map(|lost| self.lost_box(item, lost, watching.now, can_change, cx));
    let (trial, send) = self.trial_part(item, shown, can_test, cx);
    let focus = self.alerts.destinations.rows.get(id);
    let is_open = form.is_some();
    let remove = (can_change && !is_open).then(|| {
      button(
        SharedString::from(format!("destination-remove-{number}")),
        format!("Remove the destination {}", destination.name()),
        palette,
      )
      .on_click(cx.listener(move |this, _, window, cx| this.remove_destination(id, window, cx)))
      .child("Remove")
      .test_support()
      .when_some(focus, |button, focus| button.track_focus(&focus.remove))
    });
    let edit = (can_change && !is_open).then(|| {
      button(
        SharedString::from(format!("destination-edit-{number}")),
        format!("Edit the destination {}", destination.name()),
        palette,
      )
      .on_click(cx.listener(move |this, _, window, cx| this.edit_destination(id, window, cx)))
      .child("Edit")
      .test_support()
      .when_some(focus, |button, focus| button.track_focus(&focus.main))
    });
    let buttons = (!shown.is_old && !is_open).then(|| {
      div()
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .pt(px(4.0))
        .child(send)
        .children(edit)
        .children(remove)
    });
    let form = form.map(|form| div().pt(px(8.0)).child(form));
    row(SharedString::from(format!("destination-{number}")), spoken, palette)
      .when_some(self.alerts.destinations.rows.get(id), |row, focus| {
        row.track_focus(&focus.row)
      })
      .when(shown.is_old, |row| palette.old(row))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap_x(px(12.0))
          .gap_y(px(4.0))
          .items_center()
          .min_w(px(0.0))
          .child(mark(service, palette))
          .child(name(destination.name(), palette))
          .child(div().child(kind))
          .child(div().min_w(px(0.0)).text_color(palette.muted).child(place))
          .children(is_plain.then(|| {
            tag(plain.into(), palette)
              .border_color(palette.warn)
              .text_color(palette.warn)
          }))
          .child(tag(rules, palette)),
      )
      .child(line)
      .children(help)
      .children(lost)
      .child(trial)
      .children(buttons)
      .children(form)
  }

  fn dismiss_lost(&mut self, id: ItemId, cx: &mut Context<Self>) {
    let mut change = self.monitor.change_watcher(Instruction::DismissLost(id));
    let Some(dismissal) = self.alerts.destinations.dismissals.get_mut(&id) else {
      return;
    };
    dismissal.note = None;
    dismissal.task = Some(cx.spawn(async move |this, cx| {
      while let Some(news) = change.next().await {
        let is_last = news != ChangeNews::NoAnswer;
        let is_open = this.update(cx, |this, cx| this.hear_dismissal(id, &news, cx));
        if is_last || is_open.is_err() {
          return;
        }
      }
    }));
    cx.notify();
  }

  fn hear_dismissal(&mut self, id: ItemId, news: &ChangeNews, cx: &mut Context<Self>) {
    if let Some(dismissal) = self.alerts.destinations.dismissals.get_mut(&id) {
      dismissal.note = not_dismissed(news);
      if *news != ChangeNews::NoAnswer {
        dismissal.task = None;
      }
    }
    self.follow_agents(cx);
    cx.notify();
  }

  /// What a destination is, with a card for each kind that opens the form on it.
  fn kinds(&self, can_add: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let kinds = [
      (
        ServiceKind::PagerDuty,
        "PagerDuty",
        "Opens an incident on a service, and closes it when the alert ends.",
      ),
      (
        ServiceKind::Discord,
        "Discord",
        "Posts a message in a channel at the start and at the end.",
      ),
      (
        ServiceKind::Sentry,
        "Sentry",
        "Makes an issue in a project. Mako cannot close it.",
      ),
      (ServiceKind::Webhook, "Webhook", "Sends JSON to an address of your own."),
    ];
    let cards = kinds.map(|(service, kind, what)| {
      div()
        .id(SharedString::from(format!("destination-kind-{kind}")))
        .aria_label(format!("{kind}. {what}"))
        .border_2()
        .border_color(palette.line)
        .flex()
        .flex_auto()
        .flex_col()
        .focus_visible(|style| style.border_color(palette.strong))
        .gap(px(6.0))
        .w(palette.text_width(220.0))
        .min_w(px(0.0))
        .max_w_full()
        .px(px(14.0))
        .py(px(12.0))
        .role(Role::Button)
        .when(can_add, |card| {
          card
            .cursor_pointer()
            .tab_index(0)
            .on_click(cx.listener(move |this, _, window, cx| this.add_destination(service, window, cx)))
        })
        .child(
          div()
            .flex()
            .gap(px(10.0))
            .items_center()
            .child(mark_of(kind, palette))
            .child(div().text_color(palette.strong).child(kind)),
        )
        .child(div().text_color(palette.muted).child(what))
        .test_support()
    });
    div()
      .flex()
      .flex_col()
      .gap(px(10.0))
      .line_height(relative(1.4))
      .px(px(20.0))
      .py(px(16.0))
      .child("A destination is where alerts go. Without one, no alert leaves the watcher. Pick the kind you use:")
      .child(div().flex().flex_wrap().gap(px(10.0)).children(cards))
  }

  /// The box about the messages that never arrived.
  fn lost_box(
    &self,
    item: &Item<ShownDestination>,
    lost: Lost,
    now: i64,
    can_change: bool,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let (palette, id) = (&self.palette, item.id());
    let number = String::from(id);
    let last = format::moment(lost.last, now, self.settings.clock());
    let count = if lost.count == 1 {
      format!("1 message never arrived, given up {last}.")
    } else {
      let count = format::count(usize::try_from(lost.count).unwrap_or(usize::MAX));
      format!("{count} messages never arrived, the last one {last}.")
    };
    let text = format!(
      "{count} The service said it would never take them, or too many waited. This stays for every Mako until somebody \
       dismisses it."
    );
    let dismissal = self.alerts.destinations.dismissals.get(&id);
    let is_going = dismissal.is_some_and(|dismissal| dismissal.task.is_some());
    let note = dismissal.and_then(|dismissal| dismissal.note.clone());
    let dismiss = can_change.then(|| {
      let label = if is_going { "Dismissing…" } else { "Dismiss" };
      let spoken = format!(
        "{label}: the count of messages that never arrived at {}",
        item.value().name()
      );
      button(
        SharedString::from(format!("destination-dismiss-{number}")),
        spoken,
        palette,
      )
      .when(is_going, |button| ui::off(button, palette))
      .when(!is_going, |button| {
        button.on_click(cx.listener(move |this, _, _, cx| this.dismiss_lost(id, cx)))
      })
      .child(label)
      .test_support()
      .when_some(dismissal, |button, dismissal| button.track_focus(&dismissal.focus))
      .a11y_disabled(is_going)
    });
    div()
      .border_2()
      .border_color(palette.warn)
      .flex()
      .flex_wrap()
      .gap_x(px(14.0))
      .gap_y(px(8.0))
      .items_center()
      .min_w(px(0.0))
      .px(px(10.0))
      .py(px(8.0))
      .child(
        div()
          .flex()
          .flex_auto()
          .flex_col()
          .gap(px(4.0))
          .w(palette.text_width(240.0))
          .min_w(px(0.0))
          .max_w_full()
          .child(said(
            SharedString::from(format!("destination-lost-{number}")),
            text,
            palette.warn,
            Role::Label,
          ))
          .children(note.map(|note| {
            said(
              SharedString::from(format!("destination-lost-note-{number}")),
              note,
              palette.warn,
              Role::Status,
            )
          })),
      )
      .children(dismiss)
  }

  fn omit_destination(&mut self, id: ItemId, cx: &mut Context<Self>) {
    let part = &mut self.alerts.destinations;
    if part.removing {
      return;
    }
    if part.asked != Some(id) {
      part.asked = Some(id);
      cx.notify();
      return;
    }
    part.removing = true;
    let monitor = self.monitor.clone();
    cx.spawn(async move |this, cx| {
      let result = cx
        .background_executor()
        .spawn(async move { monitor.omit(mako_monitor::Omit::Destination(id)).await })
        .await;
      let _ = this.update(cx, |this, cx| {
        this.alerts.destinations.removing = false;
        this.alerts.destinations.asked = None;
        if result.is_err() {
          this.error = Some("Mako could not remove the destination. Check Alerts and try again.".into());
        }
        this.settings = this.monitor.settings();
        cx.notify();
      });
    })
    .detach();
    cx.notify();
  }

  fn remove_destination(&mut self, id: ItemId, window: &mut Window, cx: &mut Context<Self>) {
    let Some(shown) = self.alerts.watcher.shown() else {
      return;
    };
    let watching = shown.watching.clone();
    let item = watching.setup.destinations.iter().find(|item| item.id() == id);
    let (Some(item), Some(row)) = (item, self.alerts.destinations.rows.get(id)) else {
      return;
    };
    let name = item.value().name().clone();
    let users: Vec<_> = watching
      .setup
      .rules
      .iter()
      .filter(|rule| rule.value().destinations().contains(&id))
      .cloned()
      .collect();
    let waiting = health(&watching, id).map_or(0, |health| health.waiting);
    let open = open_alerts(&watching, id);
    let incomplete: Vec<_> = self.settings.waiting().destinations.iter().map(Item::id).collect();
    let asked = name.clone();
    let removal = Removal {
      edit: Box::new(|id, version, rules| {
        Edit::Destination(ItemEdit::Remove {
          id,
          rules,
          version,
        })
      }),
      item: format!("“{name}”"),
      question: Box::new(move |rules| removal_question(&asked, rules, id, waiting, open, &incomplete)),
      rules: users,
    };
    let after = self.alerts.destinations.rows.after(&watching.setup.destinations, id);
    let form = Form::new(Part::Destinations, Some((id, item.version())), removal, &row.remove, cx).removing(after);
    self.open_alert_form(form, window, cx);
  }

  fn waiting_row(
    &self,
    item: &Item<mako_config::setup::Destination>,
    watching: &Watching,
    can_change: bool,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let id = item.id();
    let place = item.value();
    let name = &place.name;
    let (kind, need) = details(&place.service);
    let uses = watching
      .setup
      .rules
      .iter()
      .filter(|r| r.value().destinations().contains(&id))
      .count();
    let users = match uses {
      0 => "no rule uses it".to_owned(),
      1 => "1 rule uses it".into(),
      n => format!("{n} rules use it"),
    };
    let full = watching.setup.destinations.len() >= ListKind::Destinations.most();
    let part = &self.alerts.destinations;
    let asking = part.asked == Some(id);
    let enabled = can_change && !part.removing && self.alerts.form.is_none();
    let label = if asking { "Remove" } else { "Complete it" };
    let other = if asking { "Cancel" } else { "Remove" };
    let question = if asking {
      format!(
        "Remove “{name}”? {} A rule with no other destination then sends nothing.",
        match uses {
          0 => "No rule uses it.".into(),
          1 => "1 rule uses it and loses it.".into(),
          n => format!("{n} rules use it and lose it."),
        }
      )
    } else if !can_change {
      if watching.can_write {
        "Mako cannot reach the watcher, so nothing can be completed now.".into()
      } else {
        "The watcher cannot save, so nothing can be completed now.".into()
      }
    } else if full {
      "The watcher holds 20 destinations, which is the most. Remove one to complete this.".into()
    } else {
      "It came with a setup file, which holds no key and no address. Nothing is sent there, and no message waits. Once complete, it gets the alerts that are open then.".into()
    };
    let text = format!("Not complete: it needs {need}");
    let key = String::from(id);
    div()
      .id(SharedString::from(format!("incomplete-{key}")))
      .aria_label(format!("{name}. {kind}. {users}. {text}. {question}"))
      .flex()
      .flex_col()
      .gap(px(8.0))
      .p(px(20.0))
      .border_t_2()
      .border_dashed()
      .border_color(palette.line)
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(12.0))
          .child(name.clone())
          .child(kind)
          .child(users),
      )
      .child(div().text_color(palette.warn).child(text))
      .child(div().text_color(palette.muted).child(question))
      .when(enabled, |row| {
        row.child(
          div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .when(!full || asking, |d| {
              d.child(
                button(
                  SharedString::from(format!("complete-{key}")),
                  format!("{label}: {name}"),
                  palette,
                )
                .map(|button| marked(button, palette))
                .on_click(cx.listener(move |this, _, window, cx| {
                  if asking {
                    this.omit_destination(id, cx)
                  } else {
                    this.alerts.destinations.asked = None;
                    this.edit_destination(id, window, cx)
                  }
                }))
                .child(label)
                .test_support(),
              )
            })
            .child(
              button(
                SharedString::from(format!("omit-{key}")),
                format!("{other}: {name}"),
                palette,
              )
              .on_click(cx.listener(move |this, _, _, cx| {
                if asking {
                  this.alerts.destinations.asked = None;
                  cx.notify();
                } else {
                  this.omit_destination(id, cx)
                }
              }))
              .child(other)
              .test_support(),
            ),
        )
      })
      .test_support()
  }
}

/// How a destination does, in words.
#[derive(Debug, PartialEq)]
struct State {
  help: String,
  title: String,
  tone: Tone,
}

impl State {
  fn new(tone: Tone, title: impl Into<String>, help: impl Into<String>) -> Self {
    Self {
      help: help.into(),
      title: title.into(),
      tone,
    }
  }

  fn of(item: &Item<ShownDestination>, watching: &Watching, clock: &Clock) -> Self {
    let Some(health) = health(watching, item.id()) else {
      return Self::new(Tone::Quiet, "Not known yet", "");
    };
    let service = item.value().service();
    let time = |at| format::moment(at, watching.now, clock);
    let since = health
      .failing_since
      .map_or("now".to_owned(), |at| format!("since {}", time(at)));
    let waiting = waiting(health, &time);
    match health.delivery {
      Delivery::Fails => {
        let title = match health.failure {
          Some(failure) => format!("Fails {since}: {}", reason(failure)),
          None => format!("Fails {since}"),
        };
        let help = match (health.waiting, health.next_try) {
          (0, _) => "Nothing waits. The watcher tries again with the next alert.".to_owned(),
          (_, Some(at)) => format!(
            "The watcher tries again at {}, with longer waits up to 15 minutes. {waiting} {} The other destinations are \
             not held up.",
            time(at),
            go_out(health.waiting)
          ),
          (_, None) => format!(
            "The watcher tries again now, with longer waits up to 15 minutes. {waiting} {} The other destinations are \
             not held up.",
            go_out(health.waiting)
          ),
        };
        Self::new(Tone::Warning, title, help)
      }
      Delivery::Gone => Self::new(
        Tone::Bad,
        "Gone",
        "Discord says that this webhook does not exist, and asks not to call it again. The watcher stopped trying, and a \
         test is not possible. Edit it and give it a new address.",
      ),
      Delivery::NeverUsed => Self::new(
        Tone::Quiet,
        "Never used",
        "Nothing was sent yet. Send a test to see that it arrives.",
      ),
      Delivery::Refused => refused(service, health, &since, &waiting, &time),
      Delivery::ToldToWait => {
        let title = match health.next_try {
          Some(at) => format!("Told to wait until {}", time(at)),
          None => "Told to wait".into(),
        };
        let why = match service {
          ShownService::Discord {
            ..
          } if shares_wait(item.id(), health, watching) => {
            "Discord had too many messages and named this time. It says so for all its webhooks at once, so each Discord \
             destination waits."
          }
          ShownService::Discord {
            ..
          } => "Discord had too many messages and named this time.",
          ShownService::PagerDuty {
            ..
          } => "PagerDuty asked for this pause.",
          ShownService::Sentry {
            ..
          } => "Sentry asked for this pause.",
          ShownService::Webhook {
            ..
          } => "Your server asked for this pause.",
        };
        Self::new(
          Tone::Warning,
          title,
          joined(&[why, "Nothing to do but wait.", &waiting]),
        )
      }
      // A message that just came is on its way, and says nothing about a failure before.
      Delivery::Works if health.waiting_since.is_some_and(|at| watching.now - at >= LATE) => {
        let help = if health.waiting == 1 {
          "1 waiting message goes out now. It keeps the time at which its alert started or ended.".to_owned()
        } else {
          format!(
            "{} waiting messages go out now, oldest first. Each keeps the time at which its alert started or ended.",
            format::count(health.waiting)
          )
        };
        Self::new(Tone::Good, "Works again", help)
      }
      Delivery::Works => {
        let title = match health.arrived {
          Some(at) => format!("Works, last sent {}", time(at)),
          None => "Works".into(),
        };
        Self::new(Tone::Good, title, "")
      }
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Tone {
  Bad,
  Good,
  Quiet,
  Warning,
}

impl Tone {
  pub(super) const fn color(self, palette: &Palette) -> Rgba {
    match self {
      Self::Bad => palette.bad,
      Self::Good => palette.good,
      Self::Quiet => palette.muted,
      Self::Warning => palette.warn,
    }
  }
}

pub(crate) fn details(service: &Service) -> (String, &'static str) {
  match service {
    Service::Discord => ("Discord".to_owned(), "the webhook address"),
    Service::PagerDuty {
      region,
    } => (
      format!("PagerDuty, {}", if *region == Region::Eu { "EU" } else { "US" }),
      "the integration key",
    ),
    Service::Sentry => ("Sentry".into(), "the DSN"),
    Service::Webhook {
      header: Some(header),
    } => (
      format!("Webhook, header {header}"),
      "the address and the value of its header",
    ),
    Service::Webhook {
      header: None,
    } => ("Webhook".into(), "the address"),
  }
}

/// How many destinations take no messages now.
pub(super) fn failing(watching: &Watching) -> usize {
  let items = watching.setup.destinations.iter();
  items.filter(|item| watching.is_failing(item.id())).count()
}

/// What the user reads when a press on "Dismiss" did not simply work.
pub(super) fn not_dismissed(news: &ChangeNews) -> Option<String> {
  let text = match news {
    ChangeNews::MovedOn(_) | ChangeNews::Saved(_) | ChangeNews::SavedNotShown(_) => return None,
    ChangeNews::CannotTell => "Mako cannot tell whether the watcher dismissed it. If it still shows, press again.",
    ChangeNews::NoAnswer => {
      "The watcher did not answer. It may or may not have dismissed this. Mako asks once it reaches the watcher."
    }
    ChangeNews::NotRunning => "Not dismissed: the watcher does not run now.",
    ChangeNews::NotSaved => "Not dismissed: the watcher did not answer. Try again.",
    ChangeNews::NotSent(_) => "Not dismissed: Mako cannot reach the watcher.",
    ChangeNews::Refused(EditRefusal::CannotWrite) => "Not dismissed: the watcher could not write its file.",
    ChangeNews::Refused(_) => "Not dismissed: the watcher refused it.",
  };
  Some(text.into())
}

/// How many open alerts send to a destination.
pub(super) fn open_alerts(watching: &Watching, id: ItemId) -> usize {
  let sends_there = |rule: ItemId| {
    let rule = watching.setup.rules.iter().find(|item| item.id() == rule);
    rule.is_some_and(|rule| rule.value().destinations().contains(&id))
  };
  watching.alerts.iter().filter(|alert| sends_there(alert.rule)).count()
}

pub(super) fn reason(failure: CallFailure) -> String {
  match failure {
    CallFailure::NoAnswer => "no answer in 10 seconds".into(),
    CallFailure::NoConnection => "no connection".into(),
    CallFailure::NoSuchAddress => "there is no such address".into(),
    CallFailure::NoThread => "the thread in Discord is not there".into(),
    CallFailure::NotTrusted => "its certificate is not trusted".into(),
    CallFailure::Redirect => "it points to another address".into(),
    CallFailure::Status(status) => {
      let what = match status {
        400 | 413 | 415 | 422 => "the service did not accept this message",
        401 | 403 => "the key was refused",
        404 | 410 => "nothing is at that address",
        429 => "too many messages",
        500.. => "an error at the service",
        _ => "an answer that the watcher does not know",
      };
      format!("{what} (answer {status})")
    }
  }
}

const fn go_out(waiting: usize) -> &'static str {
  if waiting == 1 {
    "It goes out once this works."
  } else {
    "They go out once this works."
  }
}

fn health(watching: &Watching, id: ItemId) -> Option<&DestinationHealth> {
  watching.destinations.iter().find(|health| health.destination == id)
}

/// Puts sentences behind one another, without the empty ones.
fn joined(sentences: &[&str]) -> String {
  let sentences: Vec<_> = sentences.iter().filter(|text| !text.is_empty()).copied().collect();
  sentences.join(" ")
}

fn mark(service: &ShownService, palette: &Palette) -> impl IntoElement + use<> {
  mark_of(words::service(service), palette)
}

/// A mark of Mako's own for each kind, and no logo.
fn mark_of(kind: &str, palette: &Palette) -> impl IntoElement + use<> {
  let sign = match kind {
    "PagerDuty" => "!",
    "Discord" => "#",
    "Sentry" => "◇",
    _ => "↗",
  };
  div()
    .border_2()
    .border_color(palette.line)
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .line_height(relative(1.0))
    .size(crate::widget::scaled(22.0))
    .text_color(palette.strong)
    .text_size(palette.text_size(18.0))
    .when(kind == "PagerDuty", Styled::rounded_full)
    .when(kind == "Webhook", Styled::border_dashed)
    .child(ui::signs(sign))
}

const fn origin(service: &ShownService) -> Option<&Origin> {
  match service {
    ShownService::Discord {
      address,
    }
    | ShownService::Sentry {
      address,
    }
    | ShownService::Webhook {
      address, ..
    } => address.as_ref(),
    ShownService::PagerDuty {
      ..
    } => None,
  }
}

/// Where the messages go, which is never more than the start of an address.
fn place(service: &ShownService) -> String {
  if let ShownService::PagerDuty {
    region, ..
  } = service
  {
    let place = match region {
      Region::Eu => "events.eu.pagerduty.com, EU",
      Region::Us => "events.pagerduty.com, US",
    };
    return place.into();
  }
  let Some(origin) = origin(service).map(ToString::to_string) else {
    return "no address".into();
  };
  match service {
    ShownService::Webhook {
      ..
    } => format!("{origin}/…"),
    // It is always https there, but for a Sentry of one's own.
    _ => origin.strip_prefix("https://").unwrap_or(&origin).to_owned(),
  }
}

fn refused(
  service: &ShownService,
  health: &DestinationHealth,
  since: &str,
  waiting: &str,
  time: &impl Fn(i64) -> String,
) -> State {
  let title = match health.failure {
    None => format!("Refused {since}"),
    Some(CallFailure::Status(status)) if !matches!(status, 404 | 410) => format!("Refused {since}, answer {status}"),
    Some(failure) => format!("Refused {since}: {}", reason(failure)),
  };
  let is_thread = health.failure == Some(CallFailure::NoThread);
  let what = match service {
    ShownService::PagerDuty {
      ..
    } => "The service does not accept the key.",
    ShownService::Sentry {
      ..
    } => "The service does not accept the DSN.",
    ShownService::Discord {
      ..
    } if is_thread => "The channel is there, but the thread in the address is not.",
    ShownService::Webhook {
      header: Some(_), ..
    } => "The service does not accept the address or its secret header.",
    ShownService::Discord {
      ..
    }
    | ShownService::Webhook {
      ..
    } => "The service does not accept the address.",
  };
  let next = match (health.waiting, health.next_try) {
    (0, _) => "The watcher tries again with the next alert, once an hour at most.".to_owned(),
    (_, Some(at)) => format!("The watcher tries once an hour, next at {}.", time(at)),
    (_, None) => "The watcher tries once an hour, and does so now.".to_owned(),
  };
  let advice = if is_thread {
    "Edit it and type an address with a thread that is there, or with none."
  } else {
    "Edit it and type a new one."
  };
  State::new(Tone::Bad, title, joined(&[what, &next, advice, waiting]))
}

/// The question before a destination goes, with the rules that use it now.
fn removal_question(
  name: &str,
  rules: &[Item<Rule>],
  id: ItemId,
  waiting: usize,
  open: usize,
  incomplete: &[ItemId],
) -> String {
  let mut said = format!("Remove “{name}”?");
  match rules.len() {
    0 => said += " No rule uses it.",
    1 => said += " 1 rule uses it and loses it.",
    count => said += &format!(" {count} rules use it and lose it."),
  }
  let silent: Vec<_> = rules
    .iter()
    .filter(|rule| {
      rule
        .value()
        .destinations()
        .iter()
        .all(|other| *other == id || incomplete.contains(other))
    })
    .map(|rule| format!("“{}”", rule.value().name()))
    .collect();
  match silent.as_slice() {
    [] => {}
    [one] => said += &format!(" Then {one} sends nothing."),
    [first @ .., last] => said += &format!(" Then {} and {last} send nothing.", first.join(", ")),
  }
  match waiting {
    0 => {}
    1 => said += " 1 message that waits there is dropped.",
    count => said += &format!(" {} messages that wait there are dropped.", format::count(count)),
  }
  match open {
    0 => {}
    1 => said += " For 10 minutes the watcher tries to send the end of its 1 open alert. Then it forgets the key.",
    count => {
      said += &format!(
        " For 10 minutes the watcher tries to send the ends of its {count} open alerts. Then it forgets the key."
      );
    }
  }
  said
}

/// Whether another Discord destination waits for the same time.
fn shares_wait(id: ItemId, health: &DestinationHealth, watching: &Watching) -> bool {
  let mut others = watching.setup.destinations.iter().filter(|item| item.id() != id);
  others.any(|item| {
    let is_discord = matches!(item.value().service(), ShownService::Discord { .. });
    let other = self::health(watching, item.id());
    is_discord && other.is_some_and(|other| other.delivery == health.delivery && other.next_try == health.next_try)
  })
}

/// Says how many messages wait and since when, or nothing.
fn waiting(health: &DestinationHealth, time: &impl Fn(i64) -> String) -> String {
  let since = health.waiting_since.map(time);
  match (health.waiting, since) {
    (0, _) => String::new(),
    (1, Some(since)) => format!("1 message waits, since {since}."),
    (1, None) => "1 message waits.".into(),
    (count, Some(since)) => format!("{} messages wait, the oldest since {since}.", format::count(count)),
    (count, None) => format!("{} messages wait.", format::count(count)),
  }
}
