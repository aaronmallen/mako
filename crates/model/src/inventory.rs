use std::{collections::HashMap, fmt};

use getset::{CopyGetters, Getters, WithSetters};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
  baseline::STARTERS,
  names::{clean_name, clean_reason},
};

/// A container, or an app of TrueNAS.
#[derive(Clone, CopyGetters, Debug, Default, Deserialize, Eq, Getters, PartialEq, Serialize, WithSetters)]
#[getset(set_with = "pub")]
#[serde(default)]
pub struct Container {
  /// What a host that gives no image says about it.
  #[getset(get = "pub")]
  description: Option<String>,
  /// The image itself, for one whose tag can name another image tomorrow.
  #[getset(get = "pub")]
  digest: Option<String>,
  /// The image without its tag.
  #[getset(get = "pub")]
  image: Option<String>,
  #[getset(get_copy = "pub")]
  is_running: bool,
  #[getset(get = "pub")]
  name: String,
  /// What it opens on the host. The program behind each is this container.
  #[getset(get = "pub")]
  ports: Vec<Port>,
  /// The version of the package that brings an app, when the program inside has one of its own.
  #[getset(get = "pub")]
  revision: Option<String>,
  /// The tag of the image, or the version of an app.
  #[getset(get = "pub")]
  version: Option<String>,
}

impl Container {
  pub(crate) fn clean_names(&mut self) {
    clean_name(&mut self.name);
    let texts = [
      &mut self.description,
      &mut self.digest,
      &mut self.image,
      &mut self.revision,
      &mut self.version,
    ];
    texts.into_iter().flatten().for_each(clean_name);
    self.ports.iter_mut().for_each(Port::clean_names);
  }

  /// The image with its tag, or nothing when the host gives no image.
  pub fn image_name(&self) -> Option<String> {
    let image = self.image.as_ref()?;
    Some(match &self.version {
      Some(version) => format!("{image}:{version}"),
      None => image.clone(),
    })
  }
}

#[derive(Clone, CopyGetters, Debug, Deserialize, Eq, Getters, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Disk {
  #[getset(get = "pub")]
  name: String,
  #[getset(get_copy = "pub")]
  size: Option<u64>,
}

impl Disk {
  pub fn new(name: impl Into<String>, size: Option<u64>) -> Self {
    Self {
      name: name.into(),
      size,
    }
  }
}

impl fmt::Display for Disk {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self.size {
      Some(bytes) => write!(formatter, "{}, {}", self.name, size(bytes)),
      None => formatter.write_str(&self.name),
    }
  }
}

/// What a computer is made of. It holds no serial number and nothing else that names one device.
#[derive(Clone, Debug, Default, Deserialize, Eq, Getters, PartialEq, Serialize, WithSetters)]
#[getset(get = "pub", set_with = "pub")]
#[serde(default)]
pub struct Facts {
  /// The main one first.
  addresses: Part<Vec<String>>,
  /// Its maker and model.
  computer: Part<String>,
  /// Its name and how many threads it has.
  cpu: Part<String>,
  disks: Part<Vec<Disk>>,
  gpus: Part<Vec<String>>,
  kernel: Part<String>,
  /// In bytes.
  memory: Part<u64>,
  system: Part<String>,
}

impl Facts {
  fn clean_names(&mut self) {
    for list in [&mut self.addresses, &mut self.gpus] {
      list.clean(|names| names.iter_mut().for_each(clean_name));
    }
    for name in [&mut self.computer, &mut self.cpu, &mut self.kernel, &mut self.system] {
      name.clean(clean_name);
    }
    self
      .disks
      .clean(|disks| disks.iter_mut().for_each(|disk| clean_name(&mut disk.name)));
    self.memory.clean(|_| {});
  }
}

/// What a host is and what runs on it. Unlike a `Snapshot`, two looks at a host that did not change give the same one.
///
/// To read one cleans its names, since a Mako or an agent from before saved and sent them as they came. `remote` lets
/// the traits below do that around what serde derives.
#[derive(Clone, Debug, Default, Deserialize, Eq, Getters, PartialEq, Serialize, WithSetters)]
#[getset(get = "pub", set_with = "pub")]
#[serde(default, remote = "Self")]
pub struct Inventory {
  /// The apps of a TrueNAS host.
  apps: Part<Vec<Container>>,
  /// One source for each program that runs containers.
  containers: Vec<Source<Container>>,
  facts: Facts,
  ports: Part<Vec<Port>>,
  /// One source for each package manager that Mako knows on this system, also those the host does not have.
  software: Vec<Source<Package>>,
}

impl Inventory {
  /// What the docs say about a host after this look. A part that this look could not read keeps what the docs said, and
  /// a port comes and goes only once two looks in a row agree, as in the change log. `before` holds the ports of the last
  /// look that could read them.
  #[must_use]
  pub fn shown_after(&self, before: &[Port], shown: Option<&Self>) -> Self {
    let Some(shown) = shown else {
      return self.clone();
    };
    let (facts, old) = (self.facts(), shown.facts());
    let facts = Facts::default()
      .with_addresses(kept(facts.addresses(), Some(old.addresses())))
      .with_computer(kept(facts.computer(), Some(old.computer())))
      .with_cpu(kept(facts.cpu(), Some(old.cpu())))
      .with_disks(kept(facts.disks(), Some(old.disks())))
      .with_gpus(kept(facts.gpus(), Some(old.gpus())))
      .with_kernel(kept(facts.kernel(), Some(old.kernel())))
      .with_memory(kept(facts.memory(), Some(old.memory())))
      .with_system(kept(facts.system(), Some(old.system())));
    Self::default()
      .with_apps(kept(self.apps(), Some(shown.apps())))
      .with_containers(kept_sources(self.containers(), shown.containers()))
      .with_facts(facts)
      .with_ports(ports(self.ports(), before, shown.ports()))
      .with_software(kept_sources(self.software(), shown.software()))
  }

  /// Makes each name that the host sent one short line, as `Snapshot::with_clean_names` does.
  #[must_use]
  pub fn with_clean_names(mut self) -> Self {
    let clean_all = |list: &mut Vec<Container>| list.iter_mut().for_each(Container::clean_names);
    self.apps.clean(clean_all);
    for source in &mut self.containers {
      clean_name(&mut source.name);
      source.items.clean(clean_all);
    }
    self.facts.clean_names();
    self.ports.clean(|ports| ports.iter_mut().for_each(Port::clean_names));
    for source in &mut self.software {
      clean_name(&mut source.name);
      source
        .items
        .clean(|packages| packages.iter_mut().for_each(Package::clean_names));
    }
    self
  }
}

impl<'de> Deserialize<'de> for Inventory {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    Self::deserialize(deserializer).map(Self::with_clean_names)
  }
}

impl Serialize for Inventory {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    Self::serialize(self, serializer)
  }
}

/// An inventory and when Mako or an agent took it.
#[derive(Clone, CopyGetters, Debug, Default, Deserialize, Eq, Getters, PartialEq, Serialize)]
pub struct Look {
  #[getset(get_copy = "pub")]
  at: i64,
  #[getset(get = "pub")]
  inventory: Inventory,
}

impl Look {
  /// Whether it is time for the next look at a host, an hour after the last one. A clock that was set back also makes it
  /// due, since that hour could take years.
  pub fn is_due(last: Option<i64>, now: i64) -> bool {
    last.is_none_or(|last| !(0..3_600_000).contains(&(now - last)))
  }

  pub const fn new(at: i64, inventory: Inventory) -> Self {
    Self {
      at,
      inventory,
    }
  }

  pub const fn with_at(mut self, at: i64) -> Self {
    self.at = at;
    self
  }
}

#[derive(Clone, CopyGetters, Debug, Deserialize, Eq, Getters, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Package {
  /// Whether a person asked for it by name, or nothing when its source cannot say.
  #[getset(get_copy = "pub")]
  is_chosen: Option<bool>,
  /// It ends in the architecture when that is not the one of the host.
  #[getset(get = "pub")]
  name: String,
  /// Absent when the program names none.
  #[getset(get = "pub")]
  version: Option<String>,
}

impl Package {
  pub fn new(name: impl Into<String>, version: Option<String>, is_chosen: Option<bool>) -> Self {
    Self {
      is_chosen,
      name: name.into(),
      version,
    }
  }

  pub(crate) fn clean_names(&mut self) {
    clean_name(&mut self.name);
    self.version.iter_mut().for_each(clean_name);
  }
}

/// One part of an inventory, or why it is not there.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(content = "value", rename_all = "snake_case", tag = "state")]
pub enum Part<T> {
  /// Why it could not be read, for Mako to show.
  Failed(String),
  /// The host has none of it.
  Missing,
  /// The user that reads this host may not see it. This says why.
  NoAccess(String),
  /// This kind of host never gives it.
  #[default]
  NotOffered,
  Read(T),
}

impl<T> Part<T> {
  /// Why it could not be read this time, if it could not.
  pub fn failure(&self) -> Option<&str> {
    match self {
      Self::Failed(reason) => Some(reason),
      _ => None,
    }
  }

  pub const fn read(&self) -> Option<&T> {
    match self {
      Self::Read(value) => Some(value),
      _ => None,
    }
  }

  fn clean(&mut self, clean: impl FnOnce(&mut T)) {
    match self {
      Self::Failed(reason) | Self::NoAccess(reason) => clean_reason(reason),
      Self::Missing | Self::NotOffered => {}
      Self::Read(value) => clean(value),
    }
  }
}

/// A port that listens.
#[derive(Clone, CopyGetters, Debug, Deserialize, Eq, Getters, PartialEq, Serialize, WithSetters)]
pub struct Port {
  #[getset(get_copy = "pub")]
  number: u16,
  /// The name of the program behind it, or nothing when the user that reads this host may not see that.
  #[getset(get = "pub", set_with = "pub")]
  program: Option<String>,
  #[getset(get_copy = "pub")]
  protocol: Protocol,
  #[getset(get = "pub")]
  reach: Reach,
}

impl Port {
  pub const fn new(number: u16, protocol: Protocol, reach: Reach) -> Self {
    Self {
      number,
      program: None,
      protocol,
      reach,
    }
  }

  pub(crate) fn clean_names(&mut self) {
    self.program.iter_mut().for_each(clean_name);
    if let Reach::Addresses(addresses) = &mut self.reach {
      addresses.iter_mut().for_each(clean_name);
    }
  }

  /// What tells it from the other ports of a host.
  pub(crate) const fn key(&self) -> (u16, Protocol) {
    (self.number, self.protocol)
  }
}

impl fmt::Display for Port {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(formatter, "{}/{}", self.number, self.protocol)
  }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
  Tcp,
  Udp,
}

impl fmt::Display for Protocol {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str(match self {
      Self::Tcp => "tcp",
      Self::Udp => "udp",
    })
  }
}

/// Who can reach a port.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(content = "addresses", rename_all = "snake_case", tag = "from")]
pub enum Reach {
  /// Whoever reaches one of these addresses of the host.
  Addresses(Vec<String>),
  /// Whoever reaches the host.
  Any,
  /// The host itself alone.
  Local,
}

/// What one package manager or one container program gave.
#[derive(Clone, Debug, Deserialize, Eq, Getters, PartialEq, Serialize)]
#[getset(get = "pub")]
pub struct Source<T> {
  items: Part<Vec<T>>,
  name: String,
}

impl<T> Source<T> {
  pub fn new(name: impl Into<String>, items: Part<Vec<T>>) -> Self {
    Self {
      items,
      name: name.into(),
    }
  }
}

/// Finds ports by their key. Of two with the same key it finds the first.
pub fn by_key<'a>(ports: impl IntoIterator<Item = &'a Port>) -> HashMap<(u16, Protocol), &'a Port> {
  let mut found = HashMap::new();
  for port in ports {
    found.entry(port.key()).or_insert(port);
  }
  found
}

/// Writes a size the same way on every computer, whatever its settings say.
pub fn size(bytes: u64) -> String {
  let gibibytes = bytes as f64 / f64::from(1 << 30);
  let (value, unit) = if gibibytes >= 1024.0 {
    (gibibytes / 1024.0, "TiB")
  } else if gibibytes >= 0.95 {
    (gibibytes, "GiB")
  } else {
    (gibibytes * 1024.0, "MiB")
  };
  let text = format!("{value:.1}");
  format!("{} {unit}", text.strip_suffix(".0").unwrap_or(&text))
}

fn kept<T: Clone>(new: &Part<T>, old: Option<&Part<T>>) -> Part<T> {
  match (new, old) {
    (Part::Failed(_) | Part::NoAccess(_), Some(old @ (Part::Missing | Part::Read(_)))) => old.clone(),
    _ => new.clone(),
  }
}

fn kept_sources<T: Clone>(new: &[Source<T>], old: &[Source<T>]) -> Vec<Source<T>> {
  let sources = new.iter().map(|source| {
    let old = old.iter().find(|old| old.name() == source.name());
    Source::new(source.name(), kept(source.items(), old.map(Source::items)))
  });
  sources.collect()
}

fn ports(new: &Part<Vec<Port>>, before: &[Port], shown: &Part<Vec<Port>>) -> Part<Vec<Port>> {
  let (Part::Read(new), Part::Read(shown)) = (new, shown) else {
    return kept(new, Some(shown));
  };
  let (is_new, was_before, was_shown) = (by_key(new), by_key(before), by_key(shown));
  let open = new.iter().filter_map(|port| {
    let Some(old) = was_shown.get(&port.key()) else {
      return was_before.contains_key(&port.key()).then(|| port.clone());
    };
    // The last program that anyone saw there, and not the one that only holds the port for it.
    let program = port.program().clone().filter(|name| !STARTERS.contains(&name.as_str()));
    let program = program
      .or_else(|| old.program().clone())
      .or_else(|| port.program().clone());
    Some(port.clone().with_program(program))
  });
  let closing = shown
    .iter()
    .filter(|port| !is_new.contains_key(&port.key()) && was_before.contains_key(&port.key()));
  let mut ports: Vec<Port> = open.chain(closing.cloned()).collect();
  ports.sort_by_key(Port::key);
  Part::Read(ports)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod inventory {
    use super::*;

    mod shown_after {
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{Facts, Package, Reach};

      fn open(ports: &[(u16, &str)]) -> Inventory {
        let ports = ports.iter().map(|(number, program)| {
          let program = Some((*program).to_owned()).filter(|program| !program.is_empty());
          Port::new(*number, Protocol::Tcp, Reach::Any).with_program(program)
        });
        Inventory::default().with_ports(Part::Read(ports.collect()))
      }

      #[test]
      fn it_keeps_the_ports_of_two_protocols_apart_and_the_first_of_two_programs() {
        let port = |protocol, program: &str| Port::new(53, protocol, Reach::Any).with_program(Some(program.into()));
        let open = |ports| Inventory::default().with_ports(Part::Read(ports));
        let (tcp, udp) = (port(Protocol::Tcp, "dns"), port(Protocol::Udp, "dnsmasq"));
        let shown = open(vec![tcp.clone(), port(Protocol::Tcp, "later"), udp.clone()]);
        let unnamed = Port::new(53, Protocol::Tcp, Reach::Any);
        let look = open(vec![udp, unnamed]);
        let before = look.ports().read().unwrap();
        assert_eq!(
          look.shown_after(before, Some(&shown)),
          open(vec![tcp, port(Protocol::Udp, "dnsmasq")])
        );
      }

      #[test]
      fn it_keeps_what_a_look_could_not_read() {
        let software = |items| vec![Source::new("apt", items), Source::new("flatpak", Part::Missing)];
        let packages = Part::Read(vec![Package::new("htop", None, None)]);
        let facts = Facts::default().with_kernel(Part::Read("6.1".into()));
        let first = Inventory::default().with_facts(facts).with_software(software(packages));
        let failed = Inventory::default()
          .with_facts(Facts::default().with_kernel(Part::Failed("no".into())))
          .with_software(software(Part::Failed("busy".into())));
        assert_eq!(failed.shown_after(&[], Some(&first)), first);
        assert_eq!(failed.shown_after(&[], None), failed);
      }

      #[test]
      fn it_waits_for_a_second_look_at_a_port() {
        // One look that failed is no look.
        let failed = || Inventory::default().with_ports(Part::Failed("no".into()));
        let looks = [
          open(&[(22, "sshd")]),
          open(&[(22, "systemd"), (4000, "")]),
          open(&[(22, ""), (5000, "")]),
          open(&[(5000, "web")]),
          open(&[(5000, "web")]),
          failed(),
          open(&[]),
          open(&[]),
          open(&[(6000, "")]),
          failed(),
          open(&[(6000, "")]),
        ];
        let expected = [
          open(&[(22, "sshd")]),
          open(&[(22, "sshd")]),
          open(&[(22, "sshd")]),
          open(&[(22, "sshd"), (5000, "web")]),
          open(&[(5000, "web")]),
          open(&[(5000, "web")]),
          open(&[(5000, "web")]),
          open(&[]),
          open(&[]),
          open(&[]),
          open(&[(6000, "")]),
        ];
        let (mut before, mut shown) = (Vec::new(), None);
        for (look, expected) in looks.iter().zip(expected) {
          shown = Some(look.shown_after(&before, shown.as_ref()));
          assert_eq!(shown.as_ref(), Some(&expected));
          if let Part::Read(ports) = look.ports() {
            before.clone_from(ports);
          }
        }
      }
    }

    mod with_clean_names {
      use pretty_assertions::assert_eq;
      use serde_json::{Value, json};

      use super::*;

      const MARKED: &str = "na\n\u{202e}me";

      /// An inventory that has this in the place of each text.
      fn inventory(name: &str) -> Value {
        let read = |value: Value| json!({"state": "read", "value": value});
        let port = json!({"number": 22, "program": name, "protocol": "tcp",
          "reach": {"from": "addresses", "addresses": [name]}});
        let container = json!({"description": name, "digest": name, "image": name, "is_running": true, "name": name,
          "ports": [port], "revision": name, "version": name});
        let package = json!({"is_chosen": true, "name": name, "version": name});
        json!({
          "apps": read(json!([container])),
          "containers": [{"items": read(json!([container])), "name": name}],
          "facts": {
            "addresses": read(json!([name])),
            "computer": read(json!(name)),
            "cpu": read(json!(name)),
            "disks": read(json!([{"name": name, "size": 1}])),
            "gpus": read(json!([name])),
            "kernel": read(json!(name)),
            "memory": {"state": "failed", "value": name},
            "system": {"state": "no_access", "value": name},
          },
          "ports": read(json!([port])),
          "software": [{"items": read(json!([package])), "name": name}],
        })
      }

      #[test]
      fn it_cleans_every_text_of_one_that_was_saved_before() {
        let text = inventory(MARKED).to_string();
        let read: Inventory = serde_json::from_str(&text).unwrap();
        let cleaned = serde_json::to_string(&read).unwrap();
        assert!(!cleaned.contains("\\n") && !cleaned.contains('\u{202e}'), "{cleaned}");
        assert_eq!(cleaned.matches("\"na me").count(), text.matches("\"na\\n").count());
      }

      #[test]
      fn it_leaves_names_that_are_fine() {
        for name in ["nginx", " two  spaces "] {
          let read: Inventory = serde_json::from_value(inventory(name)).unwrap();
          assert_eq!(serde_json::to_value(&read).unwrap(), inventory(name));
        }
      }
    }
  }

  mod look {
    use super::*;

    mod is_due {
      use super::*;

      #[test]
      fn it_waits_an_hour_and_not_for_a_clock_that_went_back() {
        let hour = 3_600_000;
        assert!(Look::is_due(None, 0));
        assert!(!Look::is_due(Some(hour), hour));
        assert!(!Look::is_due(Some(hour), 2 * hour - 1));
        assert!(Look::is_due(Some(hour), 2 * hour));
        assert!(Look::is_due(Some(hour), hour - 1));
      }
    }
  }

  mod size {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_writes_a_size_in_the_largest_unit_that_fits() {
      let sizes = [16 << 30, 1_000_204_886_016, 2_000_398_934_016, 512 << 20].map(size);
      assert_eq!(sizes, ["16 GiB", "931.5 GiB", "1.8 TiB", "512 MiB"]);
    }
  }
}
