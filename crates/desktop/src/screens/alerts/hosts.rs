//! The hosts of this Mako as the watcher sees them: those that a rule covers, and the rest.

use std::collections::{HashMap, HashSet};

use gpui_kit::{
  Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement, Rgba, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, div, prelude::FluentBuilder, px, relative,
};
use mako_config::{Clock, Host, SourceType};
use mako_model::{Contact, HostHealth, Item, RuleHosts, ShownHost, ShownSource, Watching};
use mako_monitor::Shown;

use super::tag;
use crate::{
  app::Mako,
  format,
  palette::Palette,
  screens::Screen,
  ui::{
    self, badge, button,
    row::lined,
    section::{boxed, panel, panel_header, panel_title},
  },
};

impl Mako {
  pub(super) fn hosts_part(&self, shown: &Shown, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let watching = &*shown.watching;
    let settings = self.monitor.settings();
    let waiting = waiting_hosts(&settings, watching).count();
    let message = match waiting {
      0 => None,
      1 => Some("1 TrueNAS host has no key yet, so the watcher does not know it. Give the key on Servers.".to_owned()),
      n => Some(format!(
        "{n} TrueNAS hosts have no keys yet, so the watcher does not know them. Give the keys on Servers."
      )),
    };
    let hosts = Hosts::of(&settings, watching);
    let trouble: Vec<_> = hosts.trouble().collect();
    let Hosts {
      others,
      reached,
      watched,
    } = &hosts;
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
    let lead = div().px(ui::gap::EDGE).pt(ui::gap::ROW).child(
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
    let watched = (!rows.is_empty()).then(|| group("Watched", palette).children(lined(rows, palette)));
    let others: Vec<_> = others
      .iter()
      .enumerate()
      .map(|(index, (host, why))| own_row(index, host, why, palette))
      .collect();
    let others = (!others.is_empty()).then(|| group("Not watched", palette).children(lined(others, palette)));
    panel(palette)
      .when(watched.is_none() && others.is_none(), |panel| panel.pb(ui::gap::ROW))
      .child(header)
      .child(lead)
      .children(message.map(|text| {
        div().px(ui::gap::EDGE).text_size(ui::text::HINT).child(super::said(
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
  ) -> impl FluentBuilder + IntoElement + Styled + use<> {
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
    let tags = tags.into_iter().map(|text| tag(text, (palette.line, palette.muted)));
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
      boxed(palette.line, palette)
        .id(SharedString::from(format!("host-command-{number}")))
        .aria_label(command.clone())
        .bg(palette.ground)
        .max_w_full()
        .role(Role::Label)
        .self_start()
        .child(command)
        .test_support()
    });
    row(SharedString::from(format!("host-{number}")), said)
      .when(is_old, |row| palette.old(row))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap_x(ui::gap::ROW)
          .gap_y(ui::gap::TIGHT)
          .items_center()
          .min_w(px(0.0))
          .child(name(host.name(), palette))
          .child(badge(host.source().to_string(), palette.source(host.source())))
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
      .child(div().flex().pt(ui::gap::TIGHT).child(open))
  }
}

/// The hosts of this Mako, by whether the watcher watches them.
pub(super) struct Hosts<'a> {
  /// Those that it does not watch, each with the reason.
  others: Vec<(&'a Host, &'static str)>,
  /// How many of the watched ones it reaches now.
  reached: usize,
  pub(super) watched: Vec<(&'a Host, State)>,
}

impl<'a> Hosts<'a> {
  pub(super) fn of(settings: &'a mako_config::Settings, watching: &Watching) -> Self {
    let on_watcher: HashMap<_, _> = watching
      .setup
      .hosts
      .iter()
      .map(|shown| (shown.id(), shown.value()))
      .collect();
    let covered: HashSet<_> = watching.covered().map(Item::id).collect();
    let healths: HashMap<_, _> = watching.hosts.iter().map(|host| (host.host, host.health)).collect();
    let mut hosts = Self {
      others: Vec::new(),
      reached: 0,
      watched: Vec::new(),
    };
    for host in settings.hosts() {
      match on_watcher.get(&host.id()) {
        None => hosts.others.push((
          host,
          "Not set up all the way on Servers, so the watcher cannot read it.",
        )),
        Some(shown) if covered.contains(&host.id()) => {
          let health = healths.get(&host.id()).copied().unwrap_or_default();
          hosts.reached += usize::from(health.contact == Contact::Connected);
          hosts.watched.push((host, state(shown, health, settings.clock())));
        }
        Some(_) => hosts.others.push((host, "No rule covers it.")),
      }
    }
    hosts
  }

  /// The names of the watched hosts that need a look.
  pub(super) fn trouble(&self) -> impl Iterator<Item = &str> {
    let watched = self.watched.iter().filter(|(_, state)| state.tone.needs_look());
    watched.map(|(host, _)| host.name().as_str())
  }
}

/// How a host does at the watcher, in words.
#[derive(Debug)]
pub(super) struct State {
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
) -> impl FluentBuilder + InteractiveElement + IntoElement + ParentElement + Styled + use<I> {
  div()
    .id(id)
    .aria_label(said)
    .flex()
    .flex_col()
    .gap(ui::gap::TIGHT)
    .line_height(relative(1.4))
    .min_w(px(0.0))
    .px(ui::gap::EDGE)
    .py(ui::gap::ROW)
    .role(Role::ListItem)
    .test_support()
}

pub(super) fn waiting_hosts<'a>(
  settings: &'a mako_config::Settings,
  watching: &'a Watching,
) -> impl Iterator<Item = &'a Host> {
  let known: HashSet<_> = watching.setup.hosts.iter().map(Item::id).collect();
  settings.hosts().iter().filter(move |host| {
    host.source() == SourceType::TrueNas && settings.waiting().keys.contains(&host.id()) && !known.contains(&host.id())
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
      .pb(ui::gap::TIGHT)
      .pt(ui::gap::ROW)
      .px(ui::gap::EDGE)
      .child(panel_title(None, title, palette)),
  )
}

/// A host of this Mako that the watcher does not watch, and why.
fn own_row(
  index: usize,
  host: &Host,
  why: &str,
  palette: &Palette,
) -> impl FluentBuilder + IntoElement + Styled + use<> {
  let address = address(host);
  let said = format!("{}, {}, {address}. {why}", host.name(), host.source());
  row(SharedString::from(format!("own-host-{index}")), said)
    .child(
      div()
        .flex()
        .flex_wrap()
        .gap_x(ui::gap::ROW)
        .gap_y(ui::gap::TIGHT)
        .items_center()
        .min_w(px(0.0))
        .child(name(host.name(), palette))
        .child(badge(host.source().to_string(), palette.source(host.source())))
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
