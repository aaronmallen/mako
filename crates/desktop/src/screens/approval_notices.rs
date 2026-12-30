//! The notices about approvals that are, or may be, still on a host that Mako no longer uses them for.

use std::collections::HashSet;

use gpui_kit::{
  Context, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, div, prelude::FluentBuilder, px, relative,
};
use mako_config::{LeftApproval, LeftReason, Settings};
use mako_model::ApprovalId;

use super::approval::Line;
use crate::{
  app::Mako,
  widget::{button, panel},
};

/// The most of a name or an address that a notice shows. Somebody can write any text into the settings file.
const LIMIT: usize = 200;

/// The notices as they show, which follow the settings.
#[derive(Default)]
pub struct ApprovalNotices {
  /// The button of each notice, in the order they show.
  buttons: Vec<(Key, FocusHandle)>,
  dismiss_all: Option<FocusHandle>,
  left: Vec<LeftApproval>,
  /// The notices that the user dismissed and that Mako could not take out of its settings.
  stuck: HashSet<Key>,
  /// The approvals that Mako tells an agent about now.
  telling: Vec<LeftApproval>,
}

impl ApprovalNotices {
  /// Gives each notice its place for the keyboard. It returns where that goes when the notice that has it is gone.
  pub fn prepare(&mut self, after: &FocusHandle, window: &Window, cx: &mut Context<Mako>) -> Option<FocusHandle> {
    let mut place = || cx.focus_handle().tab_index(0).tab_stop(true);
    let all = self.dismiss_all.get_or_insert_with(&mut place).clone();
    let old = std::mem::take(&mut self.buttons);
    let find = |key: &Key| {
      old
        .iter()
        .find(|(known, _)| known == key)
        .map(|(_, focus)| focus.clone())
    };
    self.buttons = self
      .left
      .iter()
      .map(key)
      .map(|key| {
        let focus = find(&key).unwrap_or_else(&mut place);
        (key, focus)
      })
      .collect();
    if all.is_focused(window) {
      return Some(after.clone());
    }
    let at = old.iter().position(|(_, focus)| focus.is_focused(window))?;
    let is_here = |(key, _): &&(Key, FocusHandle)| self.buttons.iter().any(|(known, _)| known == key);
    let next = old[at + 1..].iter().find(is_here);
    let next = next.or_else(|| old[..at].iter().rev().find(is_here));
    Some(next.map_or(after, |(_, focus)| focus).clone())
  }
}

/// What tells a left approval from any other one.
type Key = (String, ApprovalId);

impl Mako {
  pub(crate) fn approval_notices(&self, cx: &Context<Self>) -> Option<Div> {
    let palette = &self.palette;
    let notices = &self.approvals.notices;
    let last = notices.left.len().checked_sub(1)?;
    let row = || {
      div()
        .border_color(palette.grid)
        .flex()
        .flex_wrap()
        .gap_x(px(20.0))
        .gap_y(px(12.0))
        .items_center()
        .px(px(20.0))
        .py(px(14.0))
    };
    let count = format!("{} notices about approvals left on hosts", notices.left.len());
    let dismiss_all = button("dismiss-approvals", "Dismiss all notices about approvals", palette)
      .on_click(cx.listener(|this, _, _, cx| {
        let all = this.approvals.notices.left.clone();
        this.dismiss_approvals(&all, cx);
      }))
      .px(px(16.0))
      .child("Dismiss all")
      .test_support()
      .when_some(notices.dismiss_all.as_ref(), |button, focus| button.track_focus(focus));
    let head = row()
      .border_b_2()
      .py(px(10.0))
      .child(
        div()
          .flex_auto()
          .w(palette.text_width(240.0))
          .min_w(px(0.0))
          .max_w_full()
          .text_color(palette.warn)
          .child(count),
      )
      .child(dismiss_all);
    let rows = notices.left.iter().enumerate().map(|(at, left)| {
      let (title, mut lines) = words(left);
      if notices.stuck.contains(&key(left)) {
        lines.push(Line::Warning(
          "Mako could not take this notice out of its settings file. It shows again at the next start.".into(),
        ));
      }
      let spoken = lines
        .iter()
        .fold(format!("{title}."), |spoken, line| format!("{spoken} {}", line.text()));
      let dismissed = left.clone();
      let dismiss = button(
        SharedString::from(format!("dismiss-approval-{at}")),
        format!("Dismiss the notice about {}", mako_model::clean(&left.host, LIMIT)),
        palette,
      )
      .on_click(cx.listener(move |this, _, _, cx| this.dismiss_approvals(std::slice::from_ref(&dismissed), cx)))
      .px(px(16.0))
      .child("Dismiss")
      .test_support()
      .when_some(notices.buttons.get(at), |button, (_, focus)| button.track_focus(focus));
      row()
        .when(at < last, |row| row.border_b_2())
        .child(
          div()
            .id(SharedString::from(format!("approval-notice-{at}")))
            .aria_label(spoken)
            .flex()
            .flex_auto()
            .flex_col()
            .gap(px(4.0))
            .items_start()
            .line_height(relative(1.4))
            .w(palette.text_width(320.0))
            .min_w(px(0.0))
            .max_w_full()
            .role(Role::Status)
            .child(div().max_w_full().min_w(px(0.0)).text_color(palette.warn).child(title))
            .children(lines.iter().map(|line| line.draw(palette)))
            .test_support(),
        )
        .child(dismiss)
    });
    Some(
      panel(palette)
        .border_color(palette.warn)
        .when(last > 0, |panel| panel.child(head))
        .children(rows),
    )
  }

  /// Takes over what the settings say about approvals that are left. It returns whether that changed anything.
  pub(crate) fn follow_approval_notices(&mut self) -> bool {
    let (left, telling) = (self.monitor.left_approvals(), self.monitor.telling());
    let notices = &mut self.approvals.notices;
    if notices.left == left && notices.telling == telling {
      return false;
    }
    notices
      .stuck
      .retain(|stuck| left.iter().any(|left| key(left) == *stuck));
    (notices.left, notices.telling) = (left, telling);
    true
  }

  /// Says which agents Mako tells now that it needs their approval no more.
  pub(crate) fn telling_notices(&self) -> Vec<impl IntoElement + use<>> {
    let palette = &self.palette;
    let telling = self.approvals.notices.telling.iter().enumerate();
    let lines = telling.map(|(at, told)| {
      let line = format!(
        "Telling {} to take this Mako off its list… You can go on working.",
        owner(told)
      );
      div()
        .id(SharedString::from(format!("telling-{at}")))
        .aria_label(line.clone())
        .border_2()
        .border_color(palette.line)
        .border_dashed()
        .line_height(relative(1.4))
        .px(px(16.0))
        .py(px(10.0))
        .role(Role::Status)
        .child(line)
        .test_support()
    });
    lines.collect()
  }

  fn dismiss_approvals(&mut self, dismissed: &[LeftApproval], cx: &mut Context<Self>) {
    let forget = |settings: Settings, left: &LeftApproval| settings.without_left_approval(&left.address, left.id);
    match self
      .monitor
      .update_settings(|settings| dismissed.iter().fold(settings, forget))
    {
      Ok(settings) => self.settings = settings,
      Err(error) => {
        log::warn!("cannot dismiss a notice about an approval: {error}");
        self.approvals.notices.stuck.extend(dismissed.iter().map(key));
      }
    }
    self.follow_approval_notices();
    cx.notify();
  }
}

fn key(left: &LeftApproval) -> Key {
  (left.address.clone(), left.id)
}

/// The name and the address that the host had.
fn owner(left: &LeftApproval) -> String {
  let clean = |text: &String| mako_model::clean(text, LIMIT);
  let (host, address) = (clean(&left.host), clean(&left.address));
  match (host.is_empty(), address.is_empty()) {
    (true, true) => "a host".into(),
    (true, false) => address,
    (false, true) => host,
    (false, false) => format!("{host} ({address})"),
  }
}

const fn reason(why: LeftReason) -> &'static str {
  match why {
    LeftReason::Asked => "A request ended after the host said yes.",
    LeftReason::NoAnswer => "The agent did not answer when Mako told it to take this Mako off its list.",
    LeftReason::NotSaved => "The agent took this Mako off its list and could not save that.",
    LeftReason::NotTold => "Mako could not tell the host when you removed it.",
    LeftReason::OldKey => "It is for a key that Mako had before.",
    LeftReason::OtherSource => "The host reports in another way now.",
    LeftReason::Removed => "You removed the host and left its approval.",
    LeftReason::Telling => "Mako was closed while it told the agent to take this Mako off its list.",
    LeftReason::Unknown => "",
  }
}

fn words(left: &LeftApproval) -> (String, Vec<Line>) {
  let owner = owner(left);
  let command = Line::Command(format!("mako-agent revoke {}", left.id));
  let (title, words) = match left.why {
    LeftReason::Asked => (
      format!("An approval may be left on {owner}"),
      "That host said yes, and the request ended before Mako saved the approval. Mako does not use it, but the host \
       may still list it. To take it back, run on the host:"
        .to_owned(),
    ),
    why if why.is_certain() => (
      format!("The approval is still on {owner}"),
      format!(
        "{} Mako does not use it any more, but the host lists it. To take it back, run on the host:",
        reason(why)
      ),
    ),
    why => (
      format!("An approval may still be on {owner}"),
      format!(
        "{} The host may still list the approval. To be sure, run on the host:",
        reason(why)
      ),
    ),
  };
  (title, vec![Line::Text(words.trim_start().to_owned()), command])
}
