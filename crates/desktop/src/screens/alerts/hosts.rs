//! The hosts of this Mako as the watcher sees them: those that a rule covers, and the rest.

use gpui_kit::{
  Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Rgba, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, div, prelude::FluentBuilder, px, relative,
};
use mako_config::{Clock, Host, SourceType};
use mako_model::{Contact, HostHealth, ItemId, RuleHosts, ShownHost, ShownSource, Watching};
use mako_monitor::Shown;

use crate::{
  app::Mako,
  format,
  palette::Palette,
  screens::Screen,
  widget::{badge, button, heading, panel, panel_header, panel_title},
};

impl Mako {
  pub(super) fn hosts_part(&self, shown: &Shown, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let watching = &*shown.watching;
    let settings = self.monitor.settings();
    let clock = settings.clock();
    let waiting = waiting_hosts(&settings, watching).count();
    let message = match waiting {
      0 => None,
      1 => Some("1 TrueNAS host has no key yet, so the watcher does not know it. Give the key on Servers.".to_owned()),
      n => Some(format!(
        "{n} TrueNAS hosts have no keys yet, so the watcher does not know them. Give the keys on Servers."
      )),
    };
    let watched: Vec<_> = settings
      .hosts()
      .iter()
      .filter_map(|host| {
        let shown = watching.setup.hosts.iter().find(|shown| shown.id() == host.id())?;
        is_covered(watching, host.id()).then(|| (host, state(shown.value(), health(watching, host.id()), clock)))
      })
      .collect();
    let trouble: Vec<_> = watched
      .iter()
      .filter(|(_, state)| state.tone.needs_look())
      .map(|(host, _)| host.name().as_str())
      .collect();
    let reached = watched
      .iter()
      .filter(|(host, _)| health(watching, host.id()).contact == Contact::Connected)
      .count();
    let mut summary = match watched.len() {
      0 => "None. A rule picks the hosts to watch.".to_owned(),
      count => format!("{count} watched, {reached} reached now."),
    };
    match trouble.as_slice() {
      [] => {}
      [name] => summary += &format!(" {name} needs a look."),
      [name, rest @ ..] => summary += &format!(" {name} and {} more need a look.", rest.len()),
    }
    if shown.is_old {
      summary = format!("As of the last contact: {summary}");
    }
    let color = if trouble.is_empty() {
      palette.muted
    } else {
      palette.warn
    };
    let header = panel_header(palette)
      .child(
        panel_title(None, "Hosts", palette)
          .id("hosts-title")
          .aria_label("Hosts")
          .role(Role::Heading)
          .test_support(),
      )
      .child(
        div()
          .flex_auto()
          .line_height(relative(1.4))
          .w(palette.text_width(200.0))
          .min_w(px(0.0))
          .max_w_full()
          .child(
            div()
              .id("hosts-summary")
              .aria_label(summary.clone())
              .role(Role::Status)
              .text_color(color)
              .child(summary)
              .test_support(),
          ),
      );
    let lead = "The watcher reads the hosts of Servers that a rule covers. Add, edit and remove hosts on Servers, and \
                the watcher follows.";
    let lead = div().px(px(20.0)).pt(px(14.0)).child(
      div()
        .id("hosts-lead")
        .aria_label(lead)
        .line_height(relative(1.4))
        .child(lead)
        .test_support(),
    );
    let rows: Vec<_> = watched
      .iter()
      .map(|(host, state)| self.watched_row(host, state, watching, shown.is_old, cx))
      .collect();
    let watched = (!rows.is_empty()).then(|| group("Watched", palette).children(rows));
    let others: Vec<_> = settings
      .hosts()
      .iter()
      .filter_map(|host| {
        let on_watcher = watching.setup.hosts.iter().any(|shown| shown.id() == host.id());
        let why = match host.source() {
          _ if !on_watcher => "Not set up all the way on Servers, so the watcher cannot read it.",
          _ if is_covered(watching, host.id()) => return None,
          _ => "No rule covers it.",
        };
        Some((host, why))
      })
      .enumerate()
      .map(|(index, (host, why))| own_row(index, host, why, palette))
      .collect();
    let others = (!others.is_empty()).then(|| group("Not watched", palette).children(others));
    panel(palette)
      .child(header)
      .child(lead)
      .children(message.map(|text| {
        div().px(px(20.0)).text_size(palette.text_size(18.0)).child(super::said(
          "hosts-waiting",
          text,
          palette.muted,
          Role::Status,
        ))
      }))
      .children(watched)
      .children(others)
  }

  fn watched_row(
    &self,
    host: &Host,
    state: &State,
    watching: &Watching,
    is_old: bool,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let id = host.id();
    let rules = watching
      .setup
      .rules
      .iter()
      .filter(|rule| matches!(rule.value().hosts(), RuleHosts::Some(hosts) if hosts.contains(&id)))
      .count();
    let alerts = watching.alerts.iter().filter(|alert| alert.host == id).count();
    let mut tags = Vec::new();
    match rules {
      0 => {}
      1 => tags.push("1 rule names it".to_owned()),
      count => tags.push(format!("{count} rules name it")),
    }
    match alerts {
      0 => {}
      1 => tags.push("1 open alert".to_owned()),
      count => tags.push(format!("{count} open alerts")),
    }
    let said = [
      vec![host.name().clone(), host.source().to_string(), address(host).to_owned()],
      tags.clone(),
    ]
    .concat();
    let said = format!("{}. {}", said.join(", "), state.text);
    let tags = tags.into_iter().map(|text| tag(text, palette));
    let number = String::from(id);
    let page = host.name().clone();
    let open = button(
      SharedString::from(format!("host-page-{number}")),
      format!("Open the page of {page}"),
      palette,
    )
    .on_click(cx.listener(move |this, _, window, cx| this.go(Screen::Host(page.clone()), window, cx)))
    .child("Open its page")
    .test_support();
    let command = state.command.clone().map(|command| {
      div()
        .id(SharedString::from(format!("host-command-{number}")))
        .max_w_full()
        .aria_label(command.clone())
        .bg(palette.ground)
        .border_1()
        .border_color(palette.grid)
        .px(px(8.0))
        .py(px(4.0))
        .role(Role::Label)
        .self_start()
        .child(command)
        .test_support()
    });
    row(SharedString::from(format!("host-{number}")), said, palette)
      .when(is_old, |row| palette.old(row))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap_x(px(12.0))
          .gap_y(px(4.0))
          .items_center()
          .min_w(px(0.0))
          .child(name(host.name(), palette))
          .child(badge(palette, host.source().to_string(), palette.source(host.source())))
          .child(
            div()
              .min_w(px(0.0))
              .text_color(palette.muted)
              .child(address(host).to_owned()),
          )
          .children(tags),
      )
      .child(div().text_color(state.tone.color(palette)).child(state.text.clone()))
      .children(
        state
          .help
          .clone()
          .map(|help| div().text_color(palette.muted).child(help)),
      )
      .children(command)
      .child(div().flex().pt(px(4.0)).child(open))
  }
}

/// How a host does at the watcher, in words.
#[derive(Debug)]
struct State {
  /// What to type on this computer.
  command: Option<String>,
  help: Option<String>,
  text: String,
  tone: Tone,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tone {
  Bad,
  Good,
  Quiet,
  Warn,
}

impl Tone {
  const fn color(self, palette: &Palette) -> Rgba {
    match self {
      Self::Bad => palette.bad,
      Self::Good => palette.good,
      Self::Quiet => palette.muted,
      Self::Warn => palette.warn,
    }
  }

  /// Whether somebody has to look at the host.
  const fn needs_look(self) -> bool {
    matches!(self, Self::Bad | Self::Warn)
  }
}

pub(super) fn name(name: &str, palette: &Palette) -> Div {
  div().min_w(px(0.0)).text_color(palette.strong).child(name.to_owned())
}

pub(super) fn row<I: Into<ElementId>>(
  id: I,
  said: String,
  palette: &Palette,
) -> impl InteractiveElement + IntoElement + ParentElement + Styled + use<I> {
  div()
    .id(id)
    .aria_label(said)
    .border_b_1()
    .border_color(palette.grid)
    .flex()
    .flex_col()
    .gap(px(4.0))
    .line_height(relative(1.4))
    .min_w(px(0.0))
    .px(px(20.0))
    .py(px(12.0))
    .role(Role::ListItem)
    .test_support()
}

pub(super) fn tag(text: String, palette: &Palette) -> Div {
  div()
    .border_1()
    .border_color(palette.grid)
    .border_dashed()
    .px(px(6.0))
    .text_color(palette.muted)
    .text_size(palette.text_size(17.0))
    .child(text)
}

pub(super) fn waiting_hosts<'a>(
  settings: &'a mako_config::Settings,
  watching: &'a Watching,
) -> impl Iterator<Item = &'a Host> {
  settings.hosts().iter().filter(|host| {
    host.source() == SourceType::TrueNas
      && settings.waiting().keys.contains(&host.id())
      && !watching.setup.hosts.iter().any(|item| item.id() == host.id())
  })
}

/// Where a host of this Mako is, in words.
fn address(host: &Host) -> &str {
  if host.source() == SourceType::Local {
    "this computer"
  } else {
    host.address()
  }
}

fn group(title: &'static str, palette: &Palette) -> Div {
  div().flex().flex_col().child(
    div()
      .pb(px(4.0))
      .pt(px(14.0))
      .px(px(20.0))
      .child(heading(title, 11.0, palette)),
  )
}

fn health(watching: &Watching, id: ItemId) -> HostHealth {
  let health = watching.hosts.iter().find(|host| host.host == id);
  health.map(|host| host.health).unwrap_or_default()
}

fn is_covered(watching: &Watching, id: ItemId) -> bool {
  watching.covered().any(|host| host.id() == id)
}

/// A host of this Mako that the watcher does not watch, and why.
fn own_row(index: usize, host: &Host, why: &str, palette: &Palette) -> impl IntoElement + use<> {
  let address = address(host);
  let said = format!("{}, {}, {address}. {why}", host.name(), host.source());
  row(SharedString::from(format!("own-host-{index}")), said, palette)
    .child(
      div()
        .flex()
        .flex_wrap()
        .gap_x(px(12.0))
        .gap_y(px(4.0))
        .items_center()
        .min_w(px(0.0))
        .child(name(host.name(), palette))
        .child(badge(palette, host.source().to_string(), palette.source(host.source())))
        .child(div().min_w(px(0.0)).text_color(palette.muted).child(address.to_owned())),
    )
    .child(div().text_color(palette.muted).child(why.to_owned()))
}

/// The command that makes SSH forget the key of a host.
fn ssh_forget(address: &str) -> String {
  let host = address.rsplit_once('@').map_or(address, |(_, host)| host);
  let is_plain = host.parse::<std::net::Ipv6Addr>().is_ok();
  let host = match host.rsplit_once(':').filter(|_| !is_plain) {
    Some((host, "22")) => host.trim_matches(['[', ']']).to_owned(),
    // SSH keeps a host at another port under a name with brackets.
    Some((host, port)) if port.parse::<u16>().is_ok() => format!("'[{}]:{port}'", host.trim_matches(['[', ']'])),
    _ => host.trim_matches(['[', ']']).to_owned(),
  };
  format!("ssh-keygen -R {host}")
}

/// How a host does at the watcher, and what to do about it.
fn state(host: &ShownHost, health: HostHealth, clock: &Clock) -> State {
  let words = |tone, text: String, help: &str| State {
    command: None,
    help: (!help.is_empty()).then(|| help.to_owned()),
    text,
    tone,
  };
  if matches!(
    host.source(),
    ShownSource::TrueNas {
      has_key: false,
      ..
    }
  ) {
    return words(
      Tone::Warn,
      "The watcher has no key for it".into(),
      "Mako keeps the key in the keyring of this computer, and the watcher could not read it there. Give the host a \
       key on Servers.",
    );
  }
  let since = |text: &str| match health.lost_since {
    Some(at) => format!("{text} since {}", format::moment(at, mako_model::now(), clock)),
    None => text.to_owned(),
  };
  match health.contact {
    Contact::CannotRead => words(
      Tone::Warn,
      "The watcher cannot read this host".into(),
      "It connects, but gets no readings. Check the host.",
    ),
    Contact::CertificateChanged => words(
      Tone::Bad,
      "The certificate changed. The watcher sends it nothing".into(),
      "Find out why first. Then trust the new one on Servers.",
    ),
    Contact::Connected => {
      let last = health.last_reading.map(|at| format::clock(at, clock));
      let last = last.map_or(String::new(), |last| format!(", last reading {last}"));
      words(Tone::Good, format!("Connected{last}"), "")
    }
    Contact::KeyOwnerMissing => words(
      Tone::Warn,
      "TrueNAS needs the name of the key’s owner".into(),
      "Add it on Servers.",
    ),
    Contact::KeyRefused => words(
      Tone::Warn,
      "TrueNAS refused the key".into(),
      "Give the host a new key on Servers.",
    ),
    Contact::NoAnswer => words(
      Tone::Warn,
      since("No answer"),
      "The watcher keeps trying. Check the host.",
    ),
    Contact::OldAgent => words(
      Tone::Warn,
      "Its agent is too old for the watcher".into(),
      "Update that agent on Servers.",
    ),
    Contact::Restarting => words(
      Tone::Quiet,
      "Restarting after an agent update".into(),
      "It has two minutes to come back. Wait.",
    ),
    Contact::SshHostKeyChanged => State {
      command: Some(ssh_forget(host.address())),
      ..words(
        Tone::Bad,
        "The host key of this SSH host changed".into(),
        "Find out why first. Then remove the old key on this computer and log in once by hand:",
      )
    },
    Contact::SshLoginRefused => words(
      Tone::Warn,
      since("SSH login refused"),
      "Set up a login with no password to this host for your user on this computer. Mako cannot do this for you.",
    ),
    Contact::Waiting => words(
      Tone::Quiet,
      "Waiting for first contact".into(),
      "The watcher has not reached it yet. Wait a moment.",
    ),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod ssh_forget {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_names_the_host_as_ssh_keeps_it() {
      for (address, host) in [
        ("pi.lan", "pi.lan"),
        ("sam@pi.lan", "pi.lan"),
        ("sam@pi.lan:22", "pi.lan"),
        ("sam@pi.lan:2222", "'[pi.lan]:2222'"),
        ("fe80::1", "fe80::1"),
        ("sam@[fe80::1]:2222", "'[fe80::1]:2222'"),
      ] {
        assert_eq!(ssh_forget(address), format!("ssh-keygen -R {host}"), "{address}");
      }
    }
  }
}
