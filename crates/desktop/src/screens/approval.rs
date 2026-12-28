//! What Mako says about its approval on the agent of a host, in the same words on Servers and on the page of the host.

use std::collections::{HashMap, HashSet};

use gpui_kit::{
  Context, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Rgba, Role, SharedString, Stateful,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, div, prelude::FluentBuilder, px, relative,
};
use mako_monitor::{Agent, Approval, HostState, LostApproval, Offering};

use super::{agent_update::Press, approval_notices::ApprovalNotices, servers::fingerprint};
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
  /// Where the keyboard goes when the control that has it goes away.
  fallback: Option<FocusHandle>,
  focus: HashMap<String, Focus>,
  /// The lost approval that Mako could not forget, by its host.
  forget_failed: Option<(String, Approval)>,
  /// The lost approval that the user is asked to forget, by its host.
  forgetting: Option<(String, Approval)>,
  pub(super) notices: ApprovalNotices,
  /// The table on Servers, which takes the keyboard when no notice is left.
  table: Option<FocusHandle>,
  /// The hosts whose box the user opened or closed, each with whether the approval was lost then.
  turned: HashSet<(String, bool)>,
}

impl Approvals {
  pub fn leave(&mut self) {
    self.forget_failed = None;
    self.forgetting = None;
    self.turned.clear();
  }

  /// Takes the place for the keyboard after its control has gone.
  pub fn take_fallback(&mut self) -> Option<FocusHandle> {
    self.fallback.take()
  }

  pub const fn table(&self) -> Option<&FocusHandle> {
    self.table.as_ref()
  }
}

/// What the keyboard can be on in a row.
struct Focus {
  details: FocusHandle,
  line: FocusHandle,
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
        .text_size(px(18.0))
        .when(place == Place::Page, |details| {
          details.bg(palette.panel).max_w(px(900.0)).px(px(16.0)).py(px(12.0))
        })
        .when_some(details, |details, focus| details.track_focus(focus))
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
        .test_support(),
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

  /// Gives each agent on the screen its places for the keyboard, and notes where that goes when a control leaves.
  pub(crate) fn prepare_approvals(&mut self, place: Place, window: &Window, cx: &mut Context<Self>) {
    let names: Vec<String> = self.hosts.iter().map(|host| host.host().name().clone()).collect();
    let focus = &mut self.approvals.focus;
    focus.retain(|name, _| names.contains(name));
    for name in names {
      focus.entry(name).or_insert_with(|| Focus {
        details: cx.focus_handle(),
        line: cx.focus_handle().tab_index(0).tab_stop(true),
      });
    }
    let held = focus.values().find(|focus| focus.details.contains_focused(window, cx));
    let held = held.map(|focus| match place {
      Place::Page => self.host_screen.name_focus.clone(),
      Place::Servers => focus.line.clone(),
    });
    let table = self.approvals.table.get_or_insert_with(|| cx.focus_handle()).clone();
    let after = if self.hosts.is_empty() { &self.focus } else { &table };
    let next = self.approvals.notices.prepare(after, window, cx);
    self.approvals.fallback = held.or(next);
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
      Control::Forget {
        is_sure: false,
      } => ("forget", "Forget it", palette.line),
      Control::Forget {
        is_sure: true,
      } => ("forget", "Confirm: forget it", palette.warn),
    };
    button(
      SharedString::from(format!("{}: {id} {name}", place.id())),
      format!("{label}, {name}"),
      palette,
    )
    .border_color(edge)
    .on_click(cx.listener(move |this, _, _, cx| match control {
      Control::Forget {
        ..
      } => this.forget_approval(&owner, cx),
    }))
    .px(px(12.0))
    .text_size(px(18.0))
    .child(label)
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
      .min_h(px(44.0))
      .on_click(cx.listener(move |this, _, _, cx| {
        if !this.approvals.turned.remove(&turned) {
          this.approvals.turned.insert(turned.clone());
        }
        this.approvals.forget_failed = None;
        this.approvals.forgetting = None;
        cx.notify();
      }))
      .px(px(0.0))
      .text_color(ink)
      .text_size(px(18.0))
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
    let is_here = host.is_online() && !host.agent().as_ref().is_some_and(Agent::is_updating);
    let mut view = match &approval {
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
      Approval::Never => View::new(
        Tone::Quiet,
        "Not approved",
        vec![
          "Approval lets this agent know this Mako from any other program. It is optional, and it turns nothing on by \
           itself."
            .into(),
        ],
      ),
    };
    let is_this = |noted: &Option<(String, Approval)>| {
      let noted = noted.as_ref();
      noted.is_some_and(|(host, noted)| host == name && *noted == approval)
    };
    if let Approval::Lost(lost) = &approval
      && !matches!(lost, LostApproval::KeyringLocked(_))
    {
      let is_sure = is_this(&self.approvals.forgetting);
      view.controls.push(Control::Forget {
        is_sure,
      });
      view.question = is_sure.then(|| forget_question(lost, &id));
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
    match place {
      Place::Page => is_lost,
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
          "This host approved the key that Mako had before, and may still list that approval. To take it back, run on \
           the host:"
            .into(),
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
          "If the agent was installed again with an empty folder, this is expected. If not, another computer may answer \
           at this address."
            .into(),
        ];
        match host.offering() {
          Offering::OldAgent => lines.push(Line::Warning(format!(
            "This agent is also too old for approval ({version})."
          ))),
          Offering::Unavailable => lines.push(Line::Warning("This agent also cannot offer approval now.".into())),
          Offering::NotHeard | Offering::Offered => {}
        }
        View::new(Tone::Bad, "Approval on hold: the certificate changed", lines)
      }
      LostApproval::DamagedKey => View::new(
        Tone::Warn,
        "Mako’s key in the keyring is damaged",
        vec!["Mako cannot read its entry in the keyring, so it cannot show this host who it is.".into()],
      ),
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
          "Without it Mako cannot show this host who it is. The host may still list the old approval.".into(),
          "To see and take back the old one, run on the host:".into(),
          Line::Command("mako-agent approvals".into()),
          revoke,
        ],
      ),
      LostApproval::NotListed => View::new(
        Tone::Warn,
        "This host no longer lists this Mako",
        vec!["The approval was taken back at the host, or the host lost its list. Mako cannot tell which.".into()],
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

#[derive(Clone, Copy)]
enum Control {
  Forget { is_sure: bool },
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
  let is_ended = spoken.ends_with(['.', ':', '?', '…']);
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
