//! Gives up the approval of an agent, and removes a host without hiding what stays on it.

use std::collections::HashMap;

use gpui_kit::{Context, Window};
use mako_config::SourceType;
use mako_model::ApprovalId;
use mako_monitor::{
  Agent, Approval, Details, Error, GiveUpEnd, HostState, LostApproval, Removal, SeenApproval, Status,
};

use super::{
  approval::{Control, Line, Place},
  petition::is_reached,
};
use crate::app::Mako;

/// What a removal does with the approval of a host.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Effect {
  /// Mako tells the agent, unless the user wants to leave the approval.
  GivesUp(ApprovalId),
  /// There is nothing to leave behind.
  Plain,
  /// These other hosts in the list are the same agent, and go on using the approval.
  Shared(Vec<String>),
  /// The approval stays on the host.
  Stays(ApprovalId),
}

/// What the user does to give up approvals and to remove hosts.
#[derive(Default)]
pub struct GiveUps {
  /// The approved host that Mako could not remove.
  failed: Option<String>,
  /// How far giving up is, by host and for one approval of it.
  giving: HashMap<String, (ApprovalId, Step)>,
  removing: Option<Removing>,
}

impl GiveUps {
  /// Whether Mako could not remove this host.
  pub fn has_failed(&self, host: &str) -> bool {
    self.failed.as_deref() == Some(host)
  }

  pub fn is_removing(&self, host: &str) -> bool {
    self.removing.as_ref().is_some_and(|removing| removing.host == host)
  }

  /// Drops the questions, and also the results when the user has seen them.
  pub fn leave(&mut self, was_shown: bool) {
    self.failed = None;
    self.removing = None;
    self.giving.retain(|_, (_, step)| match step {
      Step::Asking => false,
      Step::Ended(_) => !was_shown,
      Step::Telling => true,
    });
  }

  /// Closes what the box of this host asks or says. It returns whether there was anything.
  pub fn put_away(&mut self, host: &str) -> bool {
    let has_failed = self.failed.take_if(|failed| failed == host).is_some();
    let was_removing = self.removing.take_if(|removing| removing.host == host).is_some();
    let step = self.giving.get(host).map(|(_, step)| step);
    let has_step = step.is_some_and(|step| *step != Step::Telling);
    if has_step {
      self.giving.remove(host);
    }
    has_failed || was_removing || has_step
  }
}

impl Mako {
  /// Shows the question whether to give up the approval of a host.
  pub(crate) fn ask_to_give_up(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
    let Some(id) = self.approval_id(name) else {
      return;
    };
    let give_ups = &mut self.approvals.give_ups;
    give_ups.put_away(name);
    give_ups.giving.insert(name.to_owned(), (id, Step::Asking));
    self.approvals.focus_details(name, window, cx);
    cx.notify();
  }

  /// Tells the agent of a host to take this Mako off its list.
  pub(super) fn give_up_approval(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
    let Some(id) = self.approval_id(name) else {
      return;
    };
    let told = (id, Step::Telling);
    let giving = &mut self.approvals.give_ups.giving;
    if giving.insert(name.to_owned(), told.clone()).as_ref() == Some(&told) {
      return;
    }
    self.approvals.focus_details(name, window, cx);
    cx.notify();
    let (monitor, name, host) = (self.monitor.clone(), name.to_owned(), name.to_owned());
    let telling = cx
      .background_executor()
      .spawn(async move { monitor.give_up_approval(&host, id) });
    cx.spawn_in(window, async move |this, cx| {
      let end = telling.await;
      let _ = this.update_in(cx, |this, window, cx| {
        let giving = &mut this.approvals.give_ups.giving;
        if giving.get(&name) == Some(&told) {
          if end == GiveUpEnd::Gone {
            giving.remove(&name);
            this.approvals.leave_details(&name, window, cx);
          } else {
            giving.insert(name, (id, Step::Ended(end)));
          }
        }
        this.settings = this.monitor.settings();
        this.show_hosts();
        this.follow_agents(cx);
        cx.notify();
      });
    })
    .detach();
  }

  /// What the box says in place of its usual words, while the user removes the host or gives up its approval.
  pub(super) fn give_up_words(&self, place: Place, host: &HostState) -> Option<(Vec<Line>, Vec<Control>)> {
    let name = host.host().name();
    let removing = self.approvals.give_ups.removing.as_ref();
    if let Some(removing) = removing.filter(|removing| place == Place::Servers && removing.host == *name) {
      return self.removal_words(host, removing.has_changed);
    }
    let (id, step) = self.approvals.give_ups.giving.get(name)?;
    let approval = host.approval()?;
    if host.host().approval().is_none_or(|known| known.id != *id) {
      return None;
    }
    let is_unlisted = approval == Approval::Lost(LostApproval::NotListed);
    let is_lost = matches!(approval, Approval::Lost(_));
    let again = |is_on| {
      vec![
        Control::GiveUpNow {
          is_again: true,
          is_on,
        },
        Control::Close,
      ]
    };
    match step {
      Step::Asking if can_give_up(host) => {
        let after = if host.details() == Some(Details::Unguarded) {
          "Until its agent is updated, this host goes on to show everything. After that it shows the basics only."
        } else {
          "This host then shows this Mako the basics only, and takes no update from it."
        };
        let mut lines = vec![Line::Text(format!(
          "Give up the approval of {name}? {after} You can ask again later."
        ))];
        let others = self.monitor.same_agent(name);
        if !others.is_empty() {
          let lose = if others.len() == 1 { "loses" } else { "lose" };
          let others = same_agent_words(&others);
          lines.push(Line::Text(format!("{others}, and {lose} the approval too.")));
        }
        let confirm = Control::GiveUpNow {
          is_again: false,
          is_on: true,
        };
        Some((lines, vec![confirm, Control::Keep]))
      }
      Step::Ended(GiveUpEnd::NoAnswer) if !is_lost => {
        let line = format!(
          "{name} did not answer within 5 seconds. The approval may be gone or not. Mako shows what the agent says at \
           its next connection."
        );
        Some((vec![Line::Warning(line)], again(can_give_up(host))))
      }
      Step::Ended(GiveUpEnd::NotForgotten(reason)) if is_unlisted => {
        let line = format!(
          "{name} took this Mako off its list, but Mako could not save that. Mako uses the approval no more. Forget it \
           to clear it here."
        );
        let lines = vec![Line::Warning(line), Line::Quiet(reason.clone())];
        Some((lines, vec![Control::ForgetNow]))
      }
      Step::Ended(GiveUpEnd::NotPossible) if !is_lost => {
        let line = format!("Mako could not tell {name}, so nothing changed.");
        Some((vec![Line::Warning(line)], again(can_give_up(host))))
      }
      Step::Ended(GiveUpEnd::NotSaved(reason)) if is_unlisted => {
        let line = format!(
          "{name} took this Mako off its list, but could not save that. The approval would come back when the agent \
           restarts."
        );
        let reason = reason.as_ref();
        let reason = reason.map(|reason| Line::Quiet(format!("The agent says: “{reason}”")));
        let lines = [Line::Warning(line)].into_iter().chain(reason).collect();
        Some((lines, again(is_reached(host))))
      }
      Step::Telling => {
        let line = format!("Telling {name} to take this Mako off its list…");
        let control = Control::GiveUp {
          is_on: false,
        };
        Some((vec![Line::Quiet(line)], vec![control]))
      }
      Step::Asking | Step::Ended(_) => None,
    }
  }

  /// Removes a host once the user has pressed twice. The second press does only what the question said. When it would do
  /// something else by then, it does nothing, and the question changes.
  pub(super) fn remove_host(&mut self, name: &str, gives_up: bool, window: &mut Window, cx: &mut Context<Self>) {
    cx.notify();
    let removing = &mut self.approvals.give_ups.removing;
    let Some(asked) = removing.take_if(|asked| asked.host == name) else {
      let host = self.hosts.iter().find(|host| host.host().name() == name);
      let effect = host.map_or(Effect::Plain, |host| self.removal_effect(host));
      self.approvals.give_ups.put_away(name);
      self.approvals.give_ups.removing = Some(Removing {
        effect,
        has_changed: false,
        host: name.to_owned(),
      });
      return;
    };
    // The screen can be behind, such as while Mako is paused.
    let hosts = self.monitor.hosts();
    let Some(host) = hosts.iter().find(|host| host.host().name() == name) else {
      self.refresh(cx);
      return;
    };
    let effect = self.removal_effect(host);
    if effect != asked.effect {
      self.ask_anew(name, cx);
      return;
    }
    if self.servers.form.editing.as_deref() == Some(name) {
      self.close_form(window, cx);
    }
    let gives_up = gives_up && matches!(effect, Effect::GivesUp(_));
    let seen = SeenApproval::of(host);
    let (monitor, name, owner) = (self.monitor.clone(), name.to_owned(), name.to_owned());
    let removal = cx
      .background_executor()
      .spawn(async move { monitor.remove_approved_host(&owner, &seen, gives_up) });
    cx.spawn(async move |this, cx| {
      let result = removal.await;
      let _ = this.update(cx, |this, cx| {
        match result {
          Ok(Removal {
            keyring,
            left: Some(key),
          }) => {
            let error = keyring.map(|error| format!("Mako could not delete its own copy of this key: {error}"));
            this.servers.key_notices.add(key, error);
          }
          Ok(Removal {
            keyring: Some(error), ..
          }) => this.error = Some(format!("The host is gone, but its token is still in the keyring: {error}").into()),
          Ok(_) => {}
          Err(Error::ApprovalChanged(_)) => return this.ask_anew(&name, cx),
          Err(error) => {
            this.error = Some(format!("The host was not removed: {error}").into());
            this.approvals.give_ups.failed = (effect != Effect::Plain).then_some(name);
          }
        }
        this.settings = this.monitor.settings();
        this.show_hosts();
        this.refresh(cx);
      });
    })
    .detach();
  }

  /// What the form says when another source leaves the approval on the host.
  pub(super) fn source_words(&self) -> Option<String> {
    let form = &self.servers.form;
    let editing = form.editing.as_ref();
    let name = editing.filter(|_| form.source != SourceType::Agent)?;
    let host = self.hosts.iter().find(|host| host.host().name() == name)?;
    let more = match self.removal_effect(host) {
      Effect::GivesUp(_) => "To give it up first: Cancel, then press “Give up approval” in its row.".to_owned(),
      Effect::Plain | Effect::Shared(_) => return None,
      Effect::Stays(id) => format!("To end it, run on the host: mako-agent revoke {id}"),
    };
    Some(format!(
      "{name} approved this Mako. With another source the approval stays on the host, and Mako can no longer give it \
       up. {more}"
    ))
  }

  /// What the box says after its usual words when Mako cannot give up the approval, or could not remove the host.
  pub(super) fn stay_words(&self, place: Place, host: &HostState) -> Vec<Line> {
    let name = host.host().name();
    let mut lines = Vec::new();
    let has_command = match host.approval() {
      // The words for a key that is gone have the command already.
      Some(Approval::Lost(LostApproval::AnotherKey | LostApproval::NoKey)) => true,
      // The agent says in a moment how the approval stands.
      Some(Approval::NotKnown) => is_reached(host),
      _ => can_give_up(host),
    };
    if !has_command && let Some(id) = left_id(host) {
      lines.push(Line::Text(format!(
        "Mako cannot give this approval up from here, since {}. To end it, run on the host:",
        why_it_stays(host)
      )));
      lines.push(Line::Command(format!("mako-agent revoke {id}")));
    }
    if place == Place::Servers && self.approvals.give_ups.has_failed(name) {
      lines.push(Line::Warning(format!(
        "Mako could not remove {name}: its settings could not be saved. The host stays, with its approval, and nothing \
         went to the agent."
      )));
    }
    lines
  }

  fn approval_id(&self, name: &str) -> Option<ApprovalId> {
    let host = self.hosts.iter().find(|host| host.host().name() == name)?;
    host.host().approval().map(|known| known.id)
  }

  /// Shows what a removal does now, after that changed while the user looked.
  fn ask_anew(&mut self, name: &str, cx: &mut Context<Self>) {
    self.refresh(cx);
    let host = self.hosts.iter().find(|host| host.host().name() == name);
    self.approvals.give_ups.removing = host.map(|host| Removing {
      effect: self.removal_effect(host),
      has_changed: true,
      host: name.to_owned(),
    });
  }

  fn removal_effect(&self, host: &HostState) -> Effect {
    let Some(id) = left_id(host) else {
      return Effect::Plain;
    };
    let others = self.monitor.same_agent(host.host().name());
    if !others.is_empty() {
      Effect::Shared(others)
    } else if can_give_up(host) {
      Effect::GivesUp(id)
    } else {
      Effect::Stays(id)
    }
  }

  fn removal_words(&self, host: &HostState, has_changed: bool) -> Option<(Vec<Line>, Vec<Control>)> {
    let name = host.host().name();
    let effect = self.removal_effect(host);
    if effect == Effect::Plain && !has_changed {
      return None;
    }
    let mut lines = Vec::new();
    if has_changed {
      lines.push(Line::Warning(
        "This changed while you looked, so “Confirm” did nothing. Read it again and choose.".into(),
      ));
    }
    let mut controls = vec![Control::KeepHost];
    match effect {
      Effect::GivesUp(_) => {
        lines.push(Line::Text(format!(
          "Remove {name}? “Confirm” removes it and gives up its approval: Mako tells the agent to take this Mako off \
           its list."
        )));
        controls.insert(0, Control::RemoveOnly);
      }
      Effect::Plain => lines.push(Line::Text(format!(
        "Remove {name}? “Confirm” removes it. Mako knows of no approval that stays on the host."
      ))),
      Effect::Shared(others) => {
        let keep = if others.len() == 1 { "keeps" } else { "keep" };
        lines.push(Line::Text(format!(
          "Remove {name}? “Confirm” removes it. {} and {keep} using the approval, so Mako leaves it on the host.",
          same_agent_words(&others)
        )));
      }
      Effect::Stays(id) => {
        lines.push(Line::Text(format!(
          "Remove {name}? Its approval stays on the host, since {} and Mako cannot tell it. To end it there, run on \
           the host:",
          why_it_stays(host)
        )));
        lines.push(Line::Command(format!("mako-agent revoke {id}")));
      }
    }
    Some((lines, controls))
  }
}

/// A removal that the user has to confirm.
struct Removing {
  /// What the removal did when the question first showed.
  effect: Effect,
  /// Whether a press did nothing, since the effect was another one by then.
  has_changed: bool,
  host: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Step {
  Asking,
  Ended(GiveUpEnd),
  Telling,
}

/// Whether Mako can tell the agent of this host now that it needs the approval no more.
pub(super) fn can_give_up(host: &HostState) -> bool {
  host.approval() == Some(Approval::Approved) && is_reached(host)
}

/// The approval that is, or may be, on the list of the host.
fn left_id(host: &HostState) -> Option<ApprovalId> {
  let is_gone = host.approval()? == Approval::Lost(LostApproval::NotListed) && !host.is_unsaved();
  host.host().approval().filter(|_| !is_gone).map(|known| known.id)
}

pub(super) fn same_agent_words(others: &[String]) -> String {
  let names = others.join(", ");
  if others.len() == 1 {
    format!("{names} is the same agent under another name")
  } else {
    format!("{names} are the same agent under other names")
  }
}

/// Why Mako cannot give up an approval now.
fn why_it_stays(host: &HostState) -> &'static str {
  match host.approval() {
    Some(Approval::Lost(lost)) => match lost {
      LostApproval::AnotherKey => "Mako has another key now",
      LostApproval::CertificateChanged {
        ..
      } => "its certificate changed",
      LostApproval::DamagedKey => "Mako’s key is damaged",
      LostApproval::KeyringLocked(_) => "the keyring is locked",
      LostApproval::NoKey => "Mako’s key is gone",
      LostApproval::NotListed => "the agent could not save that it took this Mako off its list",
      LostApproval::OldAgent => "the agent is too old",
      LostApproval::OldTls => "the connection uses a TLS older than 1.3",
      LostApproval::Unavailable => "the agent cannot offer approval now",
    },
    _ if matches!(host.status(), Status::Restarting(_)) => "the host restarts",
    _ if !host.is_online() => "the host is offline",
    _ if host.agent().as_ref().is_some_and(Agent::is_updating) => "its agent updates now",
    _ => "Mako has not heard from it yet",
  }
}
