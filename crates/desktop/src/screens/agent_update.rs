//! What Mako says about the update of an agent, in the same words on every screen.

use std::collections::HashSet;

use gpui_kit::{
  Context, Div, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement, Rgba, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, base::A11yDisabledExt, div, prelude::FluentBuilder, px, relative,
};
use mako_model::UpdateOrders;
use mako_monitor::{AgentUpdate, HostState, Status};
use mako_sources::Error;

use super::kept_back::{keeps_back, why_no_order};
use crate::{
  app::Mako,
  format,
  palette::Palette,
  ui::{
    self, TextRole, button,
    icon::{MEDIUM, UPDATE, icon},
    link_button, marked,
    row::{hint, row},
    section::boxed,
  },
};

/// About three lines under the name of a host.
const REASON_LENGTH: usize = 150;

impl Mako {
  /// The button of a notice. It keeps its place while the words on it change, so the keyboard stays on it.
  pub(crate) fn agent_button(
    &self,
    place: &'static str,
    name: &str,
    press: Press,
    focus: Option<&FocusHandle>,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let (label, spoken) = match press {
      Press::Again => ("Try again", format!("Try the agent update on {name} again")),
      Press::Ask => ("Ask for approval", format!("Ask for approval, {name}")),
      Press::Busy => ("Updating…", format!("Updating the agent on {name}")),
      Press::Update => {
        let newest = self.updates.newest().unwrap_or_default();
        ("Update", format!("Update the agent on {name} to {newest}"))
      }
    };
    button(SharedString::from(format!("{place}: update {name}")), spoken, palette)
      .map(|button| marked(button, palette))
      .when_some(focus, |button, focus| button.track_focus(focus))
      .when(press == Press::Busy, |button| ui::off(button, palette))
      .when(press != Press::Busy, |button| {
        let name = name.to_owned();
        button.on_click(cx.listener(move |this, _, window, cx| match press {
          Press::Ask => this.ask_approval(&name, false, window, cx),
          _ => this.order_update(&name, cx),
        }))
      })
      .child(label)
      .a11y_disabled(press == Press::Busy)
      .test_support()
  }

  /// The mark that a row of Overview shows after the name of a host. The words are there when the row is selected.
  pub(crate) fn agent_mark(&self, name: &str, notice: &Notice, is_selected: bool) -> Option<impl IntoElement + use<>> {
    let color = notice.tone.color(&self.palette);
    let sign = match notice.tone {
      Tone::Bad => "!",
      Tone::Busy => "…",
      Tone::New | Tone::Quiet | Tone::Refused => "",
    };
    let words = SharedString::from(notice.spoken());
    let text = if is_selected {
      notice.short.clone()
    } else {
      sign.to_owned()
    };
    notice.tone.has_mark().then(|| {
      div()
        .id(SharedString::from(format!("mark-{name}")))
        .aria_label(text.clone())
        .flex()
        .flex_none()
        .font_weight(FontWeight::NORMAL)
        .gap(ui::gap::TIGHT)
        .items_center()
        .text_color(color)
        .tooltip(ui::tooltip(words, &self.palette))
        .child(icon(&UPDATE, MEDIUM, color))
        .when(!text.is_empty(), |mark| mark.child(text))
        .test_support()
    })
  }

  /// What to say about the agent of a host, or nothing when that is current, away or not there.
  pub(crate) fn agent_notice(&self, host: &HostState) -> Option<Notice> {
    if is_refused(host) {
      return Some(Notice::new(
        Tone::Refused,
        "too old",
        "This agent is too old for this Mako",
        "Run mako-agent update on the host, then restart it.",
      ));
    }
    let agent = host.agent().as_ref()?;
    let newest = self.updates.newest();
    let version = agent.version();
    let is_behind = self.updates.is_behind(version);
    let notice = match agent.update() {
      AgentUpdate::Failed(reason) => Notice::new(
        Tone::Bad,
        "update failed",
        "Agent update failed",
        format!("Version {version} still runs. The log of the agent on the host says more."),
      )
      .with_press(Press::Again)
      .with_reason(reason),
      AgentUpdate::Installing => {
        Notice::new(Tone::Busy, "updating…", "The agent is installing the update…", "").with_press(Press::Busy)
      }
      AgentUpdate::Newest if is_behind || newest.is_none() => {
        let body = match newest {
          Some(newest) => {
            format!("Mako sees {newest}, but the agent’s own check found no newer release. Try again in a while.")
          }
          None => "The agent’s own check found no newer release. Try again in a while.".to_owned(),
        };
        Notice::new(
          Tone::New,
          newest.unwrap_or("nothing newer"),
          "The agent found nothing newer",
          body,
        )
        .with_press(Press::Again)
      }
      AgentUpdate::NoAnswer => {
        let notice = Notice::new(
          Tone::Bad,
          "no answer",
          "No answer about the update",
          "The connection broke, or the agent did not confirm. It may still have taken the order. Mako shows the \
           result if it did.",
        );
        // An order needs a connection.
        if host.is_online() {
          notice.with_press(Press::Again)
        } else {
          notice
        }
      }
      AgentUpdate::NotBack => {
        let since = self.last_seen(host).map(|at| format!(" at {at}")).unwrap_or_default();
        Notice::new(
          Tone::Bad,
          "not back",
          "The agent has not come back",
          format!("It stopped to restart{since} and has not answered since. Check the host."),
        )
      }
      AgentUpdate::NotSent => Notice::new(
        Tone::Bad,
        "not sent",
        "Mako did not send the order to update",
        "The approval ended before it went out.",
      )
      .with_press(Press::Again),
      AgentUpdate::Restarting => {
        Notice::new(Tone::Busy, "restarting…", "The agent is restarting…", "").with_press(Press::Busy)
      }
      AgentUpdate::Sent => {
        Notice::new(Tone::Busy, "updating…", "Asking the agent to update…", "").with_press(Press::Busy)
      }
      AgentUpdate::Newest | AgentUpdate::None => self.idle_notice(host, newest.filter(|_| is_behind))?,
    };
    Some(self.needs_approval(host, notice))
  }

  /// The strip on the page of a host, with the words and the button.
  pub(crate) fn agent_strip(&self, name: &str, notice: &Notice, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let edge = match notice.tone {
      Tone::Bad => palette.warn,
      Tone::New => palette.accent,
      Tone::Busy | Tone::Quiet | Tone::Refused => palette.line,
    };
    let focus = &self.host_screen.update_focus;
    let words = self.agent_words("host", name, notice, cx);
    let press = notice.press;
    let button = press.map(|press| self.agent_button("host", name, press, Some(focus), cx));
    boxed(edge, palette)
      .p_0()
      .child(row(words, div().children(button), palette))
  }

  /// The words of a notice, with the mark before them.
  pub(crate) fn agent_words(
    &self,
    place: &'static str,
    name: &str,
    notice: &Notice,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let color = notice.tone.color(palette);
    let is_long = notice
      .reason
      .as_ref()
      .is_some_and(|reason| reason.chars().count() > REASON_LENGTH);
    let is_open = self.open_reasons.contains(name);
    div()
      .id(SharedString::from(format!("{place}: agent {name}")))
      .flex()
      .flex_col()
      .gap(ui::gap::TIGHT)
      .items_start()
      .line_height(relative(1.4))
      .min_w(px(0.0))
      .aria_label(notice.spoken())
      .role(Role::Status)
      .text_hint()
      .child(
        div()
          .flex()
          .gap(ui::gap::WORD)
          .items_center()
          .max_w_full()
          .text_color(color)
          .when(notice.tone.has_mark(), |title| {
            title.child(icon(&UPDATE, MEDIUM, color))
          })
          .child(div().min_w(px(0.0)).child(ui::signs(notice.title.clone()))),
      )
      .children(notice.reason.clone().map(|reason| {
        div()
          .text_color(palette.text)
          .w_full()
          .when(is_long && !is_open, |line| line.line_clamp(3).text_ellipsis())
          .child(reason)
      }))
      .when(is_long, |words| {
        let label = if is_open { "Show less" } else { "Show all of it" };
        let id = SharedString::from(format!("{place}: reason {name}"));
        let owner = name.to_owned();
        words.child(
          link_button(id, format!("{label}, {name}"), palette)
            .aria_expanded(is_open)
            .on_click(cx.listener(move |this, _, _, cx| {
              if !this.open_reasons.remove(&owner) {
                this.open_reasons.insert(owner.clone());
              }
              cx.notify();
            }))
            .underline()
            .child(label)
            .test_support(),
        )
      })
      .when(!notice.body.is_empty(), |words| {
        words.child(hint(notice.body.clone(), palette).w_full())
      })
      .test_support()
  }

  /// When Mako last heard from a host, as the screens write it.
  pub(crate) fn last_seen(&self, host: &HostState) -> Option<String> {
    let at = host.last_seen()?;
    Some(format::moment(at, self.captured_at, self.settings.clock()))
  }

  /// Sends the order to update to the agent of a host. The screens show how that goes, also while Mako is paused.
  pub(crate) fn order_update(&mut self, name: &str, cx: &mut Context<Self>) {
    if let Err(why) = self.monitor.update_agent(name) {
      log::info!("{name}: no order to update went out: {why}");
    }
    self.follow_agents(cx);
    cx.notify();
  }

  /// What to say while no update runs. `newest` is there when the agent is behind it.
  fn idle_notice(&self, host: &HostState, newest: Option<&str>) -> Option<Notice> {
    let agent = host.agent().as_ref().filter(|_| host.is_online())?;
    let own_error = host
      .snapshot()
      .as_ref()
      .and_then(|snapshot| snapshot.update_error().as_ref());
    let title = |newest: &str| format!("Agent update: {} → {newest}", agent.version());
    match (agent.orders(), newest) {
      (None, _) if own_error.is_some() => Some(
        Notice::new(
          Tone::Bad,
          "own update failed",
          "This agent’s own update failed",
          "It will try again within an hour. It takes no update order from Mako.",
        )
        .with_reason(own_error.map_or("", String::as_str)),
      ),
      (Some(UpdateOrders::Off), newest) => {
        let body =
          newest.map(|newest| format!("Version {newest} is out. Run mako-agent update on the host to install it."));
        Some(Notice::new(
          Tone::Quiet,
          "updates off",
          "Updates are off on this host",
          body.unwrap_or_default(),
        ))
      }
      (None, Some(newest)) => Some(Notice::new(
        Tone::New,
        newest,
        title(newest),
        "This agent takes no update order from Mako. Run mako-agent update on the host. If it has not updated within \
         a day, restart it.",
      )),
      (Some(UpdateOrders::Impossible), Some(newest)) => Some(Notice::new(
        Tone::New,
        newest,
        title(newest),
        "This agent cannot install updates, because its build has no update key. Update it on the host.",
      )),
      (Some(UpdateOrders::Accepted), Some(newest)) => {
        Some(Notice::new(Tone::New, newest, title(newest), "").with_press(Press::Update))
      }
      (None | Some(UpdateOrders::Accepted | UpdateOrders::Impossible), None) => None,
    }
  }

  /// Offers the approval in place of an order that the agent would not take from this Mako.
  fn needs_approval(&self, host: &HostState, notice: Notice) -> Notice {
    if !keeps_back(host) || !matches!(notice.press, Some(Press::Again | Press::Update)) {
      return notice;
    }
    let can_ask = self.offers_approval(host);
    let how = if can_ask {
      "Ask for approval, or run mako-agent update on the host."
    } else {
      "Run mako-agent update on the host."
    };
    let body = format!("{} {} {how}", notice.body, why_no_order(host));
    Notice {
      body: body.trim_start().to_owned(),
      press: can_ask.then_some(Press::Ask),
      ..notice
    }
  }
}

/// What there is to say about the agent of one host.
#[derive(Debug)]
pub struct Notice {
  pub body: String,
  pub press: Option<Press>,
  /// In the words of the agent.
  pub reason: Option<String>,
  /// A word or two for a row that has no space for more.
  pub short: String,
  pub title: String,
  pub tone: Tone,
}

impl Notice {
  fn new(tone: Tone, short: &str, title: impl Into<String>, body: impl Into<String>) -> Self {
    Self {
      body: body.into(),
      press: None,
      reason: None,
      short: short.to_owned(),
      title: title.into(),
      tone,
    }
  }

  /// All of it in one line, for screen readers and tooltips.
  pub fn spoken(&self) -> String {
    let parts = [Some(&self.title), self.reason.as_ref(), Some(&self.body)];
    let mut spoken = String::new();
    for part in parts.into_iter().flatten().filter(|part| !part.is_empty()) {
      if !spoken.is_empty() {
        spoken.push_str(if spoken.ends_with(['.', '…']) { " " } else { ". " });
      }
      spoken.push_str(part);
    }
    spoken
  }

  fn with_press(self, press: Press) -> Self {
    Self {
      press: Some(press),
      ..self
    }
  }

  fn with_reason(self, reason: &str) -> Self {
    Self {
      reason: Some(reason.to_owned()).filter(|reason| !reason.is_empty()),
      ..self
    }
  }
}

/// The hosts whose whole reason the user asked to see.
pub type OpenReasons = HashSet<String>;

/// What the button of a notice does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Press {
  Again,
  /// It asks for the approval that an order needs.
  Ask,
  /// The update runs, so the button does nothing.
  Busy,
  Update,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
  Bad,
  Busy,
  New,
  /// This gets no mark.
  Quiet,
  /// A problem that has no update behind it, so it gets no mark.
  Refused,
}

impl Tone {
  pub const fn color(self, palette: &Palette) -> Rgba {
    match self {
      Self::Bad | Self::Refused => palette.warn,
      Self::Busy => palette.strong,
      Self::New => palette.accent_ink,
      Self::Quiet => palette.muted,
    }
  }

  pub const fn has_mark(self) -> bool {
    matches!(self, Self::Bad | Self::Busy | Self::New)
  }
}

/// Whether the agent of a host wants the secret that only an older Mako has.
pub fn is_refused(host: &HostState) -> bool {
  matches!(host.status(), Status::Offline(reason) if *reason == Error::OldAgent.to_string())
}
