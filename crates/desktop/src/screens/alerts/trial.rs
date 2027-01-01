//! The test of a destination: its button, the test while it runs, and what came of it.

use std::collections::HashMap;

use gpui_kit::{
  App, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, Task, TestSupportExt, Window, base::A11yDisabledExt, div, prelude::FluentBuilder,
  px, relative,
};
use mako_config::Clock;
use mako_model::{
  Delivery, DestinationHealth, Item, ItemId, ShownDestination, ShownService, TestAnswer, TestResult, Watching,
};
use mako_monitor::{Shown, TestNews};

use super::{
  destinations::{Tone, reason},
  said, words,
};
use crate::{
  app::Mako,
  format,
  ui::{self, button, marked},
};

/// How long after a test the next one to the same destination waits, in milliseconds.
const PAUSE: i64 = 5_000;

impl Mako {
  /// What shows of the test of a destination, and the button that sends one.
  pub(super) fn trial_part(
    &self,
    item: &Item<ShownDestination>,
    shown: &Shown,
    can_test: bool,
    cx: &Context<Self>,
  ) -> (impl IntoElement + use<>, impl IntoElement + use<>) {
    let (palette, watching, id) = (&self.palette, &*shown.watching, item.id());
    let number = String::from(id);
    let name = item.value().name().clone();
    let trial = self.alerts.destinations.trials.trials.get(&id);
    let health = health(watching, id);
    let seen = health
      .and_then(|health| health.test)
      .filter(|test| trial.is_some_and(|trial| test.started >= trial.from));
    let is_running = trial.is_some_and(|trial| trial.task.is_some()) || seen.is_some_and(|test| test.result.is_none());
    let is_paused = trial.is_some_and(|trial| trial.pause_ends.is_some());
    let no_test =
      health.and_then(|health| no_test(item.value().service(), health, watching.now, self.settings.clock()));
    let clock = self.settings.clock();
    let result = if is_running {
      None
    } else {
      let own = trial.and_then(|trial| trial.own.as_ref());
      let own = own.filter(|(_, at)| seen.is_none_or(|test| test.started <= *at));
      let at = trial.and_then(|trial| trial.ended).unwrap_or(watching.now);
      match (own, seen.and_then(|test| test.result)) {
        (Some((news, at)), _) => Some(own_words(news, *at, item, health, trial, clock)),
        (None, Some(result)) => Some(result_words(result, false, at, item, health, false, clock)),
        (None, None) => None,
      }
    };
    let is_shared = !is_running && seen.is_some_and(|test| test.is_shared && test.result.is_some());
    let label = if is_running {
      "Sending…"
    } else if is_paused {
      "Wait 5 seconds"
    } else {
      "Send a test"
    };
    let is_off = !can_test || is_running || is_paused || no_test.is_some();
    let is_fresh = health.is_some_and(|health| health.delivery == Delivery::NeverUsed) && result.is_none();
    let send = button(
      SharedString::from(format!("destination-test-{number}")),
      format!("{label}: {name}"),
      palette,
    )
    .when(is_fresh && !is_off, |button| marked(button, palette))
    .when(is_off, |button| ui::off(button, palette))
    .when(!is_off, |button| {
      button.on_click(cx.listener(move |this, _, _, cx| this.send_test(id, cx)))
    })
    .child(label)
    .test_support()
    .when_some(trial, |button, trial| button.track_focus(&trial.button))
    .a11y_disabled(is_off);
    let running = is_running.then(|| {
      div()
        .border_1()
        .border_color(palette.grid)
        .border_dashed()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .line_height(relative(1.4))
        .px(px(10.0))
        .py(px(8.0))
        .child(said(
          SharedString::from(format!("destination-testing-{number}")),
          format!("{name}: Sending a test from the watcher… up to 25 seconds"),
          palette.text,
          Role::Status,
        ))
        .child(
          div()
            .text_color(palette.muted)
            .child("It holds the state “test”, the time, and the name and version of Mako."),
        )
    });
    let result = result.map(|mut words| {
      if is_shared {
        words
          .lines
          .push("Another Mako sent a test at the same moment. One test went out, and this is its result.".into());
      }
      let color = words.tone.color(palette);
      let spoken = format!("{name}: {}. {}", words.title, words.lines.join(" "));
      div()
        .id(SharedString::from(format!("destination-result-{number}")))
        .aria_label(spoken)
        .border_2()
        .border_color(color)
        .flex()
        .flex_col()
        .focus_visible(|style| style.underline())
        .gap(px(4.0))
        .line_height(relative(1.4))
        .px(px(10.0))
        .py(px(8.0))
        .role(Role::Status)
        .child(div().text_color(color).child(words.title))
        .children(
          words
            .lines
            .into_iter()
            .map(|line| div().text_color(palette.muted).child(line)),
        )
        .test_support()
        .when_some(trial, |result, trial| result.track_focus(&trial.result))
    });
    let no_test = no_test.map(|text| {
      said(
        SharedString::from(format!("destination-no-test-{number}")),
        text,
        palette.muted,
        Role::Label,
      )
    });
    let boxes = div()
      .flex()
      .flex_col()
      .gap(px(8.0))
      .children(running)
      .children(result)
      .children(no_test);
    (boxes, send)
  }

  fn hear_test(&mut self, id: ItemId, news: TestNews, window: &mut Window, cx: &mut Context<Self>) {
    // The destination went meanwhile, so the result belongs nowhere.
    let Some(trial) = self.alerts.destinations.trials.trials.get_mut(&id) else {
      return;
    };
    let now = mako_model::now();
    trial.task = None;
    trial.own = Some((news, now));
    trial.ended = Some(now);
    trial.pause_ends = Some(now + PAUSE);
    window.focus(&trial.result, cx);
    self.follow_agents(cx);
    cx.notify();
  }

  fn send_test(&mut self, id: ItemId, cx: &mut Context<Self>) {
    let is_failing = self
      .alerts
      .watcher
      .shown()
      .as_ref()
      .is_some_and(|shown| shown.watching.is_failing(id));
    let Some(trial) = self.alerts.destinations.trials.trials.get_mut(&id) else {
      return;
    };
    if trial.task.is_some() {
      return;
    }
    let test = self.monitor.send_test(id);
    trial.own = None;
    trial.ended = None;
    trial.from = mako_model::now();
    trial.was_failing = is_failing;
    trial.task = Some(cx.spawn(async move |this, cx| {
      let news = test.await;
      let _ = this.update_in(cx, |this, window, cx| this.hear_test(id, news, window, cx));
    }));
    cx.notify();
  }
}

/// What the box under a destination says of its test.
#[derive(Debug, PartialEq)]
struct Said {
  lines: Vec<String>,
  title: String,
  tone: Tone,
}

impl Said {
  fn new(tone: Tone, title: impl Into<String>, lines: &[&str]) -> Self {
    Self {
      lines: lines
        .iter()
        .filter(|line| !line.is_empty())
        .map(|line| (*line).to_owned())
        .collect(),
      title: title.into(),
      tone,
    }
  }
}

/// The test of one destination.
struct Trial {
  button: FocusHandle,
  /// When this Mako saw the last test end.
  ended: Option<i64>,
  /// The page shows no test that started before this.
  from: i64,
  /// What this Mako heard of its own test, and when.
  own: Option<(TestNews, i64)>,
  pause_ends: Option<i64>,
  result: FocusHandle,
  /// Hears the answer while the test runs.
  task: Option<Task<()>>,
  /// The version of the destination, since a change to it ends what shows of its test.
  version: u64,
  /// Whether the destination failed when this Mako sent its test.
  was_failing: bool,
}

impl Trial {
  fn new(item: &Item<ShownDestination>, from: i64, cx: &App) -> Self {
    Self {
      button: cx.focus_handle().tab_index(0).tab_stop(true),
      ended: None,
      from,
      own: None,
      pause_ends: None,
      result: cx.focus_handle().tab_index(0).tab_stop(true),
      task: None,
      version: item.version(),
      was_failing: false,
    }
  }
}

/// The tests of each destination, as this Mako sees them.
pub struct Trials {
  /// Since when the page shows tests. It moves on when the user leaves Alerts.
  from: i64,
  trials: HashMap<ItemId, Trial>,
}

impl Trials {
  pub fn new() -> Self {
    Self {
      from: mako_model::now(),
      trials: HashMap::new(),
    }
  }

  /// Takes in a new report, and forgets the tests of each destination that went or changed.
  pub fn follow(&mut self, new: Option<&Shown>, now: i64, cx: &App) {
    let Some(shown) = new else {
      return;
    };
    let watching = &*shown.watching;
    let items = &watching.setup.destinations;
    self.trials.retain(|id, _| items.iter().any(|item| item.id() == *id));
    for item in items {
      let trial = self
        .trials
        .entry(item.id())
        .or_insert_with(|| Trial::new(item, self.from, cx));
      if trial.version != item.version() {
        *trial = Trial::new(item, now, cx);
      }
      let seen = health(watching, item.id()).and_then(|health| health.test);
      match seen.filter(|test| test.started >= trial.from) {
        Some(test) if test.result.is_none() => trial.ended = None,
        Some(_) if trial.ended.is_none() => {
          trial.ended = Some(now);
          trial.pause_ends = Some(now + PAUSE);
        }
        _ => {}
      }
    }
  }

  /// Forgets each result, as the user leaves Alerts.
  pub fn leave(&mut self) {
    let now = mako_model::now();
    self.from = now;
    for trial in self.trials.values_mut() {
      trial.from = now;
      trial.own = None;
    }
  }

  /// Ends the pause after a test, and returns whether one ended.
  pub fn tidy(&mut self, now: i64) -> bool {
    let mut has_changed = false;
    for trial in self.trials.values_mut() {
      if trial.pause_ends.is_some_and(|at| at <= now) {
        trial.pause_ends = None;
        has_changed = true;
      }
    }
    has_changed
  }
}

const fn gone(service: &ShownService) -> &'static str {
  match service {
    ShownService::Discord {
      ..
    } => "the webhook is gone",
    _ => "the address is gone",
  }
}

fn health(watching: &Watching, id: ItemId) -> Option<&DestinationHealth> {
  watching.destinations.iter().find(|health| health.destination == id)
}

/// Where the user finds the test at the service.
const fn look_for(service: &ShownService) -> &'static str {
  match service {
    ShownService::Discord {
      ..
    } => "In Discord, look in the channel of this webhook for a message that starts with “Mako test”.",
    ShownService::PagerDuty {
      ..
    } => {
      "In PagerDuty, look at the incidents of this service for one named “Mako test”. It closes by itself right away."
    }
    ShownService::Sentry {
      ..
    } => {
      "In Sentry, look at the issues of the project for one named “Mako test”. Mako cannot close it: resolve it there."
    }
    ShownService::Webhook {
      ..
    } => "On your server, look for one POST whose JSON has \"state\": \"test\".",
  }
}

/// Why no test can go out now, if none can.
fn no_test(service: &ShownService, health: &DestinationHealth, now: i64, clock: &Clock) -> Option<String> {
  match health.delivery {
    Delivery::Gone => Some(format!("No test: {}.", gone(service))),
    Delivery::ToldToWait => Some(match health.next_try {
      Some(at) => format!(
        "No test now: {} said to wait until {}.",
        words::service(service),
        format::moment(at, now, clock)
      ),
      None => format!("No test now: {} said to wait.", words::service(service)),
    }),
    _ => None,
  }
}

/// What this Mako heard of its own test, in words.
fn own_words(
  news: &TestNews,
  at: i64,
  item: &Item<ShownDestination>,
  health: Option<&DestinationHealth>,
  trial: Option<&Trial>,
  clock: &Clock,
) -> Said {
  match news {
    TestNews::Answer(TestAnswer::Tested {
      may_stay_open,
      result,
    }) => {
      let was_failing = trial.is_some_and(|trial| trial.was_failing);
      result_words(*result, *may_stay_open, at, item, health, was_failing, clock)
    }
    TestNews::Answer(TestAnswer::NoDestination) => Said::new(
      Tone::Warning,
      "No test: the watcher no longer has this destination",
      &[],
    ),
    TestNews::Answer(TestAnswer::NotRunning) | TestNews::NotSent(_) => Said::new(
      Tone::Warning,
      "No test: Mako cannot reach the watcher",
      &["Nothing went out. The top of this page says how the watcher does."],
    ),
    TestNews::NoAnswer => Said::new(
      Tone::Warning,
      "No answer from the watcher",
      &[
        "Mako does not know whether the test went out. The answer should come within 25 seconds. Try again in a moment.",
      ],
    ),
  }
}

/// What came of a test, in words.
fn result_words(
  result: TestResult,
  may_stay_open: bool,
  at: i64,
  item: &Item<ShownDestination>,
  health: Option<&DestinationHealth>,
  was_failing: bool,
  clock: &Clock,
) -> Said {
  let service = item.value().service();
  let time = format::moment(at, mako_model::now(), clock);
  let open = "The watcher cannot write its file, so if it stops now, nobody closes the test.";
  let open = if may_stay_open { open } else { "" };
  match result {
    TestResult::Arrived(_) => {
      let is_pager = matches!(service, ShownService::PagerDuty { .. });
      let is_open = health.is_some_and(|health| health.may_have_open_test);
      let again = if was_failing { ". It works again" } else { "" };
      if is_pager && is_open {
        return Said::new(
          Tone::Warning,
          format!("Accepted at {time}. The test may still be open"),
          &[
            "PagerDuty took the test, but not yet its end. The watcher goes on trying to close it.",
            open,
          ],
        );
      }
      let (title, meaning) = if is_pager {
        (
          format!("Accepted at {time}{again}"),
          "Accepted means that PagerDuty took it. What happens then depends on your settings there, which can hold \
           back or group an incident. Mako cannot see whether a phone rang.",
        )
      } else {
        (
          format!("Arrived at {time}{again}"),
          "Arrived means that the service took it. Mako cannot see whether anybody saw it.",
        )
      };
      Said::new(Tone::Good, title, &[meaning, look_for(service), open])
    }
    TestResult::Failed(failure) => Said::new(
      Tone::Warning,
      format!("The test did not arrive: {}", reason(failure)),
      &["What the service wrote back does not show, since it can hold a secret."],
    ),
    TestResult::Gone => Said::new(
      Tone::Bad,
      format!("The test did not arrive: {}", gone(service)),
      &["Edit it and give it a new address."],
    ),
    TestResult::ToldToWait(until) => Said::new(
      Tone::Warning,
      format!(
        "No test now: {} said to wait until {}",
        words::service(service),
        format::moment(until, mako_model::now(), clock)
      ),
      &["Nothing went out. Try again after that time."],
    ),
  }
}
