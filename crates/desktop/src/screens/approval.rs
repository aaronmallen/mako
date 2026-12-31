//! What Mako says about its approval on the agent of a host, in the same words on Servers and on the page of the host.

use std::collections::{HashMap, HashSet};

use gpui_kit::{
  Context, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Rgba, Role, SharedString, Stateful,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, base::A11yDisabledExt, div, prelude::FluentBuilder, px,
  relative,
};
use mako_monitor::{Approval, HostState, LostApproval, Offering};

use super::{
  agent_update::Press,
  approval_notices::ApprovalNotices,
  give_up::{GiveUps, can_give_up},
  petition::{Petitions, is_reached},
  servers::fingerprint,
};
use crate::{
  app::Mako,
  icon::{APPROVED, Icon, LOST, NOT_APPROVED, WAITING, icon},
  palette::Palette,
  widget::button,
};

const HOLD: &str =
  "Mako sends this agent nothing that needs approval, and does not tell it who it is. Stats still show.";

/// What the user does with approvals on Servers and on the page of a host.
#[derive(Default)]
pub struct Approvals {
  /// The button that adds a host, which takes the keyboard when the last row goes.
  add: Option<FocusHandle>,
  /// Where the keyboard goes when the control that has it goes away.
  fallback: Option<FocusHandle>,
  focus: HashMap<String, Focus>,
  /// The lost approval that Mako could not forget, by its host.
  forget_failed: Option<(String, Approval)>,
  /// The lost approval that the user is asked to forget, by its host.
  forgetting: Option<(String, Approval)>,
  pub(super) give_ups: GiveUps,
  pub(super) notices: ApprovalNotices,
  /// The hosts in the order they showed last.
  order: Vec<String>,
  pub(super) petitions: Petitions,
  /// The table on Servers, which takes the keyboard when no notice is left.
  table: Option<FocusHandle>,
  /// The hosts whose box the user opened or closed, each with whether the approval was lost then.
  turned: HashSet<(String, bool)>,
}

impl Approvals {
  pub const fn add(&self) -> Option<&FocusHandle> {
    self.add.as_ref()
  }

  /// The places for the keyboard on "Edit" and "Remove" of a row.
  pub fn buttons(&self, host: &str) -> Option<(&FocusHandle, &FocusHandle)> {
    self.focus.get(host).map(|focus| (&focus.edit, &focus.remove))
  }

  /// Gives the keyboard to the box of a host, which then reads as a whole.
  pub fn focus_details(&self, host: &str, window: &mut Window, cx: &mut Context<Mako>) {
    if let Some(focus) = self.focus.get(host) {
      window.focus(&focus.details, cx);
    }
  }

  /// Leaves the screen. The results that the user has seen there go with it.
  pub fn leave(&mut self, was_shown: bool) {
    self.forget_failed = None;
    self.forgetting = None;
    self.give_ups.leave(was_shown);
    self.turned.clear();
  }

  /// Gives the keyboard to the line of a host when its box has it.
  pub fn leave_details(&self, host: &str, window: &mut Window, cx: &mut Context<Mako>) {
    let focus = self.focus.get(host);
    if let Some(focus) = focus.filter(|focus| focus.details.contains_focused(window, cx)) {
      window.focus(&focus.line, cx);
    }
  }

  pub const fn table(&self) -> Option<&FocusHandle> {
    self.table.as_ref()
  }

  /// Takes the place for the keyboard after its control has gone.
  pub fn take_fallback(&mut self) -> Option<FocusHandle> {
    self.fallback.take()
  }

  #[cfg(test)]
  pub fn show_petitions(&mut self, petitions: Vec<mako_monitor::Petition>) {
    self.petitions.show(petitions);
  }
}

#[derive(Clone, Copy)]
pub(super) enum Control {
  Ask {
    is_on: bool,
    label: &'static str,
  },
  Close,
  Forget {
    is_sure: bool,
  },
  /// Forgets it at one press, since the agent has given it up already.
  ForgetNow,
  GiveUp {
    is_on: bool,
  },
  GiveUpNow {
    is_again: bool,
    is_on: bool,
  },
  Keep,
  KeepHost,
  /// Removes the host, and leaves its approval.
  RemoveOnly,
  Show,
}

/// What the keyboard can be on in a row.
struct Focus {
  details: FocusHandle,
  edit: FocusHandle,
  line: FocusHandle,
  remove: FocusHandle,
}

impl Focus {
  fn new(cx: &mut Context<Mako>) -> Self {
    let stop = || cx.focus_handle().tab_index(0).tab_stop(true);
    Self {
      edit: stop(),
      line: stop(),
      remove: stop(),
      // The next press of Tab goes on from here, and none stops here.
      details: cx.focus_handle().tab_index(0).tab_stop(false),
    }
  }

  /// Whether the keyboard is in the row or in its box.
  fn is_held(&self, window: &Window, cx: &Context<Mako>) -> bool {
    let buttons = [&self.edit, &self.line, &self.remove];
    self.details.contains_focused(window, cx) || buttons.iter().any(|focus| focus.is_focused(window))
  }
}

pub(super) enum Line {
  /// Something to run on the host.
  Command(String),
  Quiet(String),
  Text(String),
  Warning(String),
}

impl Line {
  pub(super) fn draw(&self, palette: &Palette) -> Div {
    let line = div().max_w_full().min_w(px(0.0)).child(self.text().to_owned());
    match self {
      Self::Command(_) => line
        .bg(palette.ground)
        .border_1()
        .border_color(palette.grid)
        .px(px(8.0))
        .py(px(4.0)),
      Self::Quiet(_) => line.text_color(palette.muted),
      Self::Text(_) => line,
      Self::Warning(_) => line.text_color(palette.warn),
    }
  }

  pub(super) fn text(&self) -> &str {
    let (Self::Command(text) | Self::Quiet(text) | Self::Text(text) | Self::Warning(text)) = self;
    text
  }
}

impl From<&str> for Line {
  fn from(text: &str) -> Self {
    Self::Text(text.to_owned())
  }
}

impl Mako {
  /// The box with the words and the controls, or nothing when it is closed. The page of a host shows only what is lost.
  pub(crate) fn approval_box(
    &self,
    place: Place,
    host: &HostState,
    cx: &Context<Self>,
  ) -> Option<impl IntoElement + use<>> {
    let palette = &self.palette;
    let name = host.host().name();
    let view = self.approval_view(place, host)?;
    if !self.is_approval_open(place, name, &view) {
      return None;
    }
    let ink = view.tone.color(palette);
    let is_lost = view.tone.is_lost();
    let lines = view.lines.iter().map(|line| line.draw(palette));
    let edge = match (place, is_lost) {
      (_, true) => ink,
      (Place::Page, false) => palette.line,
      (Place::Servers, false) => palette.grid,
    };
    let title = if is_lost { ink } else { palette.strong };
    let details = self.approvals.focus.get(name).map(|focus| &focus.details);
    Some(
      div()
        .id(SharedString::from(format!("{}: approval {name}", place.id())))
        .aria_label(view.spoken(name))
        .border_2()
        .border_color(edge)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .items_start()
        .line_height(relative(1.35))
        .min_w(px(0.0))
        .px(px(12.0))
        .py(px(10.0))
        .role(Role::Status)
        .text_size(palette.text_size(18.0))
        .when(place == Place::Page, |details| {
          details
            .bg(palette.panel)
            .max_w(palette.text_width(900.0))
            .px(px(16.0))
            .py(px(12.0))
        })
        .focus_visible({
          let ring = palette.strong;
          move |style| style.border_color(ring)
        })
        .child(
          div()
            .flex()
            .gap(px(8.0))
            .items_center()
            .max_w_full()
            .text_color(title)
            .child(icon(view.tone.sign(), title))
            .child(div().min_w(px(0.0)).child(view.title.clone())),
        )
        .children(lines)
        .children(view.question.map(|question| {
          div()
            .border_2()
            .border_color(palette.warn)
            .flex()
            .flex_col()
            .gap(px(4.0))
            .items_start()
            .px(px(10.0))
            .py(px(8.0))
            .w_full()
            .children(question.iter().map(|line| line.draw(palette)))
        }))
        .when(!view.controls.is_empty(), |details| {
          details.child(
            div().flex().flex_wrap().gap(px(8.0)).children(
              view
                .controls
                .iter()
                .map(|control| self.approval_control(place, name, *control, cx)),
            ),
          )
        })
        .test_support()
        .when_some(details, |details, focus| details.track_focus(focus)),
    )
  }

  /// The line under the detail of a host, which opens the box.
  pub(crate) fn approval_line(&self, host: &HostState, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    let name = host.host().name();
    let view = self.approval_view(Place::Servers, host)?;
    let label = if view.tone.is_lost() {
      "Approval lost".into()
    } else {
      view.title.clone()
    };
    let focus = self.approvals.focus.get(name).map(|focus| &focus.line);
    let line = self.approval_toggle("approval line", name, &view, label, cx);
    Some(
      line
        .test_support()
        .when_some(focus, |line, focus| line.track_focus(focus)),
    )
  }

  /// The line under the name of a host whose approval is lost. A narrow window shows this one.
  pub(crate) fn approval_warning(&self, host: &HostState, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    let view = self.approval_view(Place::Servers, host)?;
    let title = view.title.clone();
    let line = view
      .tone
      .is_lost()
      .then(|| self.approval_toggle("approval lost", host.host().name(), &view, title, cx))?;
    Some(line.mt(px(6.0)).test_support())
  }

  pub(crate) fn open_approval(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
    self.prepare_approvals(Place::Servers, window, cx);
    self.approvals.turned.insert((name.to_owned(), false));
    self.approvals.turned.remove(&(name.to_owned(), true));
    self.approvals.focus_details(name, window, cx);
    cx.notify();
  }

  /// Gives each agent on the screen its places for the keyboard, and notes where that goes when a control leaves.
  pub(crate) fn prepare_approvals(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
    let held_panel = self.approvals.petitions.prepare(&self.focus, window, cx);
    let names: Vec<String> = self.hosts.iter().map(|host| host.host().name().clone()).collect();
    let add = &mut self.approvals.add;
    let add = add.get_or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true));
    let add = add.clone();
    let order = std::mem::replace(&mut self.approvals.order, names.clone());
    let focus = &mut self.approvals.focus;
    // The row that had the keyboard is gone, so the next one gets it.
    let gone = order.iter().position(|name| {
      let is_held = focus.get(name).is_some_and(|focus| focus.is_held(window, cx));
      is_held && !names.contains(name)
    });
    let next_row = gone.map(|at| order[at + 1..].iter().find(|name| names.contains(name)));
    focus.retain(|name, _| names.contains(name));
    for name in names {
      focus.entry(name).or_insert_with(|| Focus::new(cx));
    }
    let next_row = next_row.map(|name| {
      let next = name.and_then(|name| focus.get(name));
      next.map_or(add, |focus| focus.edit.clone())
    });
    let held = focus.values().find(|focus| focus.details.contains_focused(window, cx));
    let held = held.map(|focus| match place {
      Place::Page => self.host_screen.name_focus.clone(),
      Place::Servers => focus.line.clone(),
    });
    let table = self.approvals.table.get_or_insert_with(|| cx.focus_handle()).clone();
    let after = if self.hosts.is_empty() { &self.focus } else { &table };
    // A panel that goes gives the keyboard to the line of its host.
    let held_panel = held_panel.map(|(host, title)| {
      let line = self.approvals.focus.get(&host).map(|focus| focus.line.clone());
      title.or(line).unwrap_or_else(|| after.clone())
    });
    let next = self.approvals.notices.prepare(after, window, cx);
    self.approvals.fallback = held.or(next_row).or(held_panel).or(next);
  }

  fn approval_control(
    &self,
    place: Place,
    name: &str,
    control: Control,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let owner = name.to_owned();
    let (id, label, edge) = match control {
      Control::Ask {
        label, ..
      } => ("ask", label, palette.accent),
      Control::Close => ("close", "Close", palette.line),
      Control::Forget {
        is_sure: false,
      } => ("forget", "Forget it", palette.line),
      Control::Forget {
        is_sure: true,
      } => ("forget", "Confirm: forget it", palette.warn),
      Control::ForgetNow => ("forget-now", "Forget it", palette.accent),
      Control::GiveUp {
        ..
      } => ("give-up", "Give up approval", palette.line),
      Control::GiveUpNow {
        is_again: false, ..
      } => ("give-up-now", "Confirm: give it up", palette.warn),
      Control::GiveUpNow {
        is_again: true, ..
      } => ("give-up-now", "Try again", palette.accent),
      Control::Keep => ("keep", "Keep it", palette.line),
      Control::KeepHost => ("keep-host", "Keep the host", palette.line),
      Control::RemoveOnly => ("remove-only", "Remove only, leave the approval", palette.line),
      Control::Show => ("show", "Show the request", palette.accent),
    };
    let is_on = match control {
      Control::Ask {
        is_on, ..
      }
      | Control::GiveUp {
        is_on,
      }
      | Control::GiveUpNow {
        is_on, ..
      } => is_on,
      _ => true,
    };
    button(
      SharedString::from(format!("{}: {id} {name}", place.id())),
      format!("{label}, {name}"),
      palette,
    )
    .border_color(edge)
    .max_w_full()
    .whitespace_normal()
    .h_auto()
    .min_h(px(44.0 * self.text_scale.max(1.0)))
    .when(!is_on, |button| palette.disabled(button.cursor_default(), 0.45))
    .when(is_on, |button| {
      button.on_click(cx.listener(move |this, _, window, cx| match control {
        Control::Ask {
          ..
        } => this.ask_approval(&owner, false, window, cx),
        Control::Close | Control::Keep | Control::KeepHost => {
          this.approvals.give_ups.put_away(&owner);
          cx.notify();
        }
        Control::Forget {
          ..
        } => this.forget_approval(&owner, cx),
        Control::ForgetNow => {
          let host = this.hosts.iter().find(|host| host.host().name() == &owner);
          if let Some(approval) = host.and_then(HostState::approval) {
            this.forget_now(&owner, approval, cx);
          }
        }
        Control::GiveUp {
          ..
        } => this.ask_to_give_up(&owner, window, cx),
        Control::GiveUpNow {
          ..
        } => this.give_up_approval(&owner, window, cx),
        Control::RemoveOnly => this.remove_host(&owner, false, window, cx),
        Control::Show => this.show_petition(&owner, window, cx),
      }))
    })
    .px(px(12.0))
    .text_size(palette.text_size(18.0))
    .child(label)
    .a11y_disabled(!is_on)
    .test_support()
  }

  /// A line of a row that opens and closes the box.
  fn approval_toggle(
    &self,
    id: &str,
    name: &str,
    view: &View,
    label: SharedString,
    cx: &Context<Self>,
  ) -> Stateful<Div> {
    let palette = &self.palette;
    let ink = view.tone.color(palette);
    let is_lost = view.tone.is_lost();
    let is_called = view.is_called;
    let turned = (name.to_owned(), is_lost);
    let mut spoken = format!("Approval of {name}: {}", view.title);
    add_sentence(&mut spoken, "Shows the details.");
    button(SharedString::from(format!("{id} {name}")), spoken, palette)
      .aria_expanded(self.is_approval_open(Place::Servers, name, view))
      .bg(palette.panel)
      .border_color(palette.panel)
      .gap(px(6.0))
      .h_auto()
      .justify_start()
      .line_height(relative(1.2))
      .min_h(px(44.0 * self.text_scale.max(1.0)))
      .on_click(cx.listener(move |this, _, _, cx| {
        // A question or a result closes first.
        let was_called = this.approvals.give_ups.put_away(&turned.0) || is_called;
        if !was_called && !this.approvals.turned.remove(&turned) {
          this.approvals.turned.insert(turned.clone());
        }
        this.approvals.forget_failed = None;
        this.approvals.forgetting = None;
        cx.notify();
      }))
      .px(px(0.0))
      .text_color(ink)
      .text_size(palette.text_size(18.0))
      .w_full()
      .whitespace_normal()
      .child(icon(view.tone.sign(), ink))
      .child(
        div()
          .flex_1()
          .min_w(px(0.0))
          .when(!is_lost, Styled::underline)
          .child(label),
      )
  }

  /// What to say about the approval of a host, or nothing for a source that has none.
  fn approval_view(&self, place: Place, host: &HostState) -> Option<View> {
    let approval = host.approval()?;
    let name = host.host().name();
    let id = host.host().approval().map(|known| known.id).map(|id| id.to_string());
    let id = id.unwrap_or_default();
    let is_here = is_reached(host);
    let is_asking = self.approvals.petitions.running(name);
    let asking = match place {
      Place::Page => "A request for this host runs. Its code is on Servers.",
      Place::Servers => "A request for this host runs. Its code is in the panel above the table.",
    };
    let is_certificate = matches!(approval, Approval::Lost(LostApproval::CertificateChanged { .. }));
    let mut view = match &approval {
      // A changed certificate shows whatever else goes on.
      _ if is_asking && !is_certificate => View::new(Tone::Waiting, "Asking for approval…", vec![asking.into()]),
      Approval::Approved if is_here => {
        let line = format!("This host approved this Mako. ID {id}.");
        View::new(Tone::Good, "Approved", vec![Line::Text(line)])
      }
      Approval::NotKnown if is_here => View::new(
        Tone::Waiting,
        "Approval: checking…",
        vec!["Mako just connected and has not heard yet whether the approval holds.".into()],
      ),
      Approval::Approved | Approval::NotKnown => {
        let line = format!("Mako checks again once it reaches this host. ID {id}.");
        View::new(Tone::Quiet, "Approved when last connected", vec![Line::Text(line)])
      }
      Approval::Lost(lost) => self.lost_view(place, host, lost, &id),
      Approval::Never => {
        let lines = match host.offering() {
          _ if !is_here => vec!["Mako can ask for approval once it reaches this host.".into()],
          Offering::NotHeard => vec!["Mako can ask for approval once it has heard from the agent.".into()],
          Offering::Offered => vec![
            "Approval lets this agent know this Mako from any other program. It is optional, and it turns nothing on \
             by itself. Features that change a host, such as alerts, ask for it."
              .into(),
          ],
          Offering::OldAgent => vec![
            "This agent is too old for approval.".into(),
            self.update_first(place, host),
          ],
          Offering::Unavailable => {
            vec!["This agent cannot offer approval now. The log of the agent on the host has the reason.".into()]
          }
        };
        View::new(Tone::Quiet, "Not approved", lines)
      }
    };
    let is_on = self.can_ask_approval(host);
    match &approval {
      _ if is_asking => {
        if is_certificate {
          view.lines.push(asking.into());
        }
        view.controls.push(Control::Show);
      }
      Approval::Never if is_on => view.controls.push(Control::Ask {
        is_on,
        label: "Ask for approval",
      }),
      Approval::Lost(LostApproval::DamagedKey) => view.controls.push(Control::Ask {
        is_on,
        label: "Replace the key and ask again",
      }),
      Approval::Lost(
        LostApproval::AnotherKey
        | LostApproval::CertificateChanged {
          ..
        }
        | LostApproval::NoKey
        | LostApproval::NotListed,
      ) => view.controls.push(Control::Ask {
        is_on,
        label: "Ask again",
      }),
      _ => {}
    }
    let is_this = |noted: &Option<(String, Approval)>| {
      let noted = noted.as_ref();
      noted.is_some_and(|(host, noted)| host == name && *noted == approval)
    };
    if let Approval::Lost(lost) = &approval
      && !matches!(lost, LostApproval::KeyringLocked(_))
      && !is_asking
    {
      let is_sure = is_this(&self.approvals.forgetting);
      view.controls.push(Control::Forget {
        is_sure,
      });
      view.question = is_sure.then(|| forget_question(lost, &id));
    }
    if !is_asking {
      if can_give_up(host) {
        view.controls.push(Control::GiveUp {
          is_on: true,
        });
      }
      view.lines.extend(self.stay_words(place, host));
    }
    view.is_called = place == Place::Servers && self.approvals.give_ups.has_failed(name);
    if let Some((lines, controls)) = self.give_up_words(place, host) {
      (view.lines, view.controls, view.question, view.is_called) = (lines, controls, None, true);
    }
    if is_this(&self.approvals.forget_failed) {
      view.lines.push(Line::Warning(
        "Mako could not save that: its config file may not be written. The approval still shows as lost.".into(),
      ));
    }
    Some(view)
  }

  /// Forgets a lost approval once the user has pressed twice.
  fn forget_approval(&mut self, name: &str, cx: &mut Context<Self>) {
    let host = self.hosts.iter().find(|host| host.host().name() == name);
    let Some(approval) = host.and_then(HostState::approval) else {
      return;
    };
    let asked = (name.to_owned(), approval);
    self.approvals.forget_failed = None;
    cx.notify();
    if self.approvals.forgetting.as_ref() != Some(&asked) {
      self.approvals.forgetting = Some(asked);
      return;
    }
    self.approvals.forgetting = None;
    let (_, approval) = asked;
    self.forget_now(name, approval, cx);
  }

  /// Forgets the approval of a host, which is lost like this.
  fn forget_now(&mut self, name: &str, approval: Approval, cx: &mut Context<Self>) {
    self.approvals.forget_failed = None;
    let asked = (name.to_owned(), approval);
    let monitor = self.monitor.clone();
    let name = name.to_owned();
    let forgetting = cx
      .background_executor()
      .spawn(async move { monitor.forget_approval(&name) });
    cx.spawn(async move |this, cx| {
      let result = forgetting.await;
      let _ = this.update(cx, |this, cx| {
        if let Err(error) = result {
          log::warn!("cannot forget an approval: {error}");
          this.approvals.forget_failed = Some(asked);
        }
        this.settings = this.monitor.settings();
        this.follow_agents(cx);
        cx.notify();
      });
    })
    .detach();
  }

  fn is_approval_open(&self, place: Place, name: &str, view: &View) -> bool {
    let is_lost = view.tone.is_lost();
    if view.is_called {
      return true;
    }
    match place {
      Place::Page => is_lost || self.approvals.petitions.running(name),
      Place::Servers => is_lost != self.approvals.turned.contains(&(name.to_owned(), is_lost)),
    }
  }

  fn lost_view(&self, place: Place, host: &HostState, lost: &LostApproval, id: &str) -> View {
    let version = host.agent().as_ref().map(|agent| agent.version().as_str());
    let version = version.unwrap_or_default();
    let revoke = Line::Command(format!("mako-agent revoke {id}"));
    match lost {
      LostApproval::AnotherKey => View::new(
        Tone::Warn,
        "Mako has another key now",
        vec![
          "This host approved the key that Mako had before, so it does not know this Mako now. Ask again to change \
           that."
            .into(),
          "The host may still list the old approval. To take it back, run on the host:".into(),
          revoke,
        ],
      ),
      LostApproval::CertificateChanged {
        known,
        presented,
      } => {
        let mut lines = vec![
          HOLD.into(),
          Line::Quiet(format!("Saved: {}", fingerprint(known))),
          Line::Quiet(format!("Now: {}", fingerprint(presented))),
        ];
        let find_out = "Find out why the certificate changed before you ask again.";
        match host.offering() {
          Offering::NotHeard | Offering::Offered => lines.push(
            "If the agent was installed again with an empty folder, this is expected. If not, another computer may \
             answer at this address. Find out which, then ask again."
              .into(),
          ),
          Offering::OldAgent => {
            lines.push(find_out.into());
            lines.push(Line::Warning(format!(
              "This agent is also too old for approval ({version}). Asking again has to wait for its update."
            )));
          }
          Offering::Unavailable => {
            lines.push(find_out.into());
            lines.push(Line::Warning(
              "This agent also cannot offer approval now. Asking again has to wait until it can.".into(),
            ));
          }
        }
        View::new(Tone::Bad, "Approval on hold: the certificate changed", lines)
      }
      LostApproval::DamagedKey => {
        let others = self.others_approved(host.host().name());
        let names = others.join(", ");
        let others = match others.len() {
          0 => "No other host has approved this Mako, so nothing else is lost.".to_owned(),
          1 => format!("1 other host that approved this Mako then needs a new approval too: {names}."),
          count => format!("{count} other hosts that approved this Mako then need a new approval too: {names}."),
        };
        View::new(
          Tone::Warn,
          "Mako’s key in the keyring is damaged",
          vec![
            "Mako cannot read its entry in the keyring. Asking again replaces the key on purpose.".into(),
            Line::Text(others),
          ],
        )
      }
      LostApproval::KeyringLocked(reason) => View::new(
        Tone::Warn,
        "The keyring is locked",
        vec![
          "Mako keeps its key there, so it cannot show this host who it is. The approval may be fine. Unlock the \
           keyring, and Mako finds the key at its next connection."
            .into(),
          Line::Quiet(format!("The keyring says: “{reason}”")),
        ],
      ),
      LostApproval::NoKey => View::new(
        Tone::Warn,
        "Mako’s key is gone from the keyring",
        vec![
          "Without it Mako cannot show this host who it is. The host may still list the old approval. Asking \
           again makes a new key."
            .into(),
          "To see and take back the old one, run on the host:".into(),
          Line::Command("mako-agent approvals".into()),
          revoke,
        ],
      ),
      LostApproval::NotListed => View::new(
        Tone::Warn,
        "This host no longer lists this Mako",
        vec![
          "The approval was taken back at the host, or the host lost its list. Mako cannot tell which. Ask \
           again if you still want it."
            .into(),
        ],
      ),
      LostApproval::OldAgent => View::new(
        Tone::Warn,
        "This agent is too old for approval now",
        vec![
          Line::Text(format!("It went back to {version}, which knows no approval.")),
          self.update_first(place, host),
        ],
      ),
      LostApproval::Unavailable => View::new(
        Tone::Warn,
        "This agent cannot offer approval now",
        vec![
          "Two agents share one folder, or others can write to that folder. The log of the agent on the host has the \
           reason."
            .into(),
        ],
      ),
    }
  }

  /// Says how to update an agent that is too old.
  fn update_first(&self, place: Place, host: &HostState) -> Line {
    let press = self.agent_notice(host).and_then(|notice| notice.press);
    let how = match (press, place) {
      (None, _) => " Run mako-agent update on the host.",
      (Some(Press::Update), Place::Page) => " The Update button is on this page.",
      (Some(Press::Update), Place::Servers) => " “Update” is in this row.",
      (Some(Press::Again | Press::Busy), _) => "",
    };
    Line::Text(format!("Update the agent first.{how}"))
  }
}

/// Where the words of an approval show.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Place {
  Page,
  Servers,
}

impl Place {
  const fn id(self) -> &'static str {
    match self {
      Self::Page => "host",
      Self::Servers => "servers",
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tone {
  Bad,
  Good,
  Quiet,
  Waiting,
  Warn,
}

impl Tone {
  const fn color(self, palette: &Palette) -> Rgba {
    match self {
      Self::Bad => palette.bad,
      Self::Good | Self::Quiet | Self::Waiting => palette.muted,
      Self::Warn => palette.warn,
    }
  }

  const fn is_lost(self) -> bool {
    matches!(self, Self::Bad | Self::Warn)
  }

  const fn sign(self) -> &'static Icon {
    match self {
      Self::Bad | Self::Warn => &LOST,
      Self::Good => &APPROVED,
      Self::Quiet => &NOT_APPROVED,
      Self::Waiting => &WAITING,
    }
  }
}

/// What there is to say about the approval of one host.
struct View {
  controls: Vec<Control>,
  /// Whether the box shows whatever the user did with its line.
  is_called: bool,
  lines: Vec<Line>,
  /// What the user is asked before a control does its work.
  question: Option<Vec<Line>>,
  title: SharedString,
  tone: Tone,
}

impl View {
  fn new(tone: Tone, title: &'static str, lines: Vec<Line>) -> Self {
    Self {
      controls: Vec::new(),
      is_called: false,
      lines,
      question: None,
      title: title.into(),
      tone,
    }
  }

  /// All of it in one line, for screen readers.
  fn spoken(&self, name: &str) -> String {
    let mut spoken = format!("Approval of {name}: {}", self.title);
    for line in self.lines.iter().chain(self.question.iter().flatten()) {
      add_sentence(&mut spoken, line.text());
    }
    spoken
  }
}

fn add_sentence(spoken: &mut String, sentence: &str) {
  let is_ended = spoken.ends_with(['.', ':', '?', '…', '”']);
  spoken.push_str(if is_ended { " " } else { ". " });
  spoken.push_str(sentence);
}

fn forget_question(lost: &LostApproval, id: &str) -> Vec<Line> {
  let mut question = vec![
    "Forget this approval? Mako drops what it knows about it, and this warning goes away. The host hears nothing."
      .into(),
  ];
  if *lost != LostApproval::NotListed {
    question.push("The host may still list it. To take it back there, run on the host:".into());
    question.push(Line::Command(format!("mako-agent revoke {id}")));
  }
  question
}
