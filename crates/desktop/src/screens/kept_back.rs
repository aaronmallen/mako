//! What Mako says where the details of a host would be, while its agent keeps them back.

use gpui_kit::{Context, IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, TestSupportExt};
use mako_model::UpdateOrders;
use mako_monitor::{Agent, Approval, Details, HostState, LostApproval};

use super::Screen;
use crate::{
  app::Mako,
  ui::{
    button, marked,
    notice::{self, Tone, notice},
    wrapping,
  },
};

impl Mako {
  /// The button that asks a host for its approval, or nothing when it keeps nothing back or Mako cannot ask now. An
  /// approval that is lost has its button in the box that says why.
  pub(super) fn approval_button(
    &self,
    place: &'static str,
    host: &HostState,
    cx: &Context<Self>,
  ) -> Option<impl IntoElement + use<>> {
    if !self.offers_approval(host) {
      return None;
    }
    let palette = &self.palette;
    let name = host.host().name().clone();
    let label = "Ask for approval";
    let id = SharedString::from(format!("{place}: ask {name}"));
    let button = marked(button(id, format!("{label}, {name}"), palette), palette);
    Some(
      wrapping(button, label, self.text_scale)
        .on_click(cx.listener(move |this, _, window, cx| this.ask_approval(&name, false, window, cx)))
        .test_support(),
    )
  }

  /// The box that counts the hosts that keep this back, with the way to Servers. It has a word for one of them and one
  /// for more.
  pub(super) fn kept_back_box(
    &self,
    id: &'static str,
    names: &[&str],
    (one, more): (&str, &str),
    cx: &Context<Self>,
  ) -> Option<impl IntoElement + use<>> {
    let palette = &self.palette;
    let (others, held): (Vec<&str>, Vec<&str>) = names.iter().partition(|name| {
      let host = self.hosts.iter().find(|host| host.host().name() == **name);
      host.is_some_and(has_other_certificate)
    });
    let title = match (names.len(), others.is_empty()) {
      (0, _) => return None,
      (1, true) => format!("1 host holds its {one} back"),
      (count, true) => format!("{count} hosts hold their {more} back"),
      (1, false) => format!("Mako gets no new {one} from 1 host"),
      (count, false) => format!("Mako gets no new {more} from {count} hosts"),
    };
    let mut body = String::new();
    match &held[..] {
      [] => {}
      [name] => body += &format!("{name} shows that only to a Mako that it approved. "),
      [rest @ .., last] => {
        body += &format!(
          "{} and {last} show those only to a Mako that they approved. ",
          rest.join(", ")
        );
      }
    }
    match &others[..] {
      [] => {}
      [name] => body += &format!("Mako takes no docs from {name}, since its certificate changed. "),
      [rest @ .., last] => {
        body += &format!(
          "Mako takes no docs from {} and {last}, since their certificates changed. ",
          rest.join(", ")
        );
      }
    }
    let servers = button(SharedString::from(format!("{id}-servers")), "Open Servers", palette)
      .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Servers, window, cx)))
      .child("Open Servers")
      .test_support();
    Some(
      notice(
        id,
        Tone::Plain,
        title,
        [format!("{body}What Mako saved before still shows.")],
        palette,
      )
      .role(Role::Status)
      .child(notice::buttons([servers]))
      .test_support(),
    )
  }

  /// Whether a host keeps something back that Mako can ask it for now.
  pub(super) fn offers_approval(&self, host: &HostState) -> bool {
    keeps_back(host) && host.approval() == Some(Approval::Never) && self.can_ask_approval(host)
  }
}

/// Says why a host gives Mako none of these docs.
pub(super) fn docs_title(host: &HostState, what: &str) -> String {
  if has_other_certificate(host) {
    "Mako takes no docs from this agent, since its certificate changed".into()
  } else {
    title(what)
  }
}

/// Whether the agent is not the one that approved this Mako. Then Mako takes and sends nothing more than the basics,
/// whatever the agent would do.
pub(super) fn has_other_certificate(host: &HostState) -> bool {
  matches!(
    host.approval(),
    Some(Approval::Lost(LostApproval::CertificateChanged { .. }))
  )
}

/// Whether the agent of a host keeps all but the basics from this Mako.
pub(super) fn keeps_back(host: &HostState) -> bool {
  host.details() == Some(Details::HeldBack)
}

/// Whether it keeps its docs back. One that does not look at its host has none to keep.
pub(super) fn keeps_docs_back(host: &HostState) -> bool {
  keeps_back(host) && has_docs(host)
}

/// What an approval opens on this host.
pub(super) fn opens(host: &HostState) -> String {
  let docs = if has_docs(host) {
    ", hardware, software, containers, open ports and change log"
  } else {
    ""
  };
  let rest = if host.agent().as_ref().and_then(Agent::orders) == Some(UpdateOrders::Accepted) {
    "readings faster than once a second, and the update of its agent from here"
  } else {
    "and readings faster than once a second"
  };
  format!(
    "Approval opens what this host keeps back: its processes{docs}, {rest}. The basics show without it: CPU, GPU, \
     memory, disk, network, load and temperatures."
  )
}

/// What the agent of a host shows to any Mako, if it guards nothing. One at 26.12.1 takes no orders and asks for a
/// token, so it shows nothing to a stranger.
pub(super) fn shows_to_anyone(host: &HostState) -> Option<&'static str> {
  host.agent().as_ref().and_then(Agent::orders)?;
  let is_open = host.details() == Some(Details::Unguarded);
  is_open.then(|| {
    if has_docs(host) {
      "everything"
    } else {
      "everything but its docs"
    }
  })
}

/// Says what does not show.
pub(super) fn title(what: &str) -> String {
  format!("This host shows its {what} only to a Mako that it approved")
}

/// Why Mako cannot order the update of an agent that keeps its details back.
pub(super) fn why_no_order(host: &HostState) -> &'static str {
  if has_other_certificate(host) {
    "Mako sends no order to an agent with another certificate."
  } else {
    "This agent takes the order to update only from a Mako that it approved."
  }
}

/// Whether the agent looks at its host, as far as Mako knows.
fn has_docs(host: &HostState) -> bool {
  host.agent().as_ref().and_then(Agent::looks) != Some(false)
}
