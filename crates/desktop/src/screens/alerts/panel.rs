//! The panel that says how the watcher does.

use gpui_kit::{
  InteractiveElement, IntoElement, ParentElement, Rgba, Role, SharedString, StatefulInteractiveElement, Styled,
  TestSupportExt, div, prelude::FluentBuilder, px, relative,
};
use mako_config::Clock;
use mako_model::{Delivery, Unusable, Watching};
use mako_monitor::{Shown, Watcher, WatcherState};

use crate::{
  app::Mako,
  format,
  palette::Palette,
  widget::{panel, panel_header, panel_title},
};

/// How long nobody reached the watcher before that looks bad: longer than a restart of its host.
const LONG: i64 = 60 * 60 * 1000;
const NOTHING_RUNS: &str =
  "Nothing is watched and nothing is sent, and the outside address gets no calls. Stats go on.";
/// Said whenever the setup is on screen, since it is easy to forget.
const SLEEP: &str = "The watcher runs on this computer, also when Mako is closed. While this computer sleeps or is \
                     off, nothing is watched and no alert goes out.";

impl Mako {
  pub(super) fn watcher_panel(&self) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let words = Words::of(&self.alerts.watcher, mako_model::now(), self.settings.clock());
    let color = words.tone.color(palette);
    let state = |id: &'static str, text: &'static str, color: Rgba| {
      div()
        .id(id)
        .border_2()
        .border_color(color)
        .px(px(10.0))
        .py(px(2.0))
        .role(Role::Status)
        .text_color(color)
        .text_size(palette.text_size(18.0))
        .max_w_full()
        .child(text)
    };
    // It is read out as a whole, so that a change is heard once.
    let spoken = format!("{}. {}", words.badge, words.title);
    let badge = state("watcher-state", words.badge, color)
      .aria_label(spoken)
      .when(words.tone == Tone::Quiet, |badge| badge.border_dashed())
      .test_support();
    let side = words.side.map(|side| {
      state("watcher-side", side, palette.warn)
        .aria_label(side)
        .test_support()
    });
    let facts = facts(
      &self.alerts.watcher,
      self.settings.clock(),
      self.settings.waiting().destinations.len(),
    );
    let is_old = self.alerts.watcher.shown().as_ref().is_some_and(|shown| shown.is_old);
    let facts = (!facts.is_empty()).then(|| {
      div()
        .flex()
        .flex_col()
        .when(is_old, |facts| {
          facts
            .border_color(palette.line)
            .border_dashed()
            .border_l_4()
            .when(!palette.is_file, |facts| facts.opacity(0.6))
            .pl(px(12.0))
        })
        .children(facts.into_iter().map(|(name, value)| {
          div()
            .id(SharedString::from(format!("watcher-fact-{name}")))
            .aria_label(format!("{name}: {value}"))
            .border_b_1()
            .border_color(palette.grid)
            .flex()
            .flex_wrap()
            .gap_x(px(12.0))
            .py(px(6.0))
            .child(
              div()
                .text_color(palette.muted)
                .min_w(palette.text_width(150.0))
                .max_w_full()
                .child(name),
            )
            .child(
              div()
                .flex_auto()
                .w(palette.text_width(200.0))
                .min_w(px(0.0))
                .max_w_full()
                .child(value),
            )
            .test_support()
        }))
    });
    panel(palette)
      .child(
        panel_header(palette)
          .child(
            panel_title(None, "Watcher", palette)
              .id("watcher-title")
              .aria_label("Watcher")
              .focus_visible(Styled::underline)
              .role(Role::Heading)
              .test_support()
              .track_focus(&self.alerts.watcher_title),
          )
          .child(badge)
          .children(side),
      )
      .child(
        div()
          .flex()
          .flex_col()
          .gap(px(10.0))
          .line_height(relative(1.4))
          .px(px(20.0))
          .py(px(16.0))
          .child(
            div()
              .text_color(palette.strong)
              .text_size(palette.text_size(22.0))
              .child(words.title),
          )
          .children(words.body.into_iter().enumerate().map(|(at, line)| {
            div()
              .id(SharedString::from(format!("watcher-line-{at}")))
              .aria_label(line.clone())
              .child(line)
              .test_support()
          }))
          .children(facts),
      )
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tone {
  Bad,
  Good,
  Quiet,
  Warning,
}

impl Tone {
  const fn color(self, palette: &Palette) -> Rgba {
    match self {
      Self::Bad => palette.bad,
      Self::Good => palette.good,
      Self::Quiet => palette.muted,
      Self::Warning => palette.warn,
    }
  }
}

/// What the panel says: what is so, what works, what does not and what to do.
#[derive(Debug)]
struct Words {
  badge: &'static str,
  body: Vec<String>,
  /// What else is wrong.
  side: Option<&'static str>,
  title: String,
  tone: Tone,
}

impl Words {
  fn new(badge: &'static str, tone: Tone, title: String, body: &[&str]) -> Self {
    Self {
      badge,
      body: body.iter().map(ToString::to_string).collect(),
      side: None,
      title,
      tone,
    }
  }

  fn no_answer(since: Option<i64>, shown: Option<&Shown>, now: i64, clock: &Clock) -> Self {
    let title = since.map_or_else(
      || "Mako cannot start the watcher".to_owned(),
      |since| {
        format!(
          "The watcher has not answered since {}",
          format::moment(since, now, clock)
        )
      },
    );
    let tone = if since.is_some_and(|since| now - since < LONG) {
      Tone::Warning
    } else {
      Tone::Bad
    };
    let mut words = Self::new(
      "No answer",
      tone,
      title,
      &["Mako keeps trying to reach it, and starts it again when none runs. Until then nothing may be watched."],
    );
    if let Some(shown) = shown {
      let at = format::moment(shown.at, now, clock);
      words
        .body
        .push(format!("Below is what Mako knew at {at}. It may be out of date."));
    }
    words
  }

  fn of(watcher: &Watcher, now: i64, clock: &Clock) -> Self {
    match watcher.state() {
      WatcherState::CannotRead(reason) => {
        let title = "The watcher cannot read its setup".to_owned();
        let cannot_read = |body: &[&str]| Self::new("Cannot read its file", Tone::Bad, title.clone(), body);
        match reason {
          Unusable::Damaged => cannot_read(&[
            &format!("The file is damaged. {NOTHING_RUNS}"),
            "Put the file aside and open Mako again. The watcher then starts with an empty setup. The log of the \
             watcher names the file.",
          ]),
          Unusable::Newer => cannot_read(&[
            &format!("A newer version of Mako wrote the file. {NOTHING_RUNS} The file stays as it is."),
            "Update Mako.",
          ]),
          Unusable::Unreadable => cannot_read(&[
            &format!("Mako may not read the file. {NOTHING_RUNS}"),
            "Fix the rights of the file. The log of the watcher names it.",
          ]),
        }
      }
      WatcherState::Connecting => Self::new(
        "Connecting",
        Tone::Quiet,
        "Starting the watcher…".into(),
        &["This takes a moment."],
      ),
      WatcherState::MakoTooOld => Self::new(
        "Mako too old",
        Tone::Warning,
        "A newer Mako runs the watcher".into(),
        &["This Mako cannot read its setup. The watcher still watches and sends. Update Mako."],
      ),
      WatcherState::NoAnswer {
        since,
      } => Self::no_answer(*since, watcher.shown().as_ref(), now, clock),
      WatcherState::Stopped => Self::new(
        "Stopped",
        Tone::Bad,
        "The watcher stopped by a fault".into(),
        &[
          "Stats go on. Nothing is watched and nothing is sent.",
          "Mako starts it again each time that Mako opens. Its log may say what went wrong.",
        ],
      ),
      WatcherState::Watching => Self::watching(watcher.shown().as_ref()),
    }
  }

  fn watching(shown: Option<&Shown>) -> Self {
    let watching = shown.map(|shown| &shown.watching);
    if watching.is_some_and(|watching| !watching.can_write) {
      return Self {
        side: Some("! cannot save"),
        ..Self::new(
          "Watching",
          Tone::Good,
          "The watcher is watching, but cannot save".into(),
          &[
            "The watcher cannot write its file. Watching and sending go on. No change to the setup can be saved. After \
             a restart it may send a message twice or leave an alert open.",
            "The disk may be full, or Mako may not write there. This warning goes away after the next save that works.",
            SLEEP,
          ],
        )
      };
    }
    let is_new = watching.is_some_and(|watching| watching.setup.rules.is_empty());
    if is_new {
      return Self::new(
        "Watching",
        Tone::Good,
        "The watcher is ready and has no rules yet".into(),
        &[
          "Add a destination, so alerts have a place to go. Then add the four starter rules, or write your own. A \
           rule watches the hosts of Mako that you pick.",
          SLEEP,
        ],
      );
    }
    Self::new("Watching", Tone::Good, "The watcher is watching".into(), &[SLEEP])
  }
}

fn destinations(watching: &Watching) -> String {
  let count = watching.setup.destinations.len();
  let fails = |delivery| matches!(delivery, Delivery::Fails | Delivery::Gone | Delivery::Refused);
  let failing = watching.destinations.iter().filter(|health| fails(health.delivery));
  match (count, failing.count()) {
    (0, _) => "None yet".into(),
    (count, 0) => count.to_string(),
    (count, failing) => format!(
      "{count}, of which {failing} {} now",
      if failing == 1 { "fails" } else { "fail" }
    ),
  }
}

/// What the watcher does, as a name and a value on each line. It is empty without a setup.
fn facts(watcher: &Watcher, clock: &Clock, missing: usize) -> Vec<(&'static str, String)> {
  let Some(shown) = watcher.shown() else {
    return Vec::new();
  };
  let watching = &shown.watching;
  vec![
    ("Last contact", format::moment(shown.at, mako_model::now(), clock)),
    ("Hosts", hosts(watching)),
    ("Rules", rules(watching)),
    (
      "Destinations",
      match missing {
        0 => destinations(watching),
        1 => format!("{}. 1 is not complete", destinations(watching)),
        n => format!("{}. {n} are not complete", destinations(watching)),
      },
    ),
    ("Outside address", outside(watching, clock)),
  ]
}

fn hosts(watching: &Watching) -> String {
  let count = watching.covered().count();
  // The watcher gives the health of the hosts that it reads alone.
  let reached = watching
    .hosts
    .iter()
    .filter(|host| host.health.contact == mako_model::Contact::Connected);
  match count {
    0 => "None that a rule covers".into(),
    count => format!("{count} watched, {} reached now", reached.count()),
  }
}

fn outside(watching: &Watching, clock: &Clock) -> String {
  if watching.setup.outside.is_none() {
    return "Not set".into();
  }
  let time = |at| format::moment(at, watching.now, clock);
  match (watching.pings.last, watching.pings.failing_since) {
    (_, Some(since)) => format!("Does not answer since {}", time(since)),
    (Some(ping), None) => format!("Answers, last call at {}", time(ping.at)),
    (None, None) => "Not called yet".into(),
  }
}

fn rules(watching: &Watching) -> String {
  let rules = &watching.setup.rules;
  let silent = rules.iter().filter(|rule| watching.sends_nothing(rule.value()));
  match (rules.len(), silent.count()) {
    (0, _) => "None yet".into(),
    (count, 0) => count.to_string(),
    (count, silent) => format!(
      "{count}, of which {silent} {} nothing",
      if silent == 1 { "sends" } else { "send" }
    ),
  }
}
