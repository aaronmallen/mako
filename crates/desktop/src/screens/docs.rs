//! The docs of a host on its page: what it is, what runs on it and what people wrote about it.

mod entries;
mod log;
mod notes;
mod software;

use std::collections::HashSet;

use gpui_kit::{
  AnyElement, App, ClipboardItem, Context, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels,
  Role, SharedString, Stateful, StatefulInteractiveElement, Styled, TestSupportExt, Window, base::SelectableText, div,
  list, prelude::FluentBuilder, px, relative,
};
use log::LogScreen;
use mako_config::{DocsTab, SourceType};
use mako_model::{Part, UpdateOrders, size};
use mako_monitor::{Agent, AgentUpdate, Approval, HostState, Status};
use mako_sources::Stop;
pub use notes::Leave;
use notes::NotesScreen;
use software::Software;

use super::{
  Screen,
  agent_update::is_refused,
  kept_back::{self, has_other_certificate, keeps_docs_back},
};
use crate::{
  app::Mako,
  format, scroll,
  ui::{
    self, button, choice,
    empty::empty,
    link,
    notice::{Tone, buttons, notice},
    row,
    section::{Piece, panel, panel_header, panel_title, piece},
    tabs::{self, Tab, Tabs},
  },
};

/// How many disks or addresses show before the user asks for all.
const FEW: usize = 4;
/// Each tab with its name, in the order of the keys 1 to 3.
const TABS: [(DocsTab, &str); 3] = [
  (DocsTab::Notes, "Notes and facts"),
  (DocsTab::Software, "Software"),
  (DocsTab::Log, "Change log"),
];
/// The width of a window from which the notes and the facts stand side by side.
const TWO_COLUMNS: f32 = 960.0;

/// How the docs of a host look on its page.
pub struct DocsScreen {
  /// The log on the page with the logs of all hosts.
  changes: LogScreen,
  /// The address that was copied last.
  copied: Option<String>,
  pub(crate) from_changes: Option<mako_model::ItemId>,
  /// Whether the page shows the docs in place of the live panels.
  pub(super) is_open: bool,
  log: LogScreen,
  pub(crate) notes: NotesScreen,
  /// The hosts and the facts whose whole list shows.
  open_facts: HashSet<(String, &'static str)>,
  software: Software,
  switch_focus: FocusHandle,
  tabs: Tabs<DocsTab>,
}

impl DocsScreen {
  pub fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    Self {
      changes: LogScreen::new(LogPlace::Changes, window, cx),
      copied: None,
      from_changes: None,
      is_open: false,
      log: LogScreen::new(LogPlace::Host, window, cx),
      notes: NotesScreen::new(cx),
      open_facts: HashSet::new(),
      software: Software::new(window, cx),
      switch_focus: cx.focus_handle().tab_index(0).tab_stop(true),
      tabs: Tabs::new(DocsTab::default(), cx),
    }
  }

  pub(crate) fn clear_visit(&mut self) -> bool {
    self.from_changes.is_some() && self.log.clear_outline()
  }

  pub(crate) fn focus_changes(&self, window: &mut Window, cx: &mut App) {
    self.changes.take_focus(window, cx);
  }

  /// Reads the files anew, as after a change of folder.
  pub fn forget(&mut self) {
    self.changes.forget();
    self.log.forget();
    self.notes.forget();
  }

  /// Whether the user writes notes, or in the log.
  pub const fn is_editing(&self) -> bool {
    self.notes.is_editing() || self.log.is_writing() || self.changes.is_writing()
  }

  /// Whether what shows has too many rows for the page to draw them all.
  pub fn is_long(&self) -> bool {
    self.is_open && matches!(self.tabs.chosen(), DocsTab::Log | DocsTab::Software)
  }

  pub const fn is_open(&self) -> bool {
    self.is_open
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.changes.is_typing(window, cx)
      || self.log.is_typing(window, cx)
      || self.notes.is_typing(window, cx)
      || self.software.is_typing(window, cx)
  }

  /// Goes from the text that the user writes to its buttons. It returns whether the user was in the text.
  pub fn leave_text(&self, window: &mut Window, cx: &mut App) -> bool {
    let is_typing = self.notes.is_typing(window, cx);
    if is_typing {
      window.focus(&self.notes.focus, cx);
    }
    is_typing || self.log.leave_text(window, cx) || self.changes.leave_text(window, cx)
  }

  pub(crate) fn rename_visit(&mut self, host: &str, window: &mut Window, cx: &mut App) {
    self.reset(host, self.is_open, Some(self.tabs.chosen()), window, cx);
  }

  /// Opens the page of a host as it was left.
  pub fn reset(&mut self, host: &str, is_open: bool, tab: Option<DocsTab>, window: &mut Window, cx: &mut App) {
    self.copied = None;
    self.log.open(host, window, cx);
    self.notes.open(host);
    self.software.reset(window, cx);
    self.is_open = is_open;
    let is_known = |tab: &DocsTab| TABS.iter().any(|(known, _)| known == tab);
    self.tabs.open(tab.filter(is_known).unwrap_or_default());
  }

  /// Moves a long page. A positive distance goes down.
  pub fn scroll_by(&self, distance: Pixels) {
    let page = if self.tabs.chosen() == DocsTab::Log {
      self.log.page.state()
    } else {
      self.software.page.state()
    };
    page.scroll_by(distance);
  }

  /// Whether this part of the docs shows.
  pub fn shows(&self, tab: DocsTab) -> bool {
    self.is_open && self.tabs.chosen() == tab
  }

  pub fn stop_search(&self, window: &mut Window, cx: &mut App) {
    self.changes.stop_search(window, cx);
    self.log.stop_search(window, cx);
    self.software.stop_search(window, cx);
  }

  /// The log on this page.
  const fn log_on(&self, at: LogPlace) -> &LogScreen {
    match at {
      LogPlace::Changes => &self.changes,
      LogPlace::Host => &self.log,
    }
  }

  const fn log_on_mut(&mut self, at: LogPlace) -> &mut LogScreen {
    match at {
      LogPlace::Changes => &mut self.changes,
      LogPlace::Host => &mut self.log,
    }
  }

  /// Whether the log on this page offers to take back a delete.
  #[cfg(test)]
  pub const fn can_undo_on(&self, at: LogPlace) -> bool {
    self.log_on(at).undo.is_some()
  }

  /// When Mako last asked for the logs of all hosts, and whether it still reads them.
  #[cfg(test)]
  pub const fn changes_asked(&self) -> Option<(std::time::Instant, bool)> {
    self.changes.asked()
  }

  /// Whether the last read on this page found that a host has no docs yet.
  #[cfg(test)]
  pub fn has_read_no_docs(&self, at: LogPlace) -> bool {
    self.log_on(at).has_read_no_docs()
  }

  #[cfg(test)]
  pub const fn changes_joins(&self) -> usize {
    self.changes.joins
  }

  #[cfg(test)]
  pub fn changes_loaded(&self) -> usize {
    self.changes.page.rows().len()
  }

  /// The entry that the keyboard is on.
  #[cfg(test)]
  pub fn current_change(&self) -> Option<String> {
    self.log.current()
  }

  #[cfg(test)]
  pub fn entry_field(&self) -> Option<gpui_kit::Entity<gpui_kit::base::input::TextareaState>> {
    self.log.field()
  }

  /// The text of the form on this page.
  #[cfg(test)]
  pub fn entry_on(&self, at: LogPlace) -> Option<gpui_kit::Entity<gpui_kit::base::input::TextareaState>> {
    self.log_on(at).field()
  }

  #[cfg(test)]
  pub fn fail_entry(&mut self, problem: mako_docs::Problem) {
    self.log.fail(problem);
  }

  #[cfg(test)]
  pub fn notes_field(&self) -> Option<gpui_kit::Entity<gpui_kit::base::input::TextareaState>> {
    self.notes.field()
  }

  #[cfg(test)]
  pub fn notes_seen(&self) -> Option<String> {
    self.notes.text()
  }

  /// How many folded changes of an entry show.
  #[cfg(test)]
  pub fn open_changes(&self, key: &str) -> Option<usize> {
    self.log.opened(key)
  }
}

/// What the docs of a host say about that host as a whole.
struct DocsState {
  /// The title and the text in the place of what a look gives.
  blank: Option<(String, String)>,
  notice: Option<Notice>,
}

impl DocsState {
  fn blank(title: &str, body: impl Into<String>) -> Self {
    Self {
      blank: Some((title.into(), body.into())),
      notice: None,
    }
  }

  fn none(host: &HostState) -> Self {
    // Mako does not know whether an agent that it cannot reach keeps its docs back.
    let first = if matches!(host.approval(), Some(Approval::Lost(_) | Approval::Never)) {
      " Its agent may have to approve this Mako before that."
    } else {
      ""
    };
    Self::blank(
      "Mako has no facts for this host yet",
      format!("They show here after its first look.{first}"),
    )
  }
}

/// One row of the facts.
struct Fact {
  /// Whether each value has a button that copies it.
  is_copied: bool,
  label: &'static str,
  problem: Option<String>,
  values: Vec<String>,
}

/// The page that a change log stands on. Each has a search, folds, a form and an undo of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LogPlace {
  /// The page with the logs of all hosts.
  Changes,
  /// The page of one host.
  Host,
}

impl Mako {
  /// The two buttons that pick what the page of a host shows.
  pub(super) fn docs_switch(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let choices = [
      ("Live", false, "The live panels of this host. Press d to switch"),
      (
        "Docs",
        true,
        "Notes, facts, software and the change log. Press d to switch",
      ),
    ];
    let buttons = choices.map(|(name, is_docs, hint)| {
      let is_on = self.docs.is_open == is_docs;
      choice(name, name, is_on, palette)
        .on_click(cx.listener(move |this, _, window, cx| this.show_docs(is_docs, window, cx)))
        .tooltip(ui::tooltip(hint, palette))
        .when(is_on, |button| button.track_focus(&self.docs.switch_focus))
        .test_support()
    });
    ui::choices(buttons, false, palette)
      .id("docs-switch")
      .aria_label("What this page shows")
      .flex_none()
      .role(Role::Group)
      .test_support()
  }

  pub(super) fn press_on_docs(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let all = TABS.map(|(tab, _)| tab);
    if let Some(tab) = self.docs.tabs.next(key, &all, window) {
      self.show_tab(tab, window, cx);
      return true;
    }
    if self.docs.tabs.chosen() == DocsTab::Log && self.press_in_log(LogPlace::Host, key, window, cx) {
      return true;
    }
    let next = match key {
      "1" | "2" | "3" => all.get(usize::from(key.as_bytes()[0] - b'1')).copied(),
      "left" | "right" => tabs::next(key, &all, self.docs.tabs.chosen()),
      "/" | "f" if self.docs.tabs.chosen() == DocsTab::Software => {
        self.docs.software.search(window, cx);
        return true;
      }
      "e" if self.docs.tabs.chosen() == DocsTab::Notes => {
        self.edit_notes(window, cx);
        return true;
      }
      _ => return false,
    };
    if let Some(tab) = next {
      self.show_tab(tab, window, cx);
    }
    true
  }

  pub(super) fn render_docs(&self, host: &HostState, window: &Window, cx: &Context<Self>) -> Div {
    let state = self.docs_state(host);
    let is_wide = window.viewport_size().width >= px(TWO_COLUMNS * self.width_scale()) && !self.docs.notes.is_editing();
    let panels = [
      self.notes_panel(host, cx).id("panel-notes").test_support(),
      self.facts_panel(host, &state, cx).id("panel-facts").test_support(),
    ];
    let panels = panels.map(|panel| {
      if is_wide {
        panel.flex_1()
      } else {
        panel.flex_none().w_full()
      }
    });
    self.docs_top(host, &state, cx).child(
      div()
        .flex()
        .gap(ui::gap::SECTION)
        .when(!is_wide, Styled::flex_col)
        .children(panels),
    )
  }

  /// The page of a host whose open part has many rows. It draws only those in view.
  pub(crate) fn render_long_docs(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
    self.prepare_host(name, window, cx);
    let look = self.hosts.iter().find(|host| host.host().name() == name);
    let look = look.and_then(|host| host.look().clone());
    let is_log = self.docs.tabs.chosen() == DocsTab::Log;
    let state = if is_log {
      self
        .docs
        .log
        .page
        .size_for(window, &self.fonts, self.palette.face.custom);
      self.docs.log.follow(cx);
      self.docs.log.page.state().clone()
    } else {
      self
        .docs
        .software
        .page
        .size_for(window, &self.fonts, self.palette.face.custom);
      self.docs.software.follow(look.as_ref(), cx);
      self.docs.software.page.state().clone()
    };
    let draw = {
      let name = name.to_owned();
      cx.processor(move |this, index: usize, _, cx| this.long_docs_item(&name, index, cx))
    };
    div()
      .id("long-docs")
      .relative()
      .size_full()
      .when(is_log, |docs| {
        docs
          .aria_label(format!("Change log of {name}, newest first"))
          .role(Role::Feed)
      })
      .child(list(state.clone(), draw).size_full())
      .child(scroll::page(&state))
      .children(is_log.then(|| self.log_news(LogPlace::Host, cx)).flatten())
      .test_support()
      .into_any_element()
  }

  /// Shows the docs of the open host, or its live panels, and remembers that.
  pub(super) fn show_docs(&mut self, is_open: bool, window: &mut Window, cx: &mut Context<Self>) {
    if self.docs.is_open == is_open || !self.may_leave(Leave::Live, window, cx) {
      return;
    }
    self.docs.is_open = is_open;
    self.show_hosts();
    if is_open && TABS.len() > 1 {
      self.docs.tabs.show(self.docs.tabs.chosen(), window, cx);
    } else {
      window.focus(&self.docs.switch_focus, cx);
    }
    self.remember_docs();
    self.follow_notes(cx);
    self.follow_log(cx);
    cx.notify();
  }

  /// The button that asks for the docs that a host keeps back. They say so in one place at a time.
  fn docs_approval(&self, host: &HostState, cx: &Context<Self>) -> Option<Div> {
    let button = self
      .approval_button("docs", host, cx)
      .filter(|_| keeps_docs_back(host))?;
    Some(buttons([button]))
  }

  fn docs_state(&self, host: &HostState) -> DocsState {
    let agent = host.agent().as_ref();
    let tab = self.docs.tabs.chosen();
    // Each part of the docs says what it lacks.
    let pick = |log: &'static str, notes: &'static str, software: &'static str| match tab {
      DocsTab::Log => log,
      DocsTab::Notes => notes,
      DocsTab::Software => software,
    };
    let notes = pick("", " Notes still work.", "");
    let is_agent = host.host().source() == SourceType::Agent;
    if is_agent && agent.and_then(Agent::looks) == Some(false) {
      return DocsState::blank(
        "Docs are turned off on this host",
        pick(
          "Its agent was started with --no-inventory, so it sends no facts, software or changes. Files already in the \
           docs folder stay as they are.",
          "Its agent was started with --no-inventory, so it sends no facts, software or changes. Notes still work. \
           Files already in the docs folder stay as they are.",
          "Its agent was started with --no-inventory, so it sends no facts, software or changes.",
        ),
      );
    }
    let is_old = agent.is_some_and(|agent| agent.looks().is_none());
    if is_agent && (is_old || is_refused(host)) {
      let has_button = self.agent_notice(host).is_some_and(|notice| notice.press.is_some());
      let takes_orders = agent.and_then(Agent::orders) == Some(UpdateOrders::Accepted);
      let body = if has_button {
        "Update it with the Update button on this page."
      } else if takes_orders {
        "Run mako-agent update on the host."
      } else {
        "It takes no update order from Mako. Run mako-agent update on the host."
      };
      return DocsState::blank("This agent is too old for docs", format!("{body}{notes}"));
    }
    if keeps_docs_back(host) {
      return self.kept_back_docs(host, pick);
    }
    let failure = host.look_failure().as_deref();
    let Some(look) = host.look() else {
      return match (host.status(), failure) {
        (Status::Connected, Some(reason)) => DocsState::blank(
          "The first look failed",
          format!("{} Mako tries again within the hour.", format::sentence(reason)),
        ),
        (Status::Connected, None) => DocsState::blank(
          "Mako is taking its first look at this host",
          pick(
            "The log starts with it.",
            "The facts show here in a moment.",
            "The list shows here in a moment.",
          ),
        ),
        (Status::Restarting(_), _) => DocsState::none(host),
        _ if host.last_seen().is_some() => DocsState::none(host),
        _ => DocsState::blank(
          "Mako has not reached this host yet",
          pick(
            "It found no changes on it.",
            "It has no facts for it. Notes still work.",
            "It has no software list for it.",
          ),
        ),
      };
    };
    let away = |title: String| Notice {
      body: String::new(),
      is_bad: true,
      names_look: true,
      title,
    };
    let notice = match host.status() {
      Status::CertificateChanged {
        ..
      } => Some(away(
        "This host showed a new certificate, so Mako stopped talking to it.".into(),
      )),
      Status::Connected => {
        let facts = look.inventory().facts();
        let has_failed = [
          facts.addresses().failure(),
          facts.computer().failure(),
          facts.cpu().failure(),
          facts.disks().failure(),
          facts.gpus().failure(),
          facts.kernel().failure(),
          facts.memory().failure(),
          facts.system().failure(),
        ];
        let failed = |title: String, body: String| Notice {
          body,
          is_bad: true,
          names_look: false,
          title,
        };
        match failure {
          Some(reason) => Some(failed(
            format!("The last look failed: {}", format::sentence(reason)),
            format!(
              "Mako tries again within the hour. These facts are from the look before, {}.",
              self.looked_at(host)
            ),
          )),
          None if has_failed.iter().any(Option::is_some) => Some(failed(
            "The last look could not read everything.".into(),
            "What it could not read says why. Mako tries again within the hour.".into(),
          )),
          None => None,
        }
      }
      Status::Offline(_) if agent.is_some_and(|agent| *agent.update() == AgentUpdate::NotBack) => {
        Some(away("The agent has not come back after its update.".into()))
      }
      Status::Offline(_) => Some(away("This host is offline.".into())),
      Status::Pending => Some(Notice {
        is_bad: false,
        ..away("Waiting for this host.".into())
      }),
      Status::Restarting(_) => Some(Notice {
        is_bad: false,
        ..away("The agent is restarting.".into())
      }),
      Status::Stopped {
        reason,
        stop,
      } => Some(away(match stop {
        Stop::KeyOwner => {
          "Mako stopped talking to this host, because it needs the name of the account that owns its key.".into()
        }
        Stop::Other => format!("Mako stopped talking to this host: {}", format::sentence(reason)),
        Stop::PlainHttp => "Mako stopped talking to this host, because its address starts with http://.".into(),
      })),
    };
    DocsState {
      blank: None,
      notice,
    }
  }

  fn docs_tabs(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
    let tabs = TABS.map(|(tab, name)| Tab::new(tab, name)).into();
    self
      .docs
      .tabs
      .row("Docs of this host", tabs, Self::show_tab, &self.palette, cx)
  }

  /// The tabs, and the box that says how the host is.
  fn docs_top(&self, host: &HostState, state: &DocsState, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    div()
      .flex()
      .flex_col()
      .gap(ui::gap::SECTION)
      .when(TABS.len() > 1, |docs| docs.child(self.docs_tabs(cx)))
      .children(state.notice.as_ref().map(|state| {
        let last = format!("{} {}", state.body, self.last_look(host));
        let body = if state.names_look { last } else { state.body.clone() };
        let body = body.trim().to_owned();
        let tone = if state.is_bad { Tone::Warning } else { Tone::Plain };
        let label = format!("{} {body}", format::sentence(&state.title));
        notice("docs-notice", tone, state.title.clone(), [body], palette)
          .aria_label(label)
          .role(Role::Status)
          .children(self.docs_approval(host, cx))
          .test_support()
      }))
  }

  fn fact(&self, host: &str, fact: Fact, cx: &Context<Self>) -> Stateful<Div> {
    let palette = &self.palette;
    let label = fact.label;
    let key = (host.to_owned(), label);
    let is_open = self.docs.open_facts.contains(&key);
    let count = fact.values.len();
    let shown = if is_open { count } else { FEW };
    let lines = fact.values.iter().take(shown).enumerate().map(|(index, value)| {
      let id = SharedString::from(format!("{label} {index}"));
      let copy = fact.is_copied.then(|| {
        let is_done = self.docs.copied.as_ref() == Some(value);
        let text = value.clone();
        button(
          SharedString::from(format!("copy {value}")),
          format!("Copy the address {value}"),
          palette,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
          cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
          this.docs.copied = Some(text.clone());
          cx.notify();
        }))
        .child(if is_done { "Copied" } else { "Copy" })
        .test_support()
      });
      div()
        .flex()
        .gap(ui::gap::ROW)
        .items_center()
        .max_w_full()
        .child(div().min_w(px(0.0)).child(SelectableText::new(id, value.clone())))
        .children(copy)
    });
    let spoken = fact.problem.clone().unwrap_or_else(|| fact.values.join(", "));
    div()
      .id(SharedString::from(format!("fact {label}")))
      .aria_label(format!("{label}: {spoken}"))
      .flex()
      .gap(ui::gap::GROUP)
      .px(ui::gap::EDGE)
      .py(ui::gap::ROW)
      .role(Role::Group)
      .child(
        div()
          .flex_none()
          .text_color(palette.muted)
          .w(relative(0.24))
          .min_w(palette.text_width(90.0))
          .max_w_full()
          .child(label),
      )
      .child(
        div()
          .flex()
          .flex_1()
          .flex_col()
          .gap(ui::gap::TIGHT)
          .items_start()
          .min_w(px(0.0))
          .children(
            fact
              .problem
              .map(|problem| div().max_w_full().text_color(palette.warn).child(problem)),
          )
          .children(lines)
          .when(count > FEW, |values| {
            let text = if is_open {
              "Show fewer".to_owned()
            } else {
              format!("Show all {count}")
            };
            values.child(
              link(format!("more {label}"), text, palette)
                .aria_expanded(is_open)
                .on_click(cx.listener(move |this, _, _, cx| {
                  if !this.docs.open_facts.remove(&key) {
                    this.docs.open_facts.insert(key.clone());
                  }
                  cx.notify();
                }))
                .test_support(),
            )
          }),
      )
  }

  fn facts_panel(&self, host: &HostState, state: &DocsState, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let head = panel_header(palette).child(panel_title(None, "Facts", palette));
    if let Some((title, body)) = &state.blank {
      return panel(palette).child(head).child(
        empty("no-facts", title.clone(), body.clone(), palette)
          .children(self.docs_approval(host, cx))
          .test_support(),
      );
    }
    let is_nas = host.host().source() == SourceType::TrueNas;
    let foot = if is_nas {
      "TrueNAS gives its version and hardware. A fact it does not give is left out. No serial numbers are kept."
    } else {
      "A fact the host does not give is left out. No serial numbers are kept."
    };
    let foot = row::hint(foot, palette).px(ui::gap::EDGE).py(ui::gap::ROW);
    let rows = facts(host)
      .into_iter()
      .map(|fact| self.fact(host.host().name(), fact, cx));
    let rows = rows.chain([foot.id("facts-foot")]);
    panel(palette)
      .child(head.child(row::hint(format!("Last looked {}", self.looked_at(host)), palette).ml_auto()))
      .children(row::lined(rows, palette).map(TestSupportExt::test_support))
  }

  /// What the box about a host that is away says of the open tab.
  fn last_look(&self, host: &HostState) -> String {
    let at = self.looked_at(host);
    match self.docs.tabs.chosen() {
      DocsTab::Log => format!("The log ends at the last look, {at}."),
      DocsTab::Notes => format!("These facts are from the last look, {at}."),
      DocsTab::Software => format!("This list is from the last look, {at}."),
    }
  }

  /// The top of a long page, one of its rows, or its foot.
  fn long_docs_item(&self, name: &str, index: usize, cx: &Context<Self>) -> AnyElement {
    let palette = &self.palette;
    let is_log = self.docs.tabs.chosen() == DocsTab::Log;
    let (count, top) = if is_log {
      (self.docs.log.page.rows().len(), self.docs.log.page.top())
    } else {
      (self.docs.software.page.rows().len(), self.docs.software.page.top())
    };
    let frame = |part: Div| {
      div()
        .px(ui::gap::SECTION)
        .w_full()
        .child(div().max_w(px(1312.0)).mx_auto().w_full().child(part))
    };
    if index > count {
      if !is_log && let Some(host) = self.hosts.iter().find(|host| host.host().name() == name) {
        let foot = piece(Piece::Foot, palette).child(self.software_foot(host, cx));
        return div().pb(ui::gap::SECTION).child(frame(foot)).into_any_element();
      }
      return div()
        .pb(ui::gap::SECTION)
        .child(frame(piece(Piece::Foot, palette)))
        .into_any_element();
    }
    if index > 0 {
      let row = if is_log {
        self.log_row(LogPlace::Host, index - 1, cx)
      } else {
        self.software_row(index - 1, cx)
      };
      return frame(piece(Piece::Middle, palette).child(row)).into_any_element();
    }
    let Some(host) = self.hosts.iter().find(|host| host.host().name() == name) else {
      return div()
        .p(ui::gap::SECTION)
        .child(format!("There is no host named {name}."))
        .into_any_element();
    };
    let state = self.docs_state(host);
    let (id, head) = if is_log {
      ("log-top", self.log_head(host, &state, cx))
    } else {
      ("software-top", self.software_head(host, &state, cx))
    };
    let head = piece(Piece::Top, palette).child(head.id(id).test_support());
    div()
      .flex()
      .flex_col()
      .gap(ui::gap::SECTION)
      .pt(ui::gap::SECTION)
      .track_focus(top)
      .w_full()
      .child(
        div().px(ui::gap::SECTION).w_full().child(
          div()
            .flex()
            .flex_col()
            .gap(ui::gap::SECTION)
            .max_w(px(1312.0))
            .mx_auto()
            .w_full()
            .child(self.host_top(host, cx))
            .child(self.docs_top(host, &state, cx)),
        ),
      )
      .child(frame(head))
      .into_any_element()
  }

  /// What the docs of a host say while its agent keeps the new ones back. Those from before still show.
  fn kept_back_docs(
    &self,
    host: &HostState,
    pick: impl Fn(&'static str, &'static str, &'static str) -> &'static str,
  ) -> DocsState {
    let why = self.why_kept_back(host);
    let title = kept_back::docs_title(host, pick("change log", "hardware", "software, containers and ports"));
    if host.look().is_none() {
      let notes = pick("", " Notes still work.", "");
      return DocsState::blank(&title, format!("{why}{notes}"));
    }
    let needs = if has_other_certificate(host) {
      String::new()
    } else {
      format!(
        " {} approval.",
        pick("New entries need", "New ones need", "A new one needs")
      )
    };
    DocsState {
      blank: None,
      notice: Some(Notice {
        body: format!("{}{needs} {why}", self.last_look(host)),
        is_bad: matches!(host.approval(), Some(Approval::Lost(_))),
        names_look: false,
        title,
      }),
    }
  }

  fn looked_at(&self, host: &HostState) -> String {
    let at = host.look().as_ref().map_or(0, |look| look.at());
    format::on_day(at, mako_model::now(), self.settings.clock())
  }

  fn remember_docs(&self) {
    let Screen::Host(name) = &self.screen else {
      return;
    };
    if let Err(error) = self
      .monitor
      .set_docs_tab(name, self.docs.is_open, self.docs.tabs.chosen())
    {
      ::log::warn!("cannot remember the docs of {name}: {error}");
    }
  }

  fn show_tab(&mut self, tab: DocsTab, window: &mut Window, cx: &mut Context<Self>) {
    if self.docs.tabs.chosen() != tab && !self.may_leave(Leave::Tab(tab), window, cx) {
      return;
    }
    let is_new = self.docs.tabs.chosen() != tab;
    self.docs.tabs.show(tab, window, cx);
    if is_new {
      self.remember_docs();
      self.follow_notes(cx);
      self.follow_log(cx);
    }
  }
}

/// The box above the docs of a host that is not as usual.
struct Notice {
  body: String,
  is_bad: bool,
  /// Whether it goes on with the time of the last look.
  names_look: bool,
  title: String,
}

/// The facts that a host gives, and those that could not be read.
fn facts(host: &HostState) -> Vec<Fact> {
  fn row<T>(labels: [&'static str; 2], part: &Part<T>, values: impl Fn(&T) -> Vec<String>) -> Option<Fact> {
    let (values, problem) = match part {
      Part::Failed(reason) | Part::NoAccess(reason) => (
        Vec::new(),
        Some(format!("Could not be read: {}", format::sentence(reason))),
      ),
      Part::Missing | Part::NotOffered => return None,
      Part::Read(value) => (values(value), None),
    };
    (problem.is_some() || !values.is_empty()).then(|| Fact {
      is_copied: false,
      label: labels[usize::from(values.len() != 1)],
      problem,
      values,
    })
  }

  let Some(look) = host.look() else {
    return Vec::new();
  };
  let facts = look.inventory().facts();
  let one = |value: &String| vec![value.clone()];
  let system = if host.host().source() == SourceType::TrueNas {
    "Version"
  } else {
    "System"
  };
  let addresses = row(["Address", "Addresses"], facts.addresses(), Vec::clone);
  let rows = [
    row([system; 2], facts.system(), one),
    row(["Kernel"; 2], facts.kernel(), one),
    row(["Computer"; 2], facts.computer(), one),
    row(["CPU"; 2], facts.cpu(), one),
    row(["Memory"; 2], facts.memory(), |bytes| vec![size(*bytes)]),
    row(["Disk", "Disks"], facts.disks(), |disks| {
      disks.iter().map(ToString::to_string).collect()
    }),
    row(["GPU", "GPUs"], facts.gpus(), Vec::clone),
    addresses.map(|fact| Fact {
      is_copied: true,
      ..fact
    }),
  ];
  rows.into_iter().flatten().collect()
}
