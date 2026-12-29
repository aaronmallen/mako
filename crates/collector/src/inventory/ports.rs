use std::{
  collections::{BTreeMap, BTreeSet, HashMap, HashSet},
  net::{IpAddr, Ipv4Addr, Ipv6Addr},
  ops::RangeInclusive,
};

use mako_model::{Part, Port, Protocol, Reach};

use super::{Frame, System};

/// One socket that waits for others to reach it.
pub struct Listener {
  pub address: IpAddr,
  pub number: u16,
  /// Nothing when the user that reads this host may not see it.
  pub program: Option<String>,
  pub protocol: Protocol,
}

impl Listener {
  /// Leaves out the zone behind an address.
  fn new(protocol: Protocol, address: &str, number: u16, program: Option<String>) -> Option<Self> {
    let address: IpAddr = address.split('%').next()?.parse().ok()?;
    Some(Self {
      address: address.to_canonical(),
      number,
      program,
      protocol,
    })
  }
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

pub fn parse(frame: &Frame) -> Part<Vec<Port>> {
  frame.part("ports", |lines| {
    let mut listeners = match frame.system {
      System::Darwin => mac(lines),
      System::Linux => linux(lines),
      System::Windows => lines.iter().filter_map(|line| windows(line)).collect(),
    };
    let range = lines.iter().find_map(|line| range(line)).unwrap_or(49_152..=u16::MAX);
    leave_out_agent(&mut listeners, &range);
    leave_out_senders(&mut listeners, &range);
    let ports = join(listeners);
    (!ports.is_empty()).then_some(ports)
  })
}

pub fn protocol(name: &str) -> Option<Protocol> {
  match name {
    "tcp" => Some(Protocol::Tcp),
    "udp" => Some(Protocol::Udp),
    _ => None,
  }
}

/// Drops the port on which `mako-agent` hears the commands on its own host. It has a new number at each start, so the
/// change log would tell of Mako in place of the host.
fn leave_out_agent(listeners: &mut Vec<Listener>, range: &RangeInclusive<u16>) {
  listeners.retain(|listener| {
    let is_agent = listener.program.as_deref() == Some("mako-agent");
    !(is_agent && listener.address.is_loopback() && range.contains(&listener.number))
  });
}

/// Drops the UDP ports that a program opened only to send, such as for a question to a name server. The system picks
/// their numbers from a range of its own, a new one for each socket. A program that wants others to find it there takes
/// one number for both IPv4 and IPv6.
fn leave_out_senders(listeners: &mut Vec<Listener>, range: &RangeInclusive<u16>) {
  let numbers = |is_ipv4| -> HashSet<u16> {
    listeners
      .iter()
      .filter(|listener| listener.protocol == Protocol::Udp && listener.address.is_ipv4() == is_ipv4)
      .map(|listener| listener.number)
      .collect()
  };
  let (ipv4, ipv6) = (numbers(true), numbers(false));
  listeners.retain(
    |Listener {
       number,
       protocol,
       ..
     }| {
      *protocol == Protocol::Tcp || !range.contains(number) || (ipv4.contains(number) && ipv6.contains(number))
    },
  );
}

fn linux(lines: &[&str]) -> Vec<Listener> {
  let names: HashMap<&str, &str> = lines
    .iter()
    .filter_map(|line| line.strip_prefix("named /proc/")?.split_once("/comm:"))
    .collect();
  let mut programs: HashMap<&str, Vec<&str>> = HashMap::new();
  for (process, socket) in lines
    .iter()
    .filter_map(|line| line.strip_prefix("holds ")?.split_once(' '))
  {
    let name = names.get(process).map(|name| name.trim_end_matches("-MainThread"));
    programs.entry(socket).or_default().extend(name);
  }
  let mut listeners = Vec::new();
  for line in lines {
    let fields: Vec<&str> = line.split(' ').collect();
    let [table, address, socket] = fields[..] else {
      continue;
    };
    let Some((protocol, (address, number))) = protocol(table.trim_end_matches('6'))
      .zip(address.split_once(':'))
      .and_then(|(protocol, (address, number))| {
        Some((
          protocol,
          (linux_address(address)?, u16::from_str_radix(number, 16).ok()?),
        ))
      })
    else {
      continue;
    };
    let programs = programs.get(socket).map(Vec::as_slice).unwrap_or_default();
    let names = programs.iter().map(|name| Some((*name).to_owned()));
    // One with no program is still a port.
    let names = names.chain(programs.is_empty().then_some(None));
    listeners.extend(names.map(|program| Listener {
      address,
      number,
      program,
      protocol,
    }));
  }
  listeners
}

/// Linux writes an address as groups of four bytes, each group from its end.
fn linux_address(hex: &str) -> Option<IpAddr> {
  let mut bytes = (0..hex.len() / 2)
    .map(|at| u8::from_str_radix(hex.get(at * 2..at * 2 + 2)?, 16).ok())
    .collect::<Option<Vec<u8>>>()?;
  bytes.chunks_mut(4).for_each(<[u8]>::reverse);
  let address = <[u8; 4]>::try_from(bytes.as_slice())
    .map(IpAddr::from)
    .or_else(|_| <[u8; 16]>::try_from(bytes.as_slice()).map(IpAddr::from));
  address.ok().map(|address| address.to_canonical())
}

fn mac(lines: &[&str]) -> Vec<Listener> {
  let mut programs: HashMap<(Protocol, u16), BTreeSet<String>> = HashMap::new();
  let mut listeners = Vec::new();
  let (mut name, mut kind, mut any) = (String::new(), None, None);
  for field in lines.iter().filter_map(|line| line.strip_prefix("lsof ")) {
    match field.split_at_checked(1) {
      Some(("c", rest)) => name = rest.replace("\\x20", " "),
      Some(("t", "IPv4")) => any = Some(IpAddr::from(Ipv4Addr::UNSPECIFIED)),
      Some(("t", "IPv6")) => any = Some(IpAddr::from(Ipv6Addr::UNSPECIFIED)),
      Some(("P", rest)) => kind = protocol(&rest.to_lowercase()),
      Some(("n", rest)) => {
        // One with an arrow is connected and waits for nobody.
        let local = rest.rsplit_once(':').filter(|_| !rest.contains("->"));
        let Some((address, number)) = local.and_then(|(address, number)| Some((address, number.parse().ok()?))) else {
          continue;
        };
        let Some((protocol, any)) = kind.zip(any) else {
          continue;
        };
        programs.entry((protocol, number)).or_default().insert(name.clone());
        let any = any.to_string();
        let address = if address == "*" {
          &any
        } else {
          address.trim_matches(['[', ']'])
        };
        listeners.extend(Listener::new(protocol, address, number, Some(name.clone())));
      }
      _ => {}
    }
  }
  for line in lines {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let (Some(kind), Some(local), Some(peer)) = (fields.first(), fields.get(3), fields.get(4)) else {
      continue;
    };
    let is_open = *peer == "*.*" && (kind.starts_with("udp") || fields.get(5) == Some(&"LISTEN"));
    let Some((protocol, (address, number))) = kind
      .get(..3)
      .and_then(protocol)
      .zip(local.rsplit_once('.'))
      .filter(|_| is_open)
    else {
      continue;
    };
    let any = if kind.ends_with("p4") {
      IpAddr::from(Ipv4Addr::UNSPECIFIED)
    } else {
      IpAddr::from(Ipv6Addr::UNSPECIFIED)
    }
    .to_string();
    let address = if address == "*" { any.as_str() } else { address };
    let Ok(number) = number.parse() else {
      continue;
    };
    let names = programs.get(&(protocol, number)).cloned().unwrap_or_default();
    let is_unknown = names.is_empty();
    let names = names.into_iter().map(Some).chain(is_unknown.then_some(None));
    listeners.extend(names.filter_map(|program| Listener::new(protocol, address, number, program)));
  }
  listeners
}

/// The program behind a port. The one that starts all others can hold a port for another until someone connects, so it
/// counts only when it is alone.
fn program(names: BTreeSet<String>) -> Option<String> {
  let starts_others = |name: &String| matches!(name.as_str(), "launchd" | "systemd");
  let other = names.iter().find(|name| !starts_others(name)).cloned();
  other.or_else(|| names.into_iter().next())
}

/// The numbers that the system gives to a program that asks for none.
fn range(line: &str) -> Option<RangeInclusive<u16>> {
  let mut numbers = line.strip_prefix("range ")?.split_whitespace();
  Some(numbers.next()?.parse().ok()?..=numbers.next()?.parse().ok()?)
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

fn windows(line: &str) -> Option<Listener> {
  let mut fields = line.splitn(4, '|');
  let (kind, address, number) = (fields.next()?, fields.next()?, fields.next()?);
  let program = fields.next().map(str::trim).filter(|program| !program.is_empty());
  Listener::new(
    protocol(kind)?,
    address,
    number.parse().ok()?,
    program.map(str::to_owned),
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  mod parse {
    use pretty_assertions::assert_eq;

    use super::*;

    /// What a line of the docs would say about each port.
    fn ports(system: &str, lines: &str) -> Vec<String> {
      let text = format!(
        "@@ on {system}\n@@ ports\n {}\n 0\n@@ end\n",
        lines.replace('\n', "\n ")
      );
      let Part::Read(ports) = super::super::parse(&Frame::parse(&text).unwrap()) else {
        panic!("no ports");
      };
      let ports = ports.iter().map(|port| {
        let program = port.program().as_deref().unwrap_or("not known");
        format!("{port} {program} {:?}", port.reach())
      });
      ports.collect()
    }

    #[test]
    fn it_finds_a_port_that_was_just_opened() {
      let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
      let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
      let inventory = crate::inventory::read().unwrap();
      let ports = inventory
        .ports()
        .read()
        .unwrap_or_else(|| panic!("{:?}", inventory.ports()));
      let find = |number, protocol| {
        let mut ports = ports.iter();
        ports.find(|port| (port.number(), port.protocol()) == (number, protocol))
      };
      let port = find(tcp.local_addr().unwrap().port(), Protocol::Tcp).unwrap();
      assert_eq!(port.reach(), &Reach::Local);
      assert!(port.program().is_some());
      assert_eq!(find(udp.local_addr().unwrap().port(), Protocol::Udp), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn it_gives_the_name_of_a_program_and_not_its_arguments() {
      use std::os::unix::process::CommandExt;

      let (port, script) = (
        std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
        "sleep 60 # hunter2",
      );
      let socket = std::os::fd::OwnedFd::from(port.try_clone().unwrap());
      let mut child = std::process::Command::new("sh")
        .args(["-c", script, "--password=hunter2"])
        .process_group(0)
        .stdin(socket)
        .spawn()
        .unwrap();
      let number = port.local_addr().unwrap().port();
      drop(port);
      let text = format!("{:?}", crate::inventory::read().unwrap().ports());
      crate::inventory::end(&mut child);
      assert!(
        text.contains(&format!("number: {number}")) && !text.contains("hunter2"),
        "{text}"
      );
    }

    #[test]
    fn it_leaves_out_the_port_that_the_agent_opens_for_itself() {
      // 7332 and 40441 of the agent, 40442 of another program, all on this host only.
      let lines = "tcp 0100007F:1CA4 100\ntcp 0100007F:9DF9 101\ntcp 0100007F:9DFA 102\nrange 32768\t60999\n\
                   holds 7 100\nholds 7 101\nholds 8 102\nnamed /proc/7/comm:mako-agent\nnamed /proc/8/comm:node";
      assert_eq!(
        ports("Linux", lines),
        ["7332/tcp mako-agent Local", "40442/tcp node Local"]
      );
    }

    #[test]
    fn it_reads_a_linux_host() {
      let lines = "tcp 00000000:0016 100\ntcp6 00000000000000000000000000000000:0016 101\ntcp 0100007F:1538 102\n\
                   tcp 1F0200C0:2482 103\ntcp 1F0200C0:1F90 104\nudp 00000000:A2A9 105\n\
                   udp6 00000000000000000000000000000000:A2A9 106\nudp 00000000:D431 107\nudp 00000000:14E9 108\n\
                   range 32768\t60999\nholds 7 102\nholds 8 102\nholds 1 103\nholds 9 103\nholds 9 106\n\
                   holds 10 104\nnamed /proc/7/comm:postgres\nnamed /proc/8/comm:postgres\nnamed /proc/1/comm:systemd\n\
                   named /proc/9/comm:tailscaled\nnamed /proc/10/comm:node-MainThread";
      assert_eq!(
        ports("Linux", lines),
        [
          "22/tcp not known Any",
          "5353/udp not known Any",
          "5432/tcp postgres Local",
          "8080/tcp node Addresses([\"192.0.2.31\"])",
          "9346/tcp tailscaled Addresses([\"192.0.2.31\"])",
          "41641/udp tailscaled Any",
        ]
      );
    }

    #[test]
    fn it_reads_a_mac() {
      let lines = "Active Internet connections (including servers)\n\
                   Proto Recv-Q Send-Q  Local Address          Foreign Address        (state)\n\
                   tcp4       0      0  192.0.2.40.52100       203.0.113.9.443        ESTABLISHED\n\
                   tcp4       0      0  127.0.0.1.631          *.*                    LISTEN\n\
                   tcp46      0      0  *.5000                 *.*                    LISTEN\n\
                   udp4       0      0  *.5353                 *.*\nudp4       0      0  *.61022                *.*\n\
                   udp4       0      0  *.*                    *.*\n\
                   tcp6       0      0  ::1.631                *.*                    LISTEN\n\
                   range 49152 65535\nlsof p501\nlsof cControl\\x20Center\nlsof f9\nlsof tIPv6\nlsof PTCP\nlsof n*:5000";
      assert_eq!(
        ports("Darwin", lines),
        [
          "631/tcp not known Local",
          "5000/tcp Control Center Any",
          "5353/udp not known Any",
        ]
      );
    }

    #[test]
    fn it_reads_a_mac_that_hides_its_ports_from_netstat() {
      let lines = "Active Multipath Internet connections\nrange 49152 65535\nlsof p501\nlsof cnode\nlsof f9\n\
                   lsof tIPv4\nlsof PTCP\nlsof n127.0.0.1:3000\nlsof f10\nlsof tIPv6\nlsof PTCP\nlsof n[::1]:3000\n\
                   lsof f11\nlsof tIPv6\nlsof PTCP\nlsof n*:8080\nlsof f12\nlsof tIPv4\nlsof PUDP\nlsof n*:61022\n\
                   lsof f13\nlsof tIPv4\nlsof PUDP\nlsof n*:*\nlsof f14\nlsof tIPv4\nlsof PUDP\n\
                   lsof n192.0.2.40:5000->203.0.113.9:443";
      assert_eq!(ports("Darwin", lines), ["3000/tcp node Local", "8080/tcp node Any"]);
    }

    #[test]
    fn it_reads_a_windows_host() {
      let lines = "tcp|0.0.0.0|135|svchost\ntcp|::|135|svchost\ntcp|127.0.0.1|5939|TeamViewer_Service\n\
                   udp|fe80::1%12|1900|svchost\nudp|0.0.0.0|53020|chrome\nrange 49152 65535";
      assert_eq!(
        ports("Windows", lines),
        [
          "135/tcp svchost Any",
          "1900/udp svchost Addresses([\"fe80::1\"])",
          "5939/tcp TeamViewer_Service Local",
        ]
      );
    }
  }
}
