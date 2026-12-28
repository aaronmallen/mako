use std::fmt;

use getset::{CopyGetters, Getters, WithSetters};
use serde::{Deserialize, Serialize};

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
  /// The tag of the image, or the version of an app.
  #[getset(get = "pub")]
  version: Option<String>,
}

impl Container {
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

/// What a host is and what runs on it. Unlike a `Snapshot`, two looks at a host that did not change give the same one.
#[derive(Clone, Debug, Default, Deserialize, Eq, Getters, PartialEq, Serialize, WithSetters)]
#[getset(get = "pub", set_with = "pub")]
#[serde(default)]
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

#[cfg(test)]
mod tests {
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
