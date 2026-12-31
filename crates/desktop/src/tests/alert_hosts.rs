use mako_model::{
  Condition, Contact, HostHealth, HostSource, Item, ItemId, Rule, RuleHosts, Setup, WatchedHealth, WatchedHost,
};
use mako_monitor::WatcherState;
use pretty_assertions::assert_eq;

use super::{
  alerts::{watcher, watching},
  *,
};
use crate::screens::alerts::Page;

/// Mako with an agent, an SSH host and a TrueNAS host that is not set up all the way, on the Alerts page. A rule
/// covers the agent alone.
fn stage(contact: Contact) -> (Stage, ItemId, ItemId) {
  let mut stage = Stage::new(hosts());
  for (name, address, source) in [
    ("pi", "pi.lan:7443", SourceType::Agent),
    ("box", "sam@box.lan", SourceType::Ssh),
    ("nas", "nas.lan", SourceType::TrueNas),
  ] {
    let host = Host::new(name, address, source).unwrap();
    stage.monitor.add_host(host, "1-zq-key").unwrap();
  }
  let settings = stage.monitor.settings();
  let id = |name: &str| settings.hosts().iter().find(|host| host.name() == name).unwrap().id();
  let (pi, ssh) = (id("pi"), id("box"));
  let down = Condition::HostDown {
    minutes: 5,
  };
  let setup = Setup {
    hosts: vec![
      Item::new(pi, WatchedHost::new("pi", "pi.lan:7443", HostSource::Agent)),
      Item::new(ssh, WatchedHost::new("box", "sam@box.lan", HostSource::Ssh)),
    ],
    rules: vec![Item::new(
      super::alerts::id(20),
      Rule::new("Down", down, RuleHosts::Some(vec![pi]), Vec::new(), None),
    )],
    ..Setup::default()
  };
  let mut watching = watching();
  watching.setup = setup.shown();
  watching.alerts.clear();
  watching.hosts = vec![WatchedHealth {
    health: HostHealth {
      contact,
      ..HostHealth::default()
    },
    host: pi,
  }];
  stage.open(Screen::Alerts);
  stage.turn_to(Page::Hosts);
  stage.show_watcher(watcher(WatcherState::Watching, Some((watching, 0))));
  (stage, pi, ssh)
}

#[test]
fn it_lists_the_hosts_that_a_rule_covers_apart_from_the_rest() {
  let (mut stage, pi, _) = stage(Contact::Connected);
  assert_eq!(
    stage.label("hosts-summary").as_deref(),
    Some("1 watched, 1 reached now.")
  );
  let row = stage.label(&format!("host-{}", String::from(pi))).unwrap();
  assert!(
    row.starts_with("pi, Agent, pi.lan:7443, 1 rule names it. Connected"),
    "{row}"
  );
  let others: Vec<_> = (0..3)
    .filter_map(|index| stage.label(&format!("own-host-{index}")))
    .collect();
  assert!(
    others
      .iter()
      .any(|row| row.starts_with("box,") && row.ends_with("No rule covers it.")),
    "{others:?}"
  );
  assert!(
    others
      .iter()
      .any(|row| row.starts_with("nas,") && row.ends_with("so the watcher cannot read it.")),
    "{others:?}"
  );
  stage.save("alerts-hosts");
  stage.click(SharedString::from(format!("host-page-{}", String::from(pi))));
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host("pi".into()));
}

#[test]
fn it_names_a_host_that_needs_a_look() {
  let (mut stage, _, _) = stage(Contact::SshLoginRefused);
  assert_eq!(
    stage.label("hosts-summary").as_deref(),
    Some("1 watched, 0 reached now. pi needs a look.")
  );
}
