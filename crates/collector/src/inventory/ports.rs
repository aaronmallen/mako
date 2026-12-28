use std::{
  collections::{BTreeMap, BTreeSet},
  net::IpAddr,
};

use mako_model::{Port, Protocol, Reach};

/// One socket that waits for others to reach it.
pub struct Listener {
  pub address: IpAddr,
  pub number: u16,
  /// Nothing when the user that reads this host may not see it.
  pub program: Option<String>,
  pub protocol: Protocol,
}

/// Makes one port of all that listen on one number, over IPv4 and IPv6 and with however many processes.
pub fn join(listeners: Vec<Listener>) -> Vec<Port> {
  let mut ports: BTreeMap<(u16, Protocol), (BTreeSet<IpAddr>, BTreeSet<String>)> = BTreeMap::new();
  for listener in listeners {
    let (addresses, programs) = ports.entry((listener.number, listener.protocol)).or_default();
    addresses.insert(listener.address);
    programs.extend(listener.program);
  }
  ports
    .into_iter()
    .map(|((number, protocol), (addresses, programs))| {
      Port::new(number, protocol, reach(&addresses)).with_program(program(programs))
    })
    .collect()
}

pub fn protocol(name: &str) -> Option<Protocol> {
  match name {
    "tcp" => Some(Protocol::Tcp),
    "udp" => Some(Protocol::Udp),
    _ => None,
  }
}

/// The program behind a port. The one that starts all others can hold a port for another until someone connects, so it
/// counts only when it is alone.
fn program(names: BTreeSet<String>) -> Option<String> {
  let starts_others = |name: &String| matches!(name.as_str(), "launchd" | "systemd");
  let other = names.iter().find(|name| !starts_others(name)).cloned();
  other.or_else(|| names.into_iter().next())
}

fn reach(addresses: &BTreeSet<IpAddr>) -> Reach {
  if addresses.iter().any(IpAddr::is_unspecified) {
    return Reach::Any;
  }
  let outer: Vec<&IpAddr> = addresses.iter().filter(|address| !address.is_loopback()).collect();
  if outer.is_empty() {
    return Reach::Local;
  }
  // Some programs listen on each address by itself, and those of IPv6 come and go.
  let has_ipv4 = outer.iter().any(|address| address.is_ipv4());
  let kept = outer.iter().filter(|address| address.is_ipv4() || !has_ipv4);
  Reach::Addresses(kept.map(ToString::to_string).collect())
}
