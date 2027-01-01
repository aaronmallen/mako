//! The places that a destination left, by its removal or a new key or address, where alerts may still be open.

use std::collections::HashMap;

use gpui_kit::{
  App, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, Task, TestSupportExt, base::A11yDisabledExt, div, prelude::FluentBuilder, px,
  relative,
};
use mako_model::{Instruction, OldPlace, PlaceId, ServiceKind, Watching};
use mako_monitor::ChangeNews;

use super::{destinations::not_dismissed, said, words};
use crate::{
  app::Mako,
  ui::{self, button},
};

const MINUTE: i64 = 60_000;

struct Dismissal {
  focus: FocusHandle,
  note: Option<String>,
  task: Option<Task<()>>,
}

impl Mako {
  /// A box for each place where alerts may still be open, or none.
  pub(super) fn old_places(
    &self,
    watching: &Watching,
    can_change: bool,
    cx: &Context<Self>,
  ) -> Option<impl IntoElement + use<>> {
    let boxes: Vec<_> = watching
      .old_places
      .iter()
      .filter_map(|place| {
        let text = old_place(place, watching)?;
        Some(self.old_place_box(place, text, can_change, cx))
      })
      .collect();
    (!boxes.is_empty()).then(|| {
      div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .px(px(20.0))
        .pt(px(14.0))
        .children(boxes)
    })
  }

  fn dismiss_place(&mut self, id: PlaceId, cx: &mut Context<Self>) {
    let mut change = self.monitor.change_watcher(Instruction::DismissOldPlace(id));
    let Some(dismissal) = self.alerts.destinations.old_places.dismissals.get_mut(&id) else {
      return;
    };
    dismissal.note = None;
    dismissal.task = Some(cx.spawn(async move |this, cx| {
      while let Some(news) = change.next().await {
        let is_last = news != ChangeNews::NoAnswer;
        let is_open = this.update(cx, |this, cx| {
          if let Some(dismissal) = this.alerts.destinations.old_places.dismissals.get_mut(&id) {
            dismissal.note = not_dismissed(&news);
            if is_last {
              dismissal.task = None;
            }
          }
          this.follow_agents(cx);
          cx.notify();
        });
        if is_last || is_open.is_err() {
          return;
        }
      }
    }));
    cx.notify();
  }

  fn old_place_box(&self, place: &OldPlace, text: String, can_change: bool, cx: &Context<Self>) -> impl IntoElement {
    let palette = &self.palette;
    let id = place.id;
    let number = String::from(id);
    let dismissal = self.alerts.destinations.old_places.dismissals.get(&id);
    let is_going = dismissal.is_some_and(|dismissal| dismissal.task.is_some());
    let note = dismissal.and_then(|dismissal| dismissal.note.clone());
    let can_dismiss = can_change && place.until.is_none();
    let dismiss = can_dismiss.then(|| {
      let label = if is_going { "Dismissing…" } else { "Dismiss" };
      button(
        SharedString::from(format!("old-place-dismiss-{number}")),
        format!("{label}: {}", place.name),
        palette,
      )
      .when(is_going, |button| ui::off(button, palette))
      .when(!is_going, |button| {
        button.on_click(cx.listener(move |this, _, _, cx| this.dismiss_place(id, cx)))
      })
      .child(label)
      .test_support()
      .when_some(dismissal, |button, dismissal| button.track_focus(&dismissal.focus))
      .a11y_disabled(is_going)
    });
    let color = if place.until.is_some() {
      palette.text
    } else {
      palette.warn
    };
    div()
      .border_2()
      .border_color(color)
      .flex()
      .flex_wrap()
      .gap_x(px(14.0))
      .gap_y(px(8.0))
      .items_center()
      .line_height(relative(1.4))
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
            SharedString::from(format!("old-place-{number}")),
            text,
            color,
            Role::Status,
          ))
          .children(note.map(|note| {
            said(
              SharedString::from(format!("old-place-note-{number}")),
              note,
              palette.warn,
              Role::Status,
            )
          })),
      )
      .children(dismiss)
  }
}

/// The "Dismiss" of each old place, and what came of it.
#[derive(Default)]
pub struct OldPlaces {
  dismissals: HashMap<PlaceId, Dismissal>,
}

impl OldPlaces {
  /// Takes in a new report.
  pub fn follow(&mut self, watching: Option<&Watching>, cx: &App) {
    let Some(watching) = watching else {
      return;
    };
    let places = &watching.old_places;
    self
      .dismissals
      .retain(|id, _| places.iter().any(|place| place.id == *id));
    for place in places {
      self.dismissals.entry(place.id).or_insert_with(|| Dismissal {
        focus: cx.focus_handle().tab_index(0).tab_stop(true),
        note: None,
        task: None,
      });
    }
  }
}

/// What the box of an old place says, or nothing when it has nothing to say.
fn old_place(place: &OldPlace, watching: &Watching) -> Option<String> {
  let kind = match place.service {
    ServiceKind::Discord => "Discord",
    ServiceKind::PagerDuty => "PagerDuty",
    ServiceKind::Sentry => "Sentry",
    ServiceKind::Webhook => "Webhook",
  };
  let is_sentry = place.service == ServiceKind::Sentry;
  let alerts = |count: usize| {
    if count == 1 {
      "1 alert".to_owned()
    } else {
      format!("{count} alerts")
    }
  };
  let mut text = match place.until {
    Some(until) if place.to_end > 0 || is_sentry => {
      let stays = watching.setup.destinations.iter().any(|item| {
        let value = item.value();
        words::service(value.service()) == kind && value.name().trim().eq_ignore_ascii_case(place.name.trim())
      });
      let what = if stays {
        "got a new key or address"
      } else {
        "is removed"
      };
      let minutes = ((until - watching.now).max(0) + MINUTE - 1) / MINUTE;
      let minutes = match minutes.max(1) {
        1 => "1 more minute".to_owned(),
        count => format!("{count} more minutes"),
      };
      let mut text = format!("{} ({kind}) {what}.", place.name);
      if place.to_end > 0 {
        text += &format!(
          " The watcher still tries to end {} there, for {minutes}.",
          alerts(place.to_end)
        );
      }
      text
    }
    None if place.may_be_open > 0 => {
      let it = if place.may_be_open == 1 { "it" } else { "them" };
      format!(
        "{} may still be open at {} ({kind}). The watcher forgot the old key, so close {it} there by hand.",
        alerts(place.may_be_open),
        place.name
      )
    }
    _ => return None,
  };
  if is_sentry {
    text += " Its issues stay open in any case: Mako cannot close an issue in Sentry.";
  }
  Some(text)
}
