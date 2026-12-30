use std::{
  collections::{BTreeSet, HashSet},
  net::IpAddr,
};

use mako_model::{Disk, Facts};

use super::{Frame, System};

/// The words that makers leave in place of a name.
const FILLERS: [&str; 9] = [
  "default string",
  "none",
  "not applicable",
  "not specified",
  "o.e.m.",
  "system manufacturer",
  "system product name",
  "system version",
  "to be filled by o.e.m.",
];

/// One address of the host.
struct Address<'a> {
  interface: &'a str,
  ip: IpAddr,
}

impl<'a> Address<'a> {
  /// Nothing for an address that says little about the host, or that changes by itself.
  fn new(interface: &'a str, address: &str, flags: &str) -> Option<Self> {
    let address = address.split(['/', '%']).next()?;
    let ip: IpAddr = address.parse().ok()?;
    let is_passing = ["deprecated", "detached", "temporary", "tentative"]
      .iter()
      .any(|flag| flags.split_whitespace().any(|word| word == *flag));
    let is_near = match ip {
      IpAddr::V4(ip) => ip.is_link_local(),
      // The second kind holds the MAC address of its network card.
      IpAddr::V6(ip) => ip.is_unicast_link_local() || ip.octets()[11..13] == [0xff, 0xfe],
    };
    let is_kept = !is_passing && !is_near && !ip.is_loopback() && !ip.is_unspecified() && !is_inner(interface);
    is_kept.then_some(Self {
      interface,
      ip,
    })
  }
}

pub fn parse(frame: &Frame) -> Facts {
  let system = frame.system;
  let main = frame.lines("route").iter().find_map(|line| route(line, system));
  Facts::default()
    .with_addresses(frame.part("addresses", |lines| listed(lines, system, main)))
    .with_computer(frame.part("computer", |lines| computer(lines, system)))
    .with_cpu(frame.part("cpu", cpu))
    .with_disks(frame.part("disks", |lines| disks(lines, system)))
    .with_gpus(frame.part("gpus", |lines| gpus(lines, system)))
    .with_kernel(frame.part("kernel", |lines| {
      let version = lines.first()?.trim();
      Some(if system == System::Darwin {
        format!("Darwin {version}")
      } else {
        version.to_owned()
      })
    }))
    .with_memory(frame.part("memory", memory))
    .with_system(frame.part("system", |lines| name(lines, system)))
}

/// Puts addresses in an order that stays, without those that say little about the host or change by themselves.
pub fn addresses<'a>(addresses: impl IntoIterator<Item = &'a str>) -> Vec<String> {
  let addresses = addresses
    .into_iter()
    .filter_map(|address| Address::new("", address, ""));
  let addresses: BTreeSet<IpAddr> = addresses.map(|address| address.ip).collect();
  addresses.iter().map(ToString::to_string).collect()
}

/// Joins what a maker says about a computer, or gives nothing when it says nothing of use.
pub fn computer_name(vendor: &str, model: &str) -> Option<String> {
  let (vendor, model) = (format!("sys_vendor={vendor}"), format!("product_name={model}"));
  computer(&[&vendor, &model], System::Linux)
}

pub fn cpu_name(name: &str, threads: usize) -> String {
  let name = short(name);
  let threads = if threads == 1 {
    "1 thread".to_owned()
  } else {
    format!("{threads} threads")
  };
  if name.is_empty() {
    threads
  } else {
    format!("{name}, {threads}")
  }
}

fn computer(lines: &[&str], system: System) -> Option<String> {
  if system == System::Darwin {
    let field = |name| lines.iter().find_map(|line| line.trim().strip_prefix(name));
    let model = field("Model Name: ")?;
    return Some(match field("Model Identifier: ") {
      Some(identifier) => format!("Apple {model} ({identifier})"),
      None => format!("Apple {model}"),
    });
  }
  let field = |name: &str| {
    let value = lines
      .iter()
      .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))?
      .trim();
    let is_filler = value.is_empty() || FILLERS.contains(&value.to_lowercase().as_str());
    (!is_filler).then_some(value)
  };
  let vendor = field("sys_vendor");
  // Lenovo puts the name that people know in another field than everyone else.
  let model = if vendor == Some("LENOVO") {
    field("product_version").or_else(|| field("product_name"))
  } else {
    field("product_name")
  };
  let (vendor, model) = match (vendor, model) {
    (vendor, Some(model)) => (vendor, model),
    (vendor, None) => match field("board_name") {
      Some(board) => (field("board_vendor"), board),
      None => return field("board").or(vendor).map(str::to_owned),
    },
  };
  Some(match vendor.filter(|vendor| !model.starts_with(vendor)) {
    Some(vendor) => format!("{vendor} {model}"),
    None => model.to_owned(),
  })
}

fn cpu(lines: &[&str]) -> Option<String> {
  let field = |line: &str, name: &str| {
    let (key, value) = line.split_once(':')?;
    (key.trim() == name).then(|| value.trim().to_owned())
  };
  let count = |name| lines.iter().filter(|line| field(line, name).is_some()).count();
  let (threads, mut names): (usize, Vec<String>) = if count("processor") > 0 {
    let named = |name| lines.iter().filter_map(|line| field(line, name)).collect::<Vec<_>>();
    let names = Some(named("model name")).filter(|names| !names.is_empty());
    (count("processor"), names.unwrap_or_else(|| named("Model name")))
  } else {
    // macOS and Windows give the names, then how many threads there are.
    let (threads, names) = lines.split_last()?;
    let names = names.iter().map(|name| (*name).to_owned()).collect();
    (threads.trim().parse().ok()?, names)
  };
  names.iter_mut().for_each(|name| *name = short(name));
  let mut seen = HashSet::new();
  names.retain(|name| !name.is_empty() && name != "-" && seen.insert(name.clone()));
  Some(cpu_name(&names.join(" + "), threads))
}

fn disks(lines: &[&str], system: System) -> Option<Vec<Disk>> {
  let mut disks: Vec<Disk> = match system {
    System::Darwin => lines.split(|line| line.starts_with('*')).filter_map(mac_disk).collect(),
    System::Linux => lines
      .iter()
      .filter_map(|line| {
        let mut fields = line.splitn(3, '|');
        let (device, sectors, model) = (fields.next()?, fields.next()?, fields.next()?.trim());
        let size = sectors.trim().parse::<u64>().ok().filter(|sectors| *sectors > 0)? * 512;
        Some(Disk::new(if model.is_empty() { device } else { model }, Some(size)))
      })
      .collect(),
    System::Windows => lines
      .iter()
      .filter_map(|line| {
        let mut fields = line.splitn(3, '|');
        let (bus, size, name) = (fields.next()?, fields.next()?, fields.next()?.trim());
        let is_disk = !matches!(bus, "File Backed Virtual" | "iSCSI" | "Virtual");
        is_disk.then(|| Disk::new(name, size.parse().ok().filter(|size| *size > 0)))
      })
      .collect(),
  };
  disks.sort();
  (!disks.is_empty()).then_some(disks)
}

fn gpus(lines: &[&str], system: System) -> Option<Vec<String>> {
  let mut gpus: Vec<String> = lines
    .iter()
    .filter_map(|line| match system {
      System::Darwin => line.trim().strip_prefix("Chipset Model: ").map(str::to_owned),
      System::Linux => linux_gpu(line),
      System::Windows => {
        let is_real = !line.starts_with("Microsoft ") && !line.contains("Remote Display");
        is_real.then(|| line.trim().to_owned())
      }
    })
    .collect();
  gpus.sort();
  (!gpus.is_empty()).then_some(gpus)
}

/// Whether an interface belongs to the containers and virtual machines on a host, and not to the host.
fn is_inner(interface: &str) -> bool {
  [
    "br-",
    "bridge",
    "cali",
    "cni",
    "docker",
    "flannel",
    "kube",
    "lxcbr",
    "lxdbr",
    "podman",
    "vEthernet",
    "veth",
    "virbr",
    "vmenet",
    "vnet",
  ]
  .iter()
  .any(|prefix| interface.starts_with(prefix))
}

fn linux_gpu(line: &str) -> Option<String> {
  if let Some(name) = line.strip_prefix("name ") {
    return Some(name.trim().to_owned());
  }
  if let Some(id) = line.strip_prefix("id ") {
    let (vendor, device) = id.trim().split_once(' ')?;
    return Some(format!(
      "GPU {}:{}",
      vendor.trim_start_matches("0x"),
      device.trim_start_matches("0x")
    ));
  }
  let fields: Vec<&str> = line.split('"').collect();
  let (vendor, device) = (*fields.get(3)?, *fields.get(5)?);
  let vendor = ["AMD", "Intel", "NVIDIA"]
    .into_iter()
    .find(|name| vendor.contains(name))
    .unwrap_or(vendor);
  // The name that people know stands in brackets behind the name of the chip.
  let device = device
    .split_once('[')
    .and_then(|(_, name)| name.strip_suffix(']'))
    .unwrap_or(device);
  Some(format!("{vendor} {device}"))
}

fn listed(lines: &[&str], system: System, main: Option<&str>) -> Option<Vec<String>> {
  let mut interface = "";
  let mut found: Vec<Address> = Vec::new();
  for line in lines {
    let address = if system == System::Windows {
      let mut fields = line.splitn(3, '|');
      let (alias, origin, address) = (fields.next()?, fields.next()?, fields.next()?);
      Address::new(alias, address, if origin == "Random" { "temporary" } else { "" })
    } else {
      let mut words = line.split_whitespace();
      if line.starts_with(|character: char| character.is_ascii_digit()) {
        // `ip` numbers each line.
        interface = words.nth(1).unwrap_or_default();
      } else if !line.starts_with(char::is_whitespace) {
        interface = words.next().unwrap_or_default().trim_end_matches(':');
      }
      let mut words = words.skip_while(|word| !matches!(*word, "inet" | "inet6")).skip(1);
      let address = words.next().map(|word| word.trim_start_matches("addr:"));
      let address = address.filter(|word| !word.is_empty()).or_else(|| words.next());
      address.and_then(|address| Address::new(interface, address, line))
    };
    found.extend(address);
  }
  found.sort_by_key(|address| (Some(address.interface) != main, address.ip));
  let mut found: Vec<String> = found.iter().map(|address| address.ip.to_string()).collect();
  let mut seen = HashSet::new();
  found.retain(|address| seen.insert(address.clone()));
  (!found.is_empty()).then_some(found)
}

fn mac_disk(lines: &[&str]) -> Option<Disk> {
  let field = |name: &str| {
    lines.iter().find_map(|line| {
      let (key, value) = line.split_once(':')?;
      (key.trim() == name).then_some(value.trim())
    })
  };
  let is_disk =
    field("Whole") == Some("Yes") && field("Virtual") != Some("Yes") && field("Protocol") != Some("Disk Image");
  let size = field("Disk Size").and_then(|size| {
    let (_, bytes) = size.split_once('(')?;
    bytes.split(' ').next()?.parse().ok()
  });
  is_disk.then(|| Disk::new(field("Device / Media Name").unwrap_or("Disk"), size))
}

/// Linux gives the size of the blocks it manages memory in, which adds up to what is built in. What it calls the total
/// is less than that, and another kernel changes it.
fn memory(lines: &[&str]) -> Option<u64> {
  let blocks = lines.iter().find_map(|line| {
    let (size, count) = line.strip_prefix("blocks ")?.split_once(' ')?;
    let size = u64::from_str_radix(size, 16).ok()?;
    Some(size * count.trim().parse::<u64>().ok()?).filter(|bytes| *bytes > 0)
  });
  let total = lines.iter().find_map(|line| {
    let total = line.strip_prefix("MemTotal:")?.split_whitespace().next()?;
    Some(total.parse::<u64>().ok()? * 1024)
  });
  let plain = lines
    .iter()
    .filter_map(|line| line.trim().parse::<u64>().ok())
    .find(|bytes| *bytes > 0);
  blocks.or(total).or(plain)
}

fn name(lines: &[&str], system: System) -> Option<String> {
  let field = |name: &str| {
    lines
      .iter()
      .find_map(|line| line.strip_prefix(name))
      .map(|value| value.trim().trim_matches(['"', '\'']))
  };
  match system {
    System::Darwin => Some(format!("{} {}", field("ProductName:")?, field("ProductVersion:")?)),
    System::Linux => field("PRETTY_NAME=")
      .or_else(|| field("NAME="))
      .or_else(|| lines.first().copied())
      .map(str::to_owned),
    System::Windows => lines.first().map(|line| line.trim().replace("Microsoft ", "")),
  }
}

/// The interface that a line of the routes names for all the world.
fn route(line: &str, system: System) -> Option<&str> {
  match system {
    System::Darwin => line.trim().strip_prefix("interface:").map(str::trim),
    System::Linux if line.starts_with("0.0.0.0") => line.split_whitespace().last(),
    System::Linux if line.starts_with("default") => line.split_whitespace().skip_while(|word| *word != "dev").nth(1),
    System::Linux => None,
    System::Windows => Some(line.trim()),
  }
}

/// The name of a CPU without what its maker adds.
fn short(name: &str) -> String {
  let name = name.split(" @ ").next().unwrap_or(name);
  let words = name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
  words
    .split_whitespace()
    .filter(|word| !matches!(*word, "CPU" | "Processor") && !word.ends_with("-Core"))
    .collect::<Vec<_>>()
    .join(" ")
}

#[cfg(test)]
mod tests {
  use mako_model::Part;

  use super::*;

  const DARWIN: &str = r"@@ on Darwin
@@ system
 ProductName:		macOS
 ProductVersion:		26.2
 BuildVersion:		25C56

 0
!
@@ kernel
 25.2.0

 0
!
@@ computer
       Model Name: MacBook Pro
       Model Identifier: Mac15,3

 0
!
@@ cpu
 Apple M3
 8

 0
!
@@ memory
 17179869184

 0
!
@@ disks
    Device / Media Name:       APPLE SSD AP0512Z
    Whole:                     Yes
    Protocol:                  Apple Fabric
    Disk Size:                 500.3 GB (500277792768 Bytes) (exactly 977105064 512-Byte-Units)
    Virtual:                   No
 **********
    Device / Media Name:       iBootSystemContainer
    Whole:                     No
    Protocol:                  Apple Fabric
    Disk Size:                 524.3 MB (524288000 Bytes) (exactly 1024000 512-Byte-Units)
    Virtual:                   No
 **********
    Device / Media Name:       APPLE SSD AP0512Z
    Whole:                     Yes
    Protocol:                  Apple Fabric
    Disk Size:                 494.4 GB (494384795648 Bytes) (exactly 965595304 512-Byte-Units)
    Virtual:                   Yes
 **********
    Device / Media Name:       Disk Image
    Whole:                     Yes
    Protocol:                  Disk Image
    Disk Size:                 104.9 MB (104857600 Bytes) (exactly 204800 512-Byte-Units)
    Virtual:                   No
 **********

 0
!
@@ gpus
       Chipset Model: Apple M3

 0
!
@@ addresses
 lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384
         inet 127.0.0.1 netmask 0xff000000
         inet6 fe80::1%lo0 prefixlen 64 scopeid 0x1
 en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
         ether 02:00:00:00:00:01
         inet6 fe80::1c2b:3d4e:5f60:7182%en0 prefixlen 64 secured scopeid 0xb
         inet6 2001:db8::10a1:22b3:44c5:55d7 prefixlen 64 autoconf secured
         inet6 2001:db8::dead:beef:1234:5678 prefixlen 64 autoconf temporary
         inet 192.0.2.40 netmask 0xffffff00 broadcast 192.0.2.255
 bridge100: flags=8a63<UP,BROADCAST,SMART,RUNNING,ALLMULTI,SIMPLEX,MULTICAST> mtu 1500
         inet 192.168.64.1 netmask 0xffffff00 broadcast 192.168.64.255
 utun4: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1280
         inet 198.51.100.7 --> 198.51.100.7 netmask 0xffffffff

 0
!
@@ route
   interface: en0

 0
!
@@ end
";
  const LINUX: &str = r#"@@ on Linux
@@ system
 PRETTY_NAME="Debian GNU/Linux 13 (trixie)"
 NAME="Debian GNU/Linux"
 VERSION_ID="13"

 0
!
@@ kernel
 6.12.6-amd64

 0
!
@@ computer
 sys_vendor=Intel(R) Client Systems
 product_name=NUC11TNHi5
 product_version=M11904-403
 board_vendor=Intel Corporation
 board_name=NUC11TNBi5

 0
!
@@ cpu
 processor	: 0
 model name	: 11th Gen Intel(R) Core(TM) i5-1135G7 @ 2.40GHz
 processor	: 1
 model name	: 11th Gen Intel(R) Core(TM) i5-1135G7 @ 2.40GHz
 Model name:                              11th Gen Intel(R) Core(TM) i5-1135G7 @ 2.40GHz

 0
!
@@ memory
 MemTotal:       16106840 kB
 blocks 8000000 128

 0
!
@@ disks
 nvme0n1|1953525168|Samsung SSD 980 1TB
 sda|7814037168|WDC WD40EFRX-68N
 sdb|0|Card  Reader
 vda|41943040|

 0
!
@@ gpus
 00:02.0 "VGA compatible controller" "Intel Corporation" "TigerLake-LP GT2 [Iris Xe Graphics]" -r01 "Intel Corporation" "Device 3002"
 01:00.0 "3D controller" "NVIDIA Corporation" "GP104GL [Tesla P4]" -ra1 "NVIDIA Corporation" "Device 11d8"

 0
!
@@ addresses
 1: lo    inet 127.0.0.1/8 scope host lo\       valid_lft forever preferred_lft forever
 4: bond0    inet 192.0.2.31/24 metric 100 brd 192.0.2.255 scope global dynamic bond0\       valid_lft 47091sec preferred_lft 47091sec
 4: bond0    inet6 2001:db8::31/128 scope global dynamic noprefixroute \       valid_lft 73588sec preferred_lft 30999sec
 4: bond0    inet6 2001:db8::5054:ff:fe12:3456/64 scope global dynamic mngtmpaddr \       valid_lft 85299sec preferred_lft 63699sec
 4: bond0    inet6 2001:db8::77/64 scope global temporary dynamic \       valid_lft 85299sec preferred_lft 63699sec
 4: bond0    inet6 fe80::5054:ff:fe12:3456/64 scope link \       valid_lft forever preferred_lft forever
 5: docker0    inet 172.17.0.1/16 brd 172.17.255.255 scope global docker0\       valid_lft forever preferred_lft forever
 6: br-0a1b2c3d4e5f    inet 172.18.0.1/16 brd 172.18.255.255 scope global br-0a1b2c3d4e5f\       valid_lft forever preferred_lft forever
 7: tailscale0    inet 100.64.0.7/32 scope global tailscale0\       valid_lft forever preferred_lft forever

 0
!
@@ route
 default via 192.0.2.1 dev bond0 proto dhcp src 192.0.2.31 metric 100

 0
!
@@ end
"#;
  const WINDOWS: &str = r"@@ on Windows
@@ system
 Microsoft Windows 11 Pro 25H2
 0
@@ kernel
 10.0.26200.7462
 0
@@ computer
 sys_vendor=LENOVO
 product_name=21HMCTO1WW
 product_version=ThinkPad X1 Carbon Gen 11
 board_vendor=LENOVO
 board_name=21HMCTO1WW
 0
@@ cpu
 13th Gen Intel(R) Core(TM) i7-1365U
 12
 0
@@ memory
 34359738368
 34005172224
 0
@@ disks
 NVMe|1024209543168|SAMSUNG MZVL21T0HCLR-00BL7
 File Backed Virtual|10737418240|Msft Virtual Disk
 0
@@ gpus
 Intel(R) Iris(R) Xe Graphics
 Microsoft Remote Display Adapter
 0
@@ addresses
 Wi-Fi|Dhcp|192.0.2.50
 Wi-Fi|Link|2001:db8::9a1:4b2:77c3:10d4
 Wi-Fi|Random|2001:db8::5c1:1111:2222:3333
 vEthernet (WSL (Hyper-V firewall))|Manual|172.29.0.1
 Loopback Pseudo-Interface 1|WellKnown|127.0.0.1
 0
@@ route
 Wi-Fi
 0
@@ end
";

  fn read<T: Clone>(part: &Part<T>) -> T {
    part.read().expect("a part that was read").clone()
  }

  mod parse {
    use pretty_assertions::assert_eq;

    use super::*;

    fn facts(text: &str) -> Facts {
      super::super::parse(&Frame::parse(text).unwrap())
    }

    #[test]
    fn it_falls_back_on_the_board_when_the_maker_left_no_name() {
      let text = "@@ on Linux\n@@ computer\n sys_vendor=To Be Filled By O.E.M.\n product_name=Default string\n \
                  board_vendor=ASRock\n board_name=X570 Taichi\n 0\n@@ end";
      assert_eq!(read(facts(text).computer()), "ASRock X570 Taichi");
      let text =
        "@@ on Linux\n@@ computer\n sys_vendor=\n product_name=\n board=Raspberry Pi 5 Model B Rev 1.0\n 0\n@@ end";
      assert_eq!(read(facts(text).computer()), "Raspberry Pi 5 Model B Rev 1.0");
    }

    #[test]
    fn it_gives_nothing_that_names_one_device() {
      for text in [DARWIN, LINUX, WINDOWS] {
        let facts = format!("{:?}", facts(text));
        for private in ["ff:fe", "02:00:00", "fe80"] {
          assert!(!facts.contains(private), "{facts}");
        }
      }
    }

    #[test]
    fn it_gives_the_same_facts_in_whatever_order_a_host_lists_them() {
      let mut lines: Vec<&str> = LINUX.lines().collect();
      let is_listed = |line: &str| line.starts_with(" sd") || line.starts_with(" nvme") || line.starts_with(" 0");
      let from = lines.iter().position(|line| line.starts_with(" nvme")).unwrap();
      let to = from + lines[from..].iter().position(|line| !is_listed(line)).unwrap();
      lines[from..to].reverse();
      let first = lines.iter().position(|line| line.starts_with(" 1: lo")).unwrap();
      lines[first..first + 9].reverse();
      assert_eq!(facts(&lines.join("\n")), facts(LINUX));
    }

    #[test]
    fn it_reads_a_linux_host() {
      let facts = facts(LINUX);
      assert_eq!(read(facts.system()), "Debian GNU/Linux 13 (trixie)");
      assert_eq!(read(facts.kernel()), "6.12.6-amd64");
      assert_eq!(read(facts.computer()), "Intel(R) Client Systems NUC11TNHi5");
      assert_eq!(read(facts.cpu()), "11th Gen Intel Core i5-1135G7, 2 threads");
      assert_eq!(read(facts.memory()), 16 * 1024 * 1024 * 1024);
      assert_eq!(
        read(facts.disks()),
        [
          Disk::new("Samsung SSD 980 1TB", Some(1_000_204_886_016)),
          Disk::new("WDC WD40EFRX-68N", Some(4_000_787_030_016)),
          Disk::new("vda", Some(21_474_836_480)),
        ]
      );
      assert_eq!(read(facts.gpus()), ["Intel Iris Xe Graphics", "NVIDIA Tesla P4"]);
      assert_eq!(read(facts.addresses()), ["192.0.2.31", "2001:db8::31", "100.64.0.7"]);
    }

    #[test]
    fn it_reads_a_mac() {
      let facts = facts(DARWIN);
      assert_eq!(read(facts.system()), "macOS 26.2");
      assert_eq!(read(facts.kernel()), "Darwin 25.2.0");
      assert_eq!(read(facts.computer()), "Apple MacBook Pro (Mac15,3)");
      assert_eq!(read(facts.cpu()), "Apple M3, 8 threads");
      assert_eq!(read(facts.memory()), 17_179_869_184);
      assert_eq!(
        read(facts.disks()),
        [Disk::new("APPLE SSD AP0512Z", Some(500_277_792_768))]
      );
      assert_eq!(read(facts.gpus()), ["Apple M3"]);
      assert_eq!(
        read(facts.addresses()),
        ["192.0.2.40", "2001:db8::10a1:22b3:44c5:55d7", "198.51.100.7"]
      );
    }

    #[test]
    fn it_reads_a_windows_host() {
      let facts = facts(WINDOWS);
      assert_eq!(read(facts.system()), "Windows 11 Pro 25H2");
      assert_eq!(read(facts.kernel()), "10.0.26200.7462");
      assert_eq!(read(facts.computer()), "LENOVO ThinkPad X1 Carbon Gen 11");
      assert_eq!(read(facts.cpu()), "13th Gen Intel Core i7-1365U, 12 threads");
      assert_eq!(read(facts.memory()), 34_359_738_368);
      assert_eq!(
        read(facts.disks()),
        [Disk::new("SAMSUNG MZVL21T0HCLR-00BL7", Some(1_024_209_543_168))]
      );
      assert_eq!(read(facts.gpus()), ["Intel(R) Iris(R) Xe Graphics"]);
      assert_eq!(read(facts.addresses()), ["192.0.2.50", "2001:db8::9a1:4b2:77c3:10d4"]);
    }
  }
}
