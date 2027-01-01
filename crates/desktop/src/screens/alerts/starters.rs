//! The rules that Mako offers to start with.

use std::collections::VecDeque;

use gpui_kit::{
  App, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, Task, TestSupportExt, Window, base::A11yDisabledExt, div, prelude::FluentBuilder,
  px, relative,
};
use mako_config::Temperature;
use mako_model::{Edit, EditRefusal, Field, Instruction, Item, ItemEdit, ListKind, Problem, Rule, Starter, Watching};
use mako_monitor::{ChangeNews, Shown, WatcherState, propose_names};

use super::{form::is_saved_over, said, words};
use crate::{
  app::Mako,
  widget::{button, link},
};

impl Mako {
  /// Whether a rule can be added now.
  pub(super) fn can_add_rule(&self, watching: &Watching) -> bool {
    let is_watching = *self.alerts.watcher.state() == WatcherState::Watching;
    is_watching && watching.can_write && watching.setup.rules.len() < ListKind::Rules.most()
  }

  /// The box with the starters that the watcher does not have. It is open while there is no rule, and folds after that.
  pub(super) fn starters_box(
    &self,
    shown: &Shown,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Option<impl IntoElement + use<>> {
    let (palette, part) = (&self.palette, &self.alerts.rules.starters);
    let watching = &*shown.watching;
    let rules = &watching.setup.rules;
    part.move_on(watching, self.alerts.rules.rows.title(), window, cx);
    let can_add = self.can_add_rule(watching);
    let is_going = part.offers.iter().any(|offer| offer.progress.is_some());
    let offers: Vec<_> = part.offers.iter().filter(|offer| offer.shows(watching)).collect();
    if offers.is_empty() || !(can_add || is_going) {
      return None;
    }
    let left = part
      .offers
      .iter()
      .filter(|offer| !is_taken(offer.starter, watching))
      .count();
    let free = offers
      .iter()
      .filter(|offer| offer.is_free() && !is_taken(offer.starter, watching))
      .count();
    let is_open = rules.is_empty() || part.is_unfolded;
    let title = match (rules.len(), left) {
      (0, _) => "Start with these four rules".to_owned(),
      (_, 0) => "Each starter rule is added".to_owned(),
      (_, 1) => "1 starter rule is not added".to_owned(),
      (_, left) => format!("{left} starter rules are not added"),
    };
    let toggle = (!rules.is_empty()).then(|| {
      let label = if part.is_unfolded { "Hide them" } else { "Show them" };
      link("starters-toggle".into(), label, palette)
        .aria_expanded(part.is_unfolded)
        .on_click(cx.listener(|this, _, _, cx| {
          let part = &mut this.alerts.rules.starters;
          part.is_unfolded = !part.is_unfolded;
          cx.notify();
        }))
        .test_support()
    });
    let lead = if rules.is_empty() {
      "A rule says what is worth an alert. Each starter covers every host, also those added later, and goes to every \
       destination there is now. After that it is a rule like any other."
    } else {
      "A starter you removed is offered again. One you renamed or edited still counts as added."
    };
    let only_waiting = watching.setup.destinations.is_empty() && !self.settings.waiting().destinations.is_empty();
    let can_add = can_add && !only_waiting;
    let note = match (watching.setup.hosts.is_empty(), watching.setup.destinations.is_empty()) {
      (_, true) if only_waiting => Some("No destination is complete yet. Complete one, then add these rules."),
      (false, false) => None,
      (false, true) => Some("There is no destination yet. A starter you add now sends nothing until it gets one."),
      (true, false) => {
        Some("The watcher watches no host yet. A starter you add now has nothing to alert on until it does.")
      }
      (true, true) => {
        Some("There is no host and no destination yet. A starter you add now sends nothing until the watcher has both.")
      }
    };
    let rows: Vec<_> = offers
      .iter()
      .map(|offer| self.starter_row(offer, watching, can_add, cx))
      .collect();
    let all = (free > 1 || part.add_all.is_focused(window)).then(|| {
      let can_add = can_add && free > 1;
      let label = if free == 4 {
        "Add all four".to_owned()
      } else {
        format!("Add all {free}")
      };
      let label = if free > 1 { label } else { "Add all".to_owned() };
      button("starters-all", label.clone(), palette)
        .border_color(if can_add { palette.accent } else { palette.line })
        .when(!can_add, |button| button.text_color(palette.muted))
        .when(can_add, |button| {
          button.on_click(cx.listener(|this, _, _, cx| this.add_starters(&Starter::ALL, cx)))
        })
        .child(label)
        .test_support()
        .track_focus(&part.add_all)
        .a11y_disabled(!can_add)
    });
    let own = button("starters-own", "Write a rule of your own", palette)
      .max_w_full()
      .whitespace_normal()
      .h_auto()
      .min_h(px(44.0 * self.text_scale.max(1.0)))
      .when(!can_add, |button| button.text_color(palette.muted))
      .when(can_add, |button| {
        button.on_click(cx.listener(|this, _, window, cx| this.add_rule(window, cx)))
      })
      .child("Write a rule of your own")
      .test_support()
      .a11y_disabled(!can_add);
    let frame = div()
      .id("starters")
      .aria_label(title.clone())
      .border_2()
      .border_color(palette.line)
      .border_dashed()
      .flex()
      .flex_col()
      .gap(px(10.0))
      .line_height(relative(1.4))
      .min_w(px(0.0))
      .px(px(14.0))
      .py(px(12.0))
      .role(Role::Group)
      .test_support()
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap_x(px(14.0))
          .items_center()
          .child(said("starters-title", title, palette.strong, Role::Label))
          .children(toggle),
      );
    let frame = frame.when(is_open, |frame| {
      frame
        .child(said("starters-lead", lead, palette.muted, Role::Label))
        .children(note.map(|note| said("starters-note", note, palette.warn, Role::Label)))
        .children(rows)
        .child(div().flex().flex_wrap().gap(px(8.0)).children(all).child(own))
    });
    Some(div().px(px(20.0)).py(px(14.0)).child(frame))
  }

  fn add_next(&mut self, cx: &mut Context<Self>) {
    let shown = self.alerts.watcher.shown().as_ref().map(|shown| shown.watching.clone());
    let part = &mut self.alerts.rules.starters;
    part.task = None;
    let (Some(starter), Some(watching)) = (part.queue.pop_front(), shown) else {
      for starter in std::mem::take(&mut part.queue) {
        part.set(
          starter,
          Progress::Failed("Not added: Mako cannot reach the watcher.".into()),
        );
      }
      return;
    };
    part.set(starter, Progress::Now);
    let destinations = watching.setup.destinations.iter().map(Item::id).collect();
    let rule = starter.rule(&name_for(starter, &watching), destinations);
    let edit = Instruction::Edit(Edit::Rule(ItemEdit::Add(rule)));
    let mut change = self.monitor.change_watcher(edit);
    self.alerts.rules.starters.task = Some(cx.spawn(async move |this, cx| {
      while let Some(news) = change.next().await {
        let is_last = news != ChangeNews::NoAnswer;
        let is_open = this.update(cx, |this, cx| this.hear_starter(starter, &news, cx));
        if is_last || is_open.is_err() {
          return;
        }
      }
    }));
  }

  /// Adds these starters one after another. One that fails does not stop the rest.
  fn add_starters(&mut self, starters: &[Starter], cx: &mut Context<Self>) {
    let Some(shown) = self.alerts.watcher.shown().as_ref().map(|shown| shown.watching.clone()) else {
      return;
    };
    let part = &mut self.alerts.rules.starters;
    for starter in starters {
      let is_free = part
        .offers
        .iter()
        .any(|offer| offer.starter == *starter && offer.is_free());
      if is_free && !is_taken(*starter, &shown) {
        part.set(*starter, Progress::Waiting);
        part.queue.push_back(*starter);
      }
    }
    // The first rule would fold the box, and with it what becomes of the rest.
    part.is_unfolded = true;
    if part.task.is_none() {
      self.add_next(cx);
    }
    cx.notify();
  }

  fn hear_starter(&mut self, starter: Starter, news: &ChangeNews, cx: &mut Context<Self>) {
    let now = mako_model::now();
    let progress = match news {
      ChangeNews::MovedOn(_) | ChangeNews::Saved(_) | ChangeNews::SavedNotShown(_) => Progress::Added(now),
      ChangeNews::NoAnswer => Progress::NoAnswer,
      ChangeNews::Refused(EditRefusal::Check(error)) if error.field == Field::Starter => Progress::WasThere(now),
      news => Progress::Failed(failure(news)),
    };
    self.alerts.rules.starters.set(starter, progress);
    if *news != ChangeNews::NoAnswer {
      self.add_next(cx);
    }
    // The list has the rule now, and should show it with the answer.
    self.follow_agents(cx);
    cx.notify();
  }

  fn starter_row(
    &self,
    offer: &Offer,
    watching: &Watching,
    can_add: bool,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let (palette, starter) = (&self.palette, offer.starter);
    let key = key(starter);
    // One that was just added has its own name in the list by now.
    let name = if is_taken(starter, watching) {
      starter.name().to_owned()
    } else {
      name_for(starter, watching)
    };
    let (note, color) = match &offer.progress {
      None if name == starter.name() => (None, palette.muted),
      None => (
        Some(format!(
          "A rule of yours is named “{}”, so this one will be “{name}”.",
          starter.name()
        )),
        palette.muted,
      ),
      Some(Progress::Added(_)) => (Some("Added.".into()), palette.good),
      Some(Progress::Failed(why)) => (Some(why.clone()), palette.warn),
      Some(Progress::NoAnswer) => (
        Some(
          "The watcher did not answer. It may or may not have this rule. Mako asks once it reaches the watcher.".into(),
        ),
        palette.warn,
      ),
      Some(Progress::Now) => (Some("Adding…".into()), palette.muted),
      Some(Progress::Waiting) => (Some("Waits for the one before.".into()), palette.muted),
      Some(Progress::WasThere(_)) => (
        Some("It was there already: another Mako added it a moment ago.".into()),
        palette.muted,
      ),
    };
    let label = match &offer.progress {
      None => "Add",
      Some(Progress::Added(_) | Progress::WasThere(_)) => "Added",
      Some(Progress::Failed(_)) => "Try again",
      Some(Progress::NoAnswer | Progress::Now | Progress::Waiting) => "Adding…",
    };
    let can_add = can_add && offer.is_free();
    div()
      .border_color(palette.grid)
      .border_t_1()
      .flex()
      .flex_wrap()
      .gap_x(px(14.0))
      .gap_y(px(6.0))
      .items_center()
      .py(px(8.0))
      .child(
        div()
          .flex()
          .flex_auto()
          .flex_col()
          .gap(px(2.0))
          .w(palette.text_width(200.0))
          .min_w(px(0.0))
          .max_w_full()
          .child(said(
            SharedString::from(format!("starter-name-{key}")),
            name.clone(),
            palette.strong,
            Role::Label,
          ))
          .child(
            div()
              .text_color(palette.muted)
              .child(what(starter, self.settings.temperature())),
          )
          .children(note.map(|note| {
            said(
              SharedString::from(format!("starter-note-{key}")),
              note,
              color,
              Role::Status,
            )
          })),
      )
      .child(
        button(
          SharedString::from(format!("starter-add-{key}")),
          format!("{label}: the starter rule {name}"),
          palette,
        )
        .when(!can_add, |button| button.text_color(palette.muted))
        .when(can_add, |button| {
          button.on_click(cx.listener(move |this, _, _, cx| this.add_starters(&[starter], cx)))
        })
        .child(label)
        .test_support()
        .track_focus(&offer.focus)
        .a11y_disabled(!can_add),
      )
  }
}

/// One starter, and what became of it since the user pressed.
struct Offer {
  focus: FocusHandle,
  progress: Option<Progress>,
  starter: Starter,
}

impl Offer {
  /// Whether the user can take it now.
  const fn is_free(&self) -> bool {
    matches!(self.progress, None | Some(Progress::Failed(_)))
  }

  /// Whether it shows. One that is there stays for a moment, so that the user reads what became of it.
  fn shows(&self, watching: &Watching) -> bool {
    self.progress.is_some() || !is_taken(self.starter, watching)
  }
}

/// How the adding of a starter goes.
#[derive(Clone, Debug, PartialEq)]
enum Progress {
  /// It is there, since this time.
  Added(i64),
  Failed(String),
  /// It went out, and nobody knows yet whether the watcher has it.
  NoAnswer,
  Now,
  Waiting,
  /// Another Mako was first, as this one heard at this time.
  WasThere(i64),
}

/// What the box of the starters holds between two frames.
pub struct Starters {
  add_all: FocusHandle,
  is_unfolded: bool,
  offers: [Offer; 4],
  queue: VecDeque<Starter>,
  /// Hears what comes of the one that goes now.
  task: Option<Task<()>>,
}

impl Starters {
  pub fn new(cx: &App) -> Self {
    Self {
      add_all: cx.focus_handle().tab_index(0).tab_stop(true),
      is_unfolded: false,
      offers: Starter::ALL.map(|starter| Offer {
        focus: cx.focus_handle().tab_index(0).tab_stop(true),
        progress: None,
        starter,
      }),
      queue: VecDeque::new(),
      task: None,
    }
  }

  /// Takes away what the user has read by now, and returns whether there was anything.
  pub fn tidy(&mut self, now: i64) -> bool {
    let mut has_changed = false;
    for offer in &mut self.offers {
      if let Some(Progress::Added(at) | Progress::WasThere(at)) = offer.progress
        && is_saved_over(at, now)
      {
        offer.progress = None;
        has_changed = true;
      }
    }
    has_changed
  }

  /// Moves the focus on from a button that is gone, to the next starter or else to the title of the rules.
  fn move_on(&self, watching: &Watching, title: &FocusHandle, window: &mut Window, cx: &mut App) {
    let open = |offer: &&Offer| offer.is_free() && !is_taken(offer.starter, watching);
    let is_lost = |offer: &Offer| offer.focus.is_focused(window) && !offer.shows(watching);
    let is_all_lost = self.add_all.is_focused(window) && self.offers.iter().filter(open).count() < 2;
    // While they go, the focus stays where the user pressed.
    if self.task.is_none() && is_all_lost || self.offers.iter().any(is_lost) {
      let next = self.offers.iter().find(open);
      let next = next.or_else(|| self.offers.iter().find(|offer| offer.shows(watching)));
      window.focus(next.map_or(title, |offer| &offer.focus), cx);
    }
  }

  fn set(&mut self, starter: Starter, progress: Progress) {
    if let Some(offer) = self.offers.iter_mut().find(|offer| offer.starter == starter) {
      offer.progress = Some(progress);
    }
  }
}

/// Why the watcher did not add a starter, and what to do.
fn failure(news: &ChangeNews) -> String {
  match news {
    ChangeNews::CannotTell => {
      "The watcher no longer knows whether it added this. Try again: it never adds the same starter twice.".into()
    }
    ChangeNews::NotRunning => "Not added: the watcher does not run now.".into(),
    ChangeNews::NotSaved => "Not added: the watcher did not answer. Try again.".into(),
    ChangeNews::NotSent(_) => "Not added: Mako cannot reach the watcher.".into(),
    ChangeNews::Refused(EditRefusal::CannotWrite) => {
      "Not added: the watcher could not write its file. Make room on this computer.".into()
    }
    ChangeNews::Refused(EditRefusal::Check(error)) => match (error.field, error.problem) {
      (Field::Name, Problem::Taken) => {
        "Not added: another Mako took this name a moment ago. Look at the new name, and try again.".into()
      }
      (
        Field::List,
        Problem::Full {
          most,
        },
      ) => format!("Not added: the watcher holds {most} rules, which is the most. Remove one first."),
      _ => format!("Not added: the watcher refused it, since {error}."),
    },
    ChangeNews::Refused(EditRefusal::Gone {
      ..
    }) => "Not added: a destination went from the watcher a moment ago. Try again.".into(),
    ChangeNews::MovedOn(_)
    | ChangeNews::NoAnswer
    | ChangeNews::Refused(_)
    | ChangeNews::Saved(_)
    | ChangeNews::SavedNotShown(_) => "Not added: the watcher refused it.".into(),
  }
}

/// Whether a rule came from this starter, whatever its name is now.
fn is_taken(starter: Starter, watching: &Watching) -> bool {
  let mut rules = watching.setup.rules.iter().map(Item::value);
  rules.any(|rule| rule.starter() == Some(starter))
}

const fn key(starter: Starter) -> &'static str {
  match starter {
    Starter::AppTrouble => "app",
    Starter::CpuTemperature => "temperature",
    Starter::DiskFull => "disk",
    Starter::HostDown => "down",
  }
}

/// The name that a starter gets, which has a number when a rule of the user's own has it.
fn name_for(starter: Starter, watching: &Watching) -> String {
  let rules: Vec<_> = watching.setup.rules.iter().map(Item::value).map(Rule::name).collect();
  let taken: Vec<_> = rules.iter().map(|name| name.as_str()).collect();
  propose_names(&[starter.name().to_owned()], &taken).remove(0)
}

/// What a starter does.
fn what(starter: Starter, unit: Temperature) -> String {
  match starter {
    Starter::AppTrouble => "A TrueNAS app crashed or needs action.".into(),
    Starter::CpuTemperature => format!(
      "The CPU stays over {} for 5 minutes.",
      words::temperature(Starter::HOT, unit)
    ),
    Starter::DiskFull => "Any disk or pool is over 90% full.".into(),
    Starter::HostDown => "No reading from a host for 5 minutes.".into(),
  }
}
