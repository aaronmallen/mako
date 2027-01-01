//! The panels that ask an agent for approval: the code to compare, the question once the host says yes, and each ending.

use gpui_kit::{
  ClipboardItem, Context, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, base::A11yDisabledExt, div, prelude::FluentBuilder, px,
  relative,
};
use mako_model::{ApprovalId, Code};
use mako_monitor::{Agent, Approval, HostState, LostApproval, Offering, Petition, PetitionEnd, PetitionStep};
use mako_sources::RequestEnd;

use super::{Screen, approval::Line};
use crate::{
  app::Mako,
  ui::icon::{MEDIUM, dot},
  widget::{button, panel, strong, toggled},
};

const COMMAND: &str = "mako-agent approve";
const MINUTE_MS: i64 = 60_000;

#[derive(Clone, Copy)]
enum Act {
  Again,
  Cancel,
  Copy,
  Dismiss,
  No,
  Replace,
  Yes,
}

impl Act {
  const fn id(self) -> &'static str {
    match self {
      Self::Again => "again",
      Self::Cancel => "cancel",
      Self::Copy => "copy",
      Self::Dismiss => "dismiss",
      Self::No => "no",
      Self::Replace => "replace",
      Self::Yes => "yes",
    }
  }

  const fn is_main(self) -> bool {
    matches!(self, Self::Again | Self::Replace | Self::Yes)
  }
}

/// Whether a request that ended offers another one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Again {
  /// The user can, and should look at the host first.
  Anyway,
  No,
  Yes,
}

/// The words of a request that has ended.
struct Ending {
  asks_again: Again,
  lines: Vec<Line>,
  title: String,
  tone: Tone,
}

impl Ending {
  fn of(petition: &Petition, end: &PetitionEnd) -> Self {
    let host = &petition.host;
    let revoke = |id: &ApprovalId| Line::Command(format!("mako-agent revoke {id}"));
    let new = |tone, asks_again, title: String, lines| Self {
      asks_again,
      lines,
      title,
      tone,
    };
    match end {
      PetitionEnd::Approved {
        id,
        old: None,
      } => new(
        Tone::Good,
        Again::No,
        format!("{host} approved this Mako"),
        vec![Line::Text(format!(
          "ID {id}. Approval turns nothing on by itself. This panel stays until you dismiss it or leave the page."
        ))],
      ),
      PetitionEnd::Approved {
        id,
        old: Some(old),
      } => new(
        Tone::Good,
        Again::No,
        format!("{host} approved this Mako. The old approval is still there"),
        vec![
          Line::Text(format!(
            "The new ID is {id}. The host also still lists {old}, from the key that Mako lost. Take that one back on \
             the host:"
          )),
          revoke(old),
        ],
      ),
      PetitionEnd::Denied(_) => new(
        Tone::Bad,
        Again::Anyway,
        format!("Nothing was saved. Somebody may be between Mako and {host}"),
        vec![
          "The host told Mako that somebody approved this code, and you say you did not. A computer between the two \
           can claim that."
            .into(),
          Line::Text(format!(
            "Go to {host} itself, look at what it lists, and take back what you do not know:"
          )),
          Line::Command("mako-agent approvals".into()),
          Line::Command("mako-agent revoke <ID>".into()),
          "Do not ask again until you know what happened.".into(),
        ],
      ),
      PetitionEnd::HostChanged => new(
        Tone::Quiet,
        Again::No,
        "The request ended, because this host changed in Mako".into(),
        vec![
          "Its name, address or source changed. Nothing was saved. Ask again from the row of the host as it is now."
            .into(),
        ],
      ),
      // The panel asks about this one in place of an ending.
      PetitionEnd::KeyDamaged => new(
        Tone::Warn,
        Again::No,
        "Mako’s key in the keyring is damaged".into(),
        Vec::new(),
      ),
      PetitionEnd::KeyringLocked(reason) => new(
        Tone::Warn,
        Again::Yes,
        "The keyring is locked, so Mako cannot use its key".into(),
        vec![
          "Nothing was sent. Unlock the keyring of this computer, then ask again.".into(),
          Line::Quiet(format!("The keyring says: “{reason}”")),
        ],
      ),
      PetitionEnd::NoNewKey(reason) => new(
        Tone::Warn,
        Again::Yes,
        "Mako could not make and save a new key".into(),
        vec![
          Line::Quiet(format!("Nothing was sent. The keyring says: “{reason}”")),
          "Mako needs a keyring to keep its key. Start one, then ask again.".into(),
        ],
      ),
      PetitionEnd::NotChecked => new(
        Tone::Quiet,
        Again::No,
        format!("Saved. Mako could not check with {host} yet"),
        vec!["Mako checks as soon as it reaches the host, and the row then says whether the approval holds.".into()],
      ),
      PetitionEnd::NotListed => new(
        Tone::Warn,
        Again::No,
        format!("{host} does not list this Mako after all"),
        vec![
          "Mako saved the approval, connected again and asked. The host does not list it. The row shows the lost \
           approval."
            .into(),
        ],
      ),
      PetitionEnd::NotSaved {
        id,
        reason,
      } => new(
        Tone::Bad,
        Again::Yes,
        format!("Mako could not save the approval, though {host} has it"),
        vec![
          "Its config file may not be written. So Mako does not use this approval, but the host lists it.".into(),
          Line::Quiet(reason.clone()),
          "Fix the file and ask again, which leaves one approval on the host. Or take it back there:".into(),
          revoke(id),
        ],
      ),
      PetitionEnd::OtherCertificate => new(
        Tone::Bad,
        Again::No,
        format!("{host} shows another certificate than a moment ago"),
        vec![
          "Mako saved the approval for the certificate it saw first. Another one answers now, so the approval is on \
           hold. The row shows both."
            .into(),
        ],
      ),
      PetitionEnd::Request {
        end,
        id,
      } => Self::of_request(host, end, id.as_ref()),
    }
  }

  /// The words when the request ended before Mako asked its user.
  fn of_request(host: &str, end: &RequestEnd, id: Option<&ApprovalId>) -> Self {
    let nothing = "Nothing was sent and nothing was saved.";
    let maybe = |first: &str, last: &str, may_be_approved: bool| {
      let Some(id) = id.filter(|_| may_be_approved) else {
        return vec![Line::Text(first.trim_start().to_owned())];
      };
      vec![
        Line::Text(format!(
          "Mako saved nothing. The host may have said yes just before.{first}"
        )),
        "If you stop here, look at the host and take back what you do not want:".into(),
        Line::Command(format!("mako-agent revoke {id}")),
        last.into(),
      ]
    };
    let (tone, asks_again, title, lines) = match end {
      RequestEnd::Broken {
        may_be_approved,
      } => {
        let safe = "Asking again is safe. It leaves one approval on the host, not two.";
        let first = if *may_be_approved { "" } else { "Mako saved nothing." };
        let title = format!("The connection to {host} broke while the request waited");
        (Tone::Warn, Again::Yes, title, maybe(first, safe, *may_be_approved))
      }
      RequestEnd::Cancelled => {
        let line = if id.is_some() {
          format!("It is off the list of {host}. Nothing was saved.")
        } else {
          "Nothing was saved.".into()
        };
        let title = "You cancelled the request".into();
        (Tone::Quiet, Again::Yes, title, vec![Line::Text(line)])
      }
      RequestEnd::Confirmed | RequestEnd::Malformed => {
        let line = "Nothing was saved. You can ask again. If it happens again, the agent needs an update, or what \
                    answers at this address is not an agent.";
        let title = format!("Mako stopped the request: {host} gave an answer that makes no sense");
        (Tone::Warn, Again::Yes, title, vec![line.into()])
      }
      RequestEnd::NoAnswer => {
        let title = format!("{host} did not answer the request");
        let line = "Mako reached it and heard nothing in time. Nothing was saved.";
        (Tone::Warn, Again::Yes, title, vec![line.into()])
      }
      RequestEnd::NotReached(reason) => {
        let title = format!("Mako could not reach {host} to ask");
        let lines = vec![nothing.into(), Line::Quiet(reason.clone())];
        (Tone::Warn, Again::Yes, title, lines)
      }
      RequestEnd::NotSaved(reason) => {
        let lines = vec![
          "Nothing was saved, here or there. The agent says:".into(),
          Line::Quiet(format!("“{reason}”")),
          "Fix that on the host, then ask again.".into(),
        ];
        let title = format!("{host} could not save the approval");
        (Tone::Warn, Again::Yes, title, lines)
      }
      RequestEnd::OldAgent => {
        let line = "It changed since you pressed. Update the agent first, then ask again.";
        let title = format!("The agent of {host} is too old for approval now");
        (Tone::Warn, Again::No, title, vec![line.into()])
      }
      RequestEnd::RanOut => {
        let title = format!("Nobody confirmed on {host} within 10 minutes");
        let line = "The request ran out. Nothing was saved.";
        (Tone::Warn, Again::Yes, title, vec![line.into()])
      }
      RequestEnd::Refused => {
        let title = format!("The person at {host} said no");
        let line = "Nothing was saved, here or there.";
        (Tone::Warn, Again::Yes, title, vec![line.into()])
      }
      RequestEnd::Restarting {
        may_be_approved,
      } => {
        let safe = "Asking again is safe once it is back. It leaves one approval on the host, not two.";
        let first = if *may_be_approved {
          " It comes back by itself in a moment."
        } else {
          "Mako saved nothing. It comes back by itself in a moment."
        };
        let title = format!("{host} restarts, so the request ended");
        (Tone::Quiet, Again::Yes, title, maybe(first, safe, *may_be_approved))
      }
      RequestEnd::Unavailable => {
        let line = "It changed since you pressed. The log of the agent on the host has the reason.";
        let title = format!("The agent of {host} can no longer offer approval");
        (Tone::Warn, Again::No, title, vec![line.into()])
      }
    };
    Self {
      asks_again,
      lines,
      title,
      tone,
    }
  }
}

impl Mako {
  /// Asks the agent of a host for approval, and shows the panel. A second press does nothing while a request runs.
  pub(super) fn ask_approval(
    &mut self,
    host: &str,
    may_replace_key: bool,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    if self.monitor.ask_approval(host, may_replace_key) {
      self.follow_petitions();
      self.show_petition(host, window, cx);
    }
  }

  /// Whether Mako can ask the agent of this host for approval now.
  pub(super) fn can_ask_approval(&self, host: &HostState) -> bool {
    let is_lost = match host.approval() {
      Some(Approval::Never) => true,
      Some(Approval::Lost(lost)) => !matches!(lost, LostApproval::OldAgent | LostApproval::Unavailable),
      Some(Approval::Approved | Approval::NotKnown) | None => false,
    };
    is_lost
      && is_reached(host)
      && host.offering() == Offering::Offered
      && !self.approvals.petitions.running(host.host().name())
  }

  /// Takes over how the requests go. It returns whether that changed what shows.
  pub(crate) fn follow_petitions(&mut self) -> bool {
    let settings = self.monitor.settings();
    let petitions = self.monitor.petitions();
    let (kept, gone): (Vec<_>, Vec<_>) = petitions.into_iter().partition(|petition| {
      let is_open = !matches!(petition.step, PetitionStep::Ended(_));
      let mut hosts = settings.hosts().iter();
      // A host with a new name still has its address.
      is_open || hosts.any(|host| *host.name() == petition.host || *host.address() == petition.address)
    });
    for petition in gone {
      self.monitor.dismiss_petition(&petition.host);
    }
    let minutes: Vec<_> = kept.iter().map(time_left).collect();
    let petitions = &mut self.approvals.petitions;
    if petitions.shown == kept && petitions.minutes == minutes {
      return false;
    }
    (petitions.shown, petitions.minutes) = (kept, minutes);
    true
  }

  /// Takes the panels that say that all went well off the screen, once the user leaves it.
  pub(crate) fn leave_petitions(&mut self) {
    for petition in &self.approvals.petitions.shown {
      if matches!(petition.step, PetitionStep::Ended(PetitionEnd::Approved { .. })) {
        self.monitor.dismiss_petition(&petition.host);
      }
    }
    self.follow_petitions();
  }

  /// The other hosts that approved the key that Mako has now.
  pub(super) fn others_approved(&self, name: &str) -> Vec<String> {
    let hosts = self.hosts.iter().map(HostState::host);
    let others = hosts.filter(|host| host.approval().is_some() && host.name() != name);
    others.map(|host| host.name().clone()).collect()
  }

  pub(crate) fn petition_panels(&self, window: &Window, cx: &Context<Self>) -> Vec<Div> {
    let shown = self.approvals.petitions.shown.iter();
    shown
      .map(|petition| self.petition_panel(petition, window, cx))
      .collect()
  }

  /// Shows the panel of a request, from wherever the user is.
  pub(super) fn show_petition(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
    if self.screen != Screen::Servers {
      self.go(Screen::Servers, window, cx);
    }
    self.approvals.petitions.called = Some(host.to_owned());
    self.scroll.set_offset(gpui_kit::point(px(0.0), px(0.0)));
    cx.notify();
  }

  fn answer_petition(&mut self, host: &str, has_matched: bool, cx: &mut Context<Self>) {
    if has_matched
      && !self
        .approvals
        .petitions
        .panel(host)
        .is_some_and(|panel| panel.is_ticked)
    {
      return;
    }
    let mut shown = self.approvals.petitions.shown.iter_mut();
    if let Some(petition) = shown.find(|petition| petition.host == host)
      && has_matched
    {
      petition.step = PetitionStep::Checking;
    }
    cx.notify();
    let (monitor, host) = (self.monitor.clone(), host.to_owned());
    let settling = cx
      .background_executor()
      .spawn(async move { monitor.settle_petition(&host, has_matched) });
    cx.spawn(async move |this, cx| {
      settling.await;
      let _ = this.update(cx, |this, cx| {
        this.settings = this.monitor.settings();
        this.follow_agents(cx);
        cx.notify();
      });
    })
    .detach();
  }

  /// A button of a panel.
  fn petition_button(
    &self,
    host: &str,
    act: Act,
    label: &'static str,
    is_on: bool,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let owner = host.to_owned();
    button(
      SharedString::from(format!("petition {}: {host}", act.id())),
      match act {
        Act::Copy => SharedString::from(format!("Copy the command {COMMAND}")),
        _ => SharedString::from(format!("{label}, {host}")),
      },
      palette,
    )
    .when(act.is_main(), |button| button.border_color(palette.accent))
    .when(!is_on, |button| palette.disabled(button.cursor_default(), 0.45))
    .when(is_on, |button| {
      button.on_click(cx.listener(move |this, _, window, cx| {
        match act {
          Act::Again => this.ask_approval(&owner, false, window, cx),
          Act::Cancel => this.monitor.cancel_petition(&owner),
          Act::Copy => {
            cx.write_to_clipboard(ClipboardItem::new_string(COMMAND.into()));
            if let Some(panel) = this.approvals.petitions.panel_mut(&owner) {
              panel.is_copied = true;
            }
          }
          Act::Dismiss => this.monitor.dismiss_petition(&owner),
          Act::No => this.answer_petition(&owner, false, cx),
          Act::Replace => this.ask_approval(&owner, true, window, cx),
          Act::Yes => return this.answer_petition(&owner, true, cx),
        }
        this.follow_agents(cx);
        cx.notify();
      }))
    })
    .max_w_full()
    .whitespace_normal()
    .h_auto()
    .min_h(px(44.0 * self.text_scale.max(1.0)))
    .child(label)
    .a11y_disabled(!is_on)
    .test_support()
  }

  fn petition_code(&self, petition: &Petition, code: Code, window: &Window) -> Div {
    let palette = &self.palette;
    let code = code.to_string();
    let size = f32::from(window.viewport_size().width * 0.064).clamp(26.0, 43.0);
    let spoken: Vec<String> = code.chars().filter(|c| *c != '-').map(String::from).collect();
    let time = time_left(petition).map(|minutes| match minutes {
      0 => ("Less than a minute left".to_owned(), palette.warn),
      1 => ("Waits 1 more minute".to_owned(), palette.muted),
      minutes => (format!("Waits {minutes} more minutes"), palette.muted),
    });
    div()
      .flex()
      .flex_wrap()
      .gap_x(px(28.0))
      .gap_y(px(12.0))
      .items_center()
      .child(
        strong(div())
          .id(SharedString::from(format!("petition code: {}", petition.host)))
          .aria_label(format!("The code: {}", spoken.join(" ")))
          .bg(palette.ground)
          .border_2()
          .border_color(palette.line)
          .flex()
          .gap(px(18.0))
          .line_height(relative(1.2))
          .px(px(18.0))
          .py(px(14.0))
          .role(Role::Image)
          .text_color(palette.strong)
          .text_size(crate::widget::scaled(size))
          .flex_wrap()
          .max_w_full()
          .children(code.split('-').map(|group| {
            let letters = group.chars().map(String::from);
            let space = crate::widget::scaled(size * 0.08);
            div().flex().flex_none().gap(space).children(letters)
          }))
          .test_support(),
      )
      .children(time.map(|(time, color)| {
        div()
          .id(SharedString::from(format!("petition time: {}", petition.host)))
          .aria_label(time.clone())
          .text_color(color)
          .child(time)
          .test_support()
      }))
  }

  /// How a request ended, with what to do then.
  fn petition_end(&self, petition: &Petition, end: &PetitionEnd, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let host = &petition.host;
    let Ending {
      asks_again,
      lines,
      title,
      tone,
    } = Ending::of(petition, end);
    let color = match tone {
      Tone::Bad => palette.bad,
      Tone::Good => palette.good,
      Tone::Quiet => palette.strong,
      Tone::Warn => palette.warn,
    };
    let spoken = lines
      .iter()
      .fold(format!("{title}."), |spoken, line| format!("{spoken} {}", line.text()));
    let state = self.hosts.iter().find(|state| state.host().name() == host);
    let can_ask = state.is_some_and(|state| self.can_ask_approval(state));
    let is_restarting = matches!(
      end,
      PetitionEnd::Request {
        end: RequestEnd::Restarting { .. },
        ..
      }
    );
    let again = if asks_again == Again::Anyway {
      "Ask again anyway"
    } else if is_restarting && !can_ask {
      "Ask again once it is back"
    } else {
      "Ask again"
    };
    let again = (asks_again != Again::No).then(|| self.petition_button(host, Act::Again, again, can_ask, cx));
    let dismiss = self.petition_button(host, Act::Dismiss, "Dismiss", true, cx);
    let buttons = div().flex().flex_wrap().gap(px(8.0));
    div()
      .flex()
      .flex_col()
      .gap(px(12.0))
      .child(
        div()
          .id(SharedString::from(format!("petition end: {host}")))
          .aria_label(spoken)
          .flex()
          .flex_col()
          .gap(px(6.0))
          .items_start()
          .line_height(relative(1.4))
          .role(Role::Alert)
          .when(tone == Tone::Bad, |end| {
            end.border_2().border_color(palette.bad).px(px(14.0)).py(px(12.0))
          })
          .child(
            div()
              .max_w_full()
              .min_w(px(0.0))
              .text_color(color)
              .text_size(palette.text_size(21.0))
              .child(title),
          )
          .children(lines.iter().map(|line| line.draw(palette)))
          .test_support(),
      )
      // The way out comes first where asking again is a bad idea.
      .child(if asks_again == Again::Anyway {
        buttons.child(dismiss).children(again)
      } else {
        buttons.children(again).child(dismiss)
      })
  }

  fn petition_panel(&self, petition: &Petition, window: &Window, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let host = &petition.host;
    let state = self.hosts.iter().find(|state| state.host().name() == host);
    let edge = match &petition.step {
      PetitionStep::Ended(PetitionEnd::KeyDamaged) => palette.accent,
      PetitionStep::Ended(end) => match Ending::of(petition, end).tone {
        Tone::Bad => palette.bad,
        Tone::Good => palette.good,
        Tone::Quiet => palette.line,
        Tone::Warn => palette.warn,
      },
      _ => palette.accent,
    };
    let title = format!("Approval of {host}");
    let places = self.approvals.petitions.panel(host);
    let head = div()
      .flex()
      .flex_wrap()
      .gap_x(px(14.0))
      .gap_y(px(4.0))
      .items_center()
      .child(
        div()
          .flex()
          .gap(px(8.0))
          .items_center()
          .max_w_full()
          .min_w(px(0.0))
          .children(state.map(|state| dot(MEDIUM, palette.gem(state.host().color()))))
          .child(
            div()
              .id(SharedString::from(format!("petition title: {host}")))
              .aria_label(title.clone())
              .focus_visible(Styled::underline)
              .min_w(px(0.0))
              .role(Role::Heading)
              .text_color(palette.strong)
              .text_size(palette.text_size(22.0))
              .test_support()
              .when_some(places, |title, places| title.track_focus(&places.title))
              .child(title),
          ),
      )
      .child(
        div()
          .max_w_full()
          .min_w(px(0.0))
          .text_color(palette.muted)
          .child(petition.address.clone()),
      );
    let cancel = || {
      let cancel = self.petition_button(host, Act::Cancel, "Cancel the request", true, cx);
      div().flex().child(cancel)
    };
    let wait = |line: String| {
      div()
        .id(SharedString::from(format!("petition wait: {host}")))
        .aria_label(line.clone())
        .border_2()
        .border_color(palette.line)
        .border_dashed()
        .line_height(relative(1.4))
        .px(px(12.0))
        .py(px(10.0))
        .role(Role::Status)
        .child(line)
        .test_support()
    };
    let body = div().flex().flex_col().gap(px(12.0)).min_w(px(0.0));
    let body = match &petition.step {
      PetitionStep::Asking => body
        .child(wait(format!(
          "Asking {host} for a code… This takes a moment, 15 seconds at most."
        )))
        .child(cancel()),
      PetitionStep::Checking => body.child(wait(format!("Saving, then checking with {host}… up to 5 seconds."))),
      PetitionStep::Code {
        code, ..
      } => body
        .child(self.petition_code(petition, *code, window))
        .child(self.petition_steps(petition, cx))
        .child(cancel()),
      PetitionStep::Confirmed {
        code, ..
      } => body
        .child(self.petition_code(petition, *code, window))
        .child(self.petition_question(petition, *code, cx))
        .child(cancel()),
      PetitionStep::Ended(PetitionEnd::KeyDamaged) => {
        let others = self.others_approved(host);
        let others = match others.len() {
          0 => "No other host then needs a new approval.".to_owned(),
          1 => format!("{} then needs a new approval too.", others[0]),
          _ => format!("{} then need a new approval too.", others.join(", ")),
        };
        let replace = self.petition_button(host, Act::Replace, "Replace the key and ask", true, cx);
        let dismiss = self.petition_button(host, Act::Dismiss, "Cancel", true, cx);
        body
          .child(wait(format!(
            "Mako’s key in the keyring is damaged. To ask, Mako has to replace it. {others}"
          )))
          .child(div().flex().flex_wrap().gap(px(8.0)).child(replace).child(dismiss))
      }
      PetitionStep::Ended(end) => body.child(self.petition_end(petition, end, cx)),
    };
    panel(palette).border_color(edge).child(
      div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .min_w(px(0.0))
        .px(px(20.0))
        .py(px(16.0))
        .when_some(places, |panel, places| panel.track_focus(&places.focus))
        .child(head)
        .child(body),
    )
  }

  fn petition_question(&self, petition: &Petition, code: Code, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let Petition {
      address,
      host,
      ..
    } = petition;
    let is_ticked = self
      .approvals
      .petitions
      .panel(host)
      .is_some_and(|panel| panel.is_ticked);
    let heard = format!("{host} says that somebody approved a code there.");
    let question = format!(
      "Did you yourself compare the code above with the one that {host} ({address}) showed, see that they matched, and \
       say yes there?"
    );
    let label = format!("I compared both groups of {code} on {host}, and I approved it there.");
    let ring = palette.strong;
    let owner = host.clone();
    let tick = div()
      .id(SharedString::from(format!("petition tick: {host}")))
      .aria_label(label.clone())
      .aria_toggled(toggled(is_ticked))
      .border_2()
      .border_color(palette.panel)
      .cursor_pointer()
      .flex()
      .focus_visible(move |style| style.border_color(ring))
      .gap(px(10.0))
      .items_center()
      .min_h(px(44.0 * self.text_scale.max(1.0)))
      .px(px(6.0))
      .on_click(cx.listener(move |this, _, _, cx| {
        if let Some(panel) = this.approvals.petitions.panel_mut(&owner) {
          panel.is_ticked = !panel.is_ticked;
        }
        cx.notify();
      }))
      .on_mouse_down(gpui_kit::MouseButton::Left, |_, window, _| window.prevent_default())
      .role(Role::CheckBox)
      .tab_index(0)
      .child(
        div()
          .bg(palette.ground)
          .border_2()
          .border_color(palette.line)
          .flex_none()
          .p(px(3.0))
          .size(px(22.0))
          .child(div().size_full().when(is_ticked, |mark| mark.bg(palette.accent))),
      )
      .child(div().flex_1().min_w(px(0.0)).child(label))
      .test_support();
    let no = self.petition_button(host, Act::No, "No, I did not", true, cx);
    let yes = self.petition_button(host, Act::Yes, "Yes, save the approval", is_ticked, cx);
    div()
      .id(SharedString::from(format!("petition question: {host}")))
      .aria_label(format!("{heard} {question}"))
      .border_2()
      .border_color(palette.accent)
      .flex()
      .flex_col()
      .gap(px(10.0))
      .line_height(relative(1.4))
      .min_w(px(0.0))
      .px(px(14.0))
      .py(px(12.0))
      .role(Role::Status)
      .child(div().text_color(palette.strong).child(heard))
      .child(question)
      .child(tick)
      .child(div().flex().flex_wrap().gap(px(8.0)).child(no).child(yes))
      .test_support()
  }

  /// The three steps at the host.
  fn petition_steps(&self, petition: &Petition, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let Petition {
      host,
      name,
      ..
    } = petition;
    let is_copied = self
      .approvals
      .petitions
      .panel(host)
      .is_some_and(|panel| panel.is_copied);
    let copy = self.petition_button(host, Act::Copy, if is_copied { "Copied" } else { "Copy" }, true, cx);
    let step = |number: &'static str, content: Div| {
      div()
        .flex()
        .gap(px(8.0))
        .child(div().flex_none().child(number))
        .child(content.flex_1().min_w(px(0.0)))
    };
    let run = div()
      .flex()
      .flex_col()
      .gap(px(6.0))
      .child(format!("Go to {host}, in a terminal, and run:"))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(8.0))
          .items_center()
          .child(
            div()
              .bg(palette.ground)
              .border_2()
              .border_color(palette.grid)
              .px(px(10.0))
              .py(px(8.0))
              .child(COMMAND),
          )
          .child(copy),
      )
      .child(div().text_color(palette.muted).text_size(palette.text_size(18.0)).child(
        "An agent with a folder of its own needs --state and that folder. The command says so when it finds no agent.",
      ));
    div()
      .flex()
      .flex_col()
      .gap(px(8.0))
      .line_height(relative(1.4))
      .child(step("1.", run))
      .child(step(
        "2.",
        div().child(format!(
          "It shows a code and the name “{name}” for this Mako. Compare its code with the one above, group by group."
        )),
      ))
      .child(step(
        "3.",
        div().child(
          "If both groups match, say yes there. Mako hears it at once. If they differ, say no: somebody may be in \
           between.",
        ),
      ))
  }
}

/// What the window keeps for one panel.
struct Panel {
  focus: FocusHandle,
  host: String,
  is_copied: bool,
  /// Whether the user says that they compared the codes.
  is_ticked: bool,
  stage: Stage,
  title: FocusHandle,
}

impl Panel {
  fn new(host: &str, stage: Stage, cx: &mut Context<Mako>) -> Self {
    Self {
      focus: cx.focus_handle(),
      host: host.to_owned(),
      is_copied: false,
      is_ticked: false,
      stage,
      // The next press of Tab goes on from here, and none stops here.
      title: cx.focus_handle().tab_index(0).tab_stop(false),
    }
  }
}

/// The requests as they show, which follow the monitor.
#[derive(Default)]
pub struct Petitions {
  /// The host whose panel the keyboard goes to, wherever it is.
  called: Option<String>,
  /// The minutes that each request still waits, as the screen shows them.
  minutes: Vec<Option<i64>>,
  panels: Vec<Panel>,
  shown: Vec<Petition>,
}

impl Petitions {
  /// Gives each panel its places for the keyboard, and moves it to the title when the panel asks or ends something. It
  /// returns the panel that has the keyboard, by its host, and the title of that panel if it is still there.
  pub fn prepare(
    &mut self,
    rest: &FocusHandle,
    window: &mut Window,
    cx: &mut Context<Mako>,
  ) -> Option<(String, Option<FocusHandle>)> {
    let held = self
      .panels
      .iter()
      .find(|panel| panel.focus.contains_focused(window, cx));
    let held = held.map(|panel| panel.host.clone());
    let shown = &self.shown;
    self
      .panels
      .retain(|panel| shown.iter().any(|petition| petition.host == panel.host));
    for petition in shown {
      let stage = Stage::of(&petition.step);
      let at = self.panels.iter().position(|panel| panel.host == petition.host);
      let at = at.unwrap_or_else(|| {
        self.panels.push(Panel::new(&petition.host, stage, cx));
        self.panels.len() - 1
      });
      let panel = &mut self.panels[at];
      if panel.stage != stage {
        panel.stage = stage;
        panel.is_ticked = false;
        panel.is_copied = false;
        // It takes the keyboard from nobody who types elsewhere, such as in the form.
        let is_free = held.as_ref() == Some(&panel.host) || rest.is_focused(window);
        if matches!(stage, Stage::Ended | Stage::Question) && is_free {
          window.focus(&panel.title, cx);
        }
      }
      if self.called.as_ref() == Some(&panel.host) {
        window.focus(&panel.title, cx);
        self.called = None;
      }
    }
    held.map(|host| {
      let title = self.panel(&host).map(|panel| panel.title.clone());
      (host, title)
    })
  }

  /// The request for a host that has not ended.
  pub fn running(&self, host: &str) -> bool {
    let mut shown = self.shown.iter();
    shown.any(|petition| petition.host == host && !matches!(petition.step, PetitionStep::Ended(_)))
  }

  fn panel(&self, host: &str) -> Option<&Panel> {
    self.panels.iter().find(|panel| panel.host == host)
  }

  fn panel_mut(&mut self, host: &str) -> Option<&mut Panel> {
    self.panels.iter_mut().find(|panel| panel.host == host)
  }

  #[cfg(test)]
  pub fn show(&mut self, petitions: Vec<Petition>) {
    self.shown = petitions;
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
  Asking,
  Checking,
  Code,
  Ended,
  Question,
}

impl Stage {
  const fn of(step: &PetitionStep) -> Self {
    match step {
      PetitionStep::Asking => Self::Asking,
      PetitionStep::Checking => Self::Checking,
      PetitionStep::Code {
        ..
      } => Self::Code,
      PetitionStep::Confirmed {
        ..
      } => Self::Question,
      PetitionStep::Ended(_) => Self::Ended,
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tone {
  Bad,
  Good,
  Quiet,
  Warn,
}

/// Whether the agent of a host is there and stays for now.
pub(super) fn is_reached(host: &HostState) -> bool {
  host.is_online() && !host.agent().as_ref().is_some_and(Agent::is_updating)
}

/// The whole minutes that a request still waits, or nothing when it does not wait for the host.
fn time_left(petition: &Petition) -> Option<i64> {
  match petition.step {
    PetitionStep::Code {
      deadline, ..
    } => Some((deadline - mako_model::now()).max(0) / MINUTE_MS),
    _ => None,
  }
}
