//! What still needs a key, an address or approval on this computer.

use gpui_kit::{
  Context, Div, FocusHandle, InteractiveElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
  TestSupportExt, Window, div, px,
};
use mako_config::SourceType;
use mako_model::{ItemId, ListKind};
use mako_monitor::{Omit, WatcherState};

use crate::{
  app::Mako,
  screens::{
    Screen,
    alerts::{Page, destinations::details},
  },
  widget::button,
};

const FIRST: usize = 8;

#[derive(Clone, Copy, PartialEq)]
enum Job {
  Approval(ItemId),
  Destination(ItemId),
  Key(ItemId),
  Outside,
}

struct Line {
  job: Job,
  open: FocusHandle,
  skip: FocusHandle,
  text: String,
}

impl Mako {
  pub(super) fn needed(&self, cx: &Context<Self>) -> Option<Div> {
    let state = &self.options.needed;
    let lines = &state.lines;
    if lines.is_empty() {
      return None;
    }
    let palette = &self.palette;
    let required = lines
      .iter()
      .filter(|line| matches!(line.job, Job::Key(_) | Job::Destination(_)))
      .count();
    let optional = lines.len() - required;
    let mut title = match required {
      0 => "Nothing needs you. These are up to you".to_owned(),
      1 => "1 thing needs you".into(),
      n => format!("{n} things need you"),
    };
    if required > 0 && optional > 0 {
      title += &format!(", and {optional} can wait");
    }
    if self.cannot_tell_needed() {
      title = "Mako cannot reach the watcher, so it cannot tell whether these are done.".into();
    }
    let mut body = div()
      .flex()
      .flex_col()
      .border_2()
      .border_color(palette.line)
      .p(px(14.0))
      .gap(px(8.0))
      .child(
        div()
          .id("needed-title")
          .aria_label(title.clone())
          .role(Role::Status)
          .text_color(palette.strong)
          .child(title)
          .test_support(),
      );
    for (at, line) in lines
      .iter()
      .take(if state.all { lines.len() } else { FIRST })
      .enumerate()
    {
      let job = line.job;
      let label = match job {
        Job::Approval(_) | Job::Key(_) => "Open on Servers",
        _ => "Open on Alerts",
      };
      let mut row = div()
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .items_center()
        .child(div().flex_auto().min_w(px(0.0)).child(line.text.clone()))
        .child(
          button(
            SharedString::from(format!("needed-open-{at}")),
            format!("{label}: {}", line.text),
            palette,
          )
          .track_focus(&line.open)
          .on_click(cx.listener(move |this, _, window, cx| this.open_needed(job, window, cx)))
          .child(label)
          .test_support(),
        );
      let skip = match job {
        Job::Approval(id) => Some(Omit::Approval(id)),
        Job::Outside => Some(Omit::Outside),
        _ => None,
      };
      if let Some(skip) = skip {
        row = row.child(
          button(
            SharedString::from(format!("needed-skip-{at}")),
            format!("Not needed: {}", line.text),
            palette,
          )
          .track_focus(&line.skip)
          .on_click(cx.listener(move |this, _, _, cx| this.skip_needed(skip, cx)))
          .child("Not needed")
          .test_support(),
        );
      }
      body = body.child(row);
    }
    if lines.len() > FIRST {
      let label = if state.all { "Show fewer" } else { "Show all" };
      let text = if state.all {
        format!("All {}.", lines.len())
      } else {
        format!("And {} more.", lines.len() - FIRST)
      };
      body = body.child(
        div().flex().items_center().gap(px(8.0)).child(text).child(
          button("needed-more", label, palette)
            .on_click(cx.listener(|this, _, _, cx| {
              let state = &mut this.options.needed;
              state.all = !state.all;
              cx.notify();
            }))
            .child(label)
            .test_support(),
        ),
      );
    }
    Some(body)
  }

  pub(super) fn prepare_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let settings = &self.settings;
    let waiting = settings.waiting();
    let state = &mut self.options.needed;
    if waiting.is_empty() && state.lines.is_empty() {
      return;
    }
    let mut old = std::mem::take(&mut state.lines);
    let held = old
      .iter()
      .position(|l| l.open.is_focused(window) || l.skip.is_focused(window));
    let mut add = |job, text| {
      let focus = || cx.focus_handle().tab_index(0).tab_stop(true);
      let mut line = if let Some(i) = old.iter().position(|line| line.job == job) {
        old.remove(i)
      } else {
        Line {
          job,
          open: focus(),
          skip: focus(),
          text: String::new(),
        }
      };
      line.text = text;
      state.lines.push(line);
    };
    for host in settings
      .hosts()
      .iter()
      .filter(|h| h.source() == SourceType::TrueNas && waiting.keys.contains(&h.id()))
    {
      add(
        Job::Key(host.id()),
        format!("{} ({}) needs a key", host.name(), host.address()),
      );
    }
    for item in &waiting.destinations {
      let (kind, need) = details(&item.value().service);
      let kind = kind.split(',').next().unwrap_or_default();
      add(
        Job::Destination(item.id()),
        format!("{} ({kind}) needs {need}", item.value().name),
      );
    }
    if waiting.outside {
      add(
        Job::Outside,
        "The other Mako had an outside address. Give one here too, if you want it".into(),
      );
    }
    for host in settings
      .hosts()
      .iter()
      .filter(|h| h.source() == SourceType::Agent && waiting.approvals.contains(&h.id()))
    {
      add(
        Job::Approval(host.id()),
        format!(
          "The agent on {} knew the other Mako. Approve this one too, if you want it",
          host.name()
        ),
      );
    }
    if let Some(at) = held
      && old
        .iter()
        .any(|l| l.open.is_focused(window) || l.skip.is_focused(window))
    {
      let next = state.lines.get(at).or_else(|| state.lines.last());
      window.focus(next.map_or(&self.options.setup.group, |line| &line.open), cx);
    }
    if state.lines.len() <= FIRST {
      state.all = false;
    }
  }

  /// Whether an import left something that only the user can do.
  pub(super) fn setup_needs_user(&self) -> bool {
    let mut lines = self.options.needed.lines.iter();
    lines.any(|line| matches!(line.job, Job::Key(_) | Job::Destination(_))) && !self.cannot_tell_needed()
  }

  /// Whether a line is about the setup of a watcher that Mako cannot reach.
  fn cannot_tell_needed(&self) -> bool {
    let watcher = self.alerts.watcher();
    let mut lines = self.options.needed.lines.iter();
    (*watcher.state() != WatcherState::Watching || watcher.shown().as_ref().is_none_or(|shown| shown.is_old))
      && lines.any(|line| matches!(line.job, Job::Destination(_) | Job::Outside))
  }

  fn open_needed(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
    let settings = self.monitor.settings();
    match job {
      Job::Key(id) | Job::Approval(id) => {
        let Some(host) = settings.hosts().iter().find(|host| host.id() == id) else {
          return;
        };
        if matches!(job, Job::Key(_))
          && (host.source() != SourceType::TrueNas || !settings.waiting().keys.contains(&id))
        {
          return;
        }
        if matches!(job, Job::Approval(_))
          && (host.source() != SourceType::Agent || !settings.waiting().approvals.contains(&id))
        {
          return;
        }
        self.show_screen(Screen::Servers, window, cx);
        if matches!(job, Job::Key(_)) {
          self.show_form(Some(host), window, cx);
        } else {
          self.open_approval(host.name(), window, cx);
        }
      }
      Job::Destination(_) | Job::Outside => {
        self.alerts.tabs.open(if job == Job::Outside {
          Page::Watcher
        } else {
          Page::Destinations
        });
        self.show_screen(Screen::Alerts, window, cx);
        let watcher = self.alerts.watcher();
        let Some(shown) = watcher
          .shown()
          .as_ref()
          .filter(|s| !s.is_old && *watcher.state() == WatcherState::Watching && s.watching.can_write)
        else {
          return;
        };
        if let Job::Destination(id) = job {
          if shown.watching.setup.destinations.len() < ListKind::Destinations.most()
            && settings.waiting().destinations.iter().any(|item| item.id() == id)
          {
            self.edit_destination(id, window, cx);
          }
        } else if shown.watching.setup.outside.is_none() {
          self.open_outside_form(window, cx);
        }
      }
    }
  }

  fn skip_needed(&mut self, skip: Omit, cx: &mut Context<Self>) {
    let monitor = self.monitor.clone();
    cx.spawn(async move |this, cx| {
      let result = cx
        .background_executor()
        .spawn(async move { monitor.omit(skip).await })
        .await;
      let _ = this.update(cx, |this, cx| {
        match result {
          Ok(()) => this.settings = this.monitor.settings(),
          Err(mako_monitor::OmitError::Settings(error)) => {
            this.error = Some(format!("Not saved: {error}. The line stays.").into())
          }
          Err(_) => this.error = Some("Not saved. The line stays.".into()),
        }
        cx.notify();
      });
    })
    .detach();
  }
}

#[derive(Default)]
pub(super) struct Needed {
  all: bool,
  lines: Vec<Line>,
}
