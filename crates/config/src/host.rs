use std::fmt;

use getset::{CopyGetters, Getters, WithSetters};
use mako_model::{ItemId, KnownAgent, SourceType, Target};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{
  DocsTab, Error, Layout, Panel,
  layout::{SavedSize, read_sizes},
  left_approval::Lenient,
};

/// The color of a host's dot and of its lines.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(into = "String", try_from = "String")]
pub enum Gem {
  #[default]
  Blue,
  Bone,
  Coral,
  /// A color of the user's own, as red, green and blue bytes.
  Custom(u32),
  Gold,
  Green,
  Lime,
  Pink,
  Teal,
}

impl Gem {
  pub const ALL: [Self; 8] = [
    Self::Blue,
    Self::Gold,
    Self::Green,
    Self::Pink,
    Self::Coral,
    Self::Lime,
    Self::Teal,
    Self::Bone,
  ];
}

impl fmt::Display for Gem {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::Custom(color) => write!(formatter, "#{color:06x}"),
      preset => fmt::Debug::fmt(preset, formatter),
    }
  }
}

impl From<Gem> for String {
  fn from(gem: Gem) -> Self {
    gem.to_string().to_lowercase()
  }
}

impl TryFrom<String> for Gem {
  type Error = Error;

  fn try_from(name: String) -> Result<Self, Error> {
    let custom = || {
      let digits = name
        .strip_prefix('#')
        .filter(|digits| digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit()))?;
      u32::from_str_radix(digits, 16).ok().map(Self::Custom)
    };
    Self::ALL
      .into_iter()
      .find(|gem| gem.to_string().eq_ignore_ascii_case(&name))
      .or_else(custom)
      .ok_or_else(|| {
        Error::Invalid(format!(
          "{name} is not a color of a host. Use a name such as blue, or a color such as #6cc6ff."
        ))
      })
  }
}

#[derive(Clone, CopyGetters, Debug, Deserialize, Eq, Getters, PartialEq, Serialize, WithSetters)]
pub struct Host {
  /// Empty for the computer Mako runs on.
  #[getset(get = "pub")]
  #[serde(default, skip_serializing_if = "String::is_empty")]
  address: String,
  /// The agent that approved this Mako. `approval` says whether that counts.
  #[getset(set_with = "pub")]
  #[serde(
    default,
    deserialize_with = "crate::left_approval::lenient",
    skip_serializing_if = "Option::is_none"
  )]
  pub(crate) approval: Option<KnownAgent>,
  /// Absent only until the settings that hold this host pick one.
  #[serde(default)]
  pub(crate) color: Option<Gem>,
  /// A name for the CPU, which only the config file sets.
  #[getset(get = "pub")]
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) cpu_name: Option<String>,
  #[getset(get = "pub", set_with = "pub")]
  #[serde(default)]
  description: String,
  /// The part of its docs that its page showed last.
  #[getset(get_copy = "pub", set_with = "pub")]
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) docs_tab: Option<DocsTab>,
  /// The panels of `Panel::LATER` that its host view hides. A file with `panels` and without this is from a Mako that
  /// did not have them, so both show.
  #[serde(default, deserialize_with = "read_hidden", skip_serializing_if = "Vec::is_empty")]
  pub(crate) hidden_panels: Vec<Panel>,
  /// Stays the same over a rename. A host from a file that has none takes one made from its name, so that every program
  /// that reads the file finds the same.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) id: Option<ItemId>,
  /// The network interface its host view shows.
  #[getset(get = "pub", set_with = "pub")]
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) interface: Option<String>,
  /// The name that a TrueNAS key has there, for a key that Mako made.
  #[getset(get = "pub", set_with = "pub")]
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) key_name: Option<String>,
  /// The TrueNAS user that the key belongs to. It is absent until Mako asks, and empty when Mako asked and got no name.
  #[getset(get = "pub", set_with = "pub")]
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) key_owner: Option<String>,
  #[getset(get = "pub")]
  #[serde(default, deserialize_with = "read_layout", skip_serializing_if = "Option::is_none")]
  pub(crate) layout: Option<Layout<Panel>>,
  #[getset(get = "pub")]
  name: String,
  /// The panels its host view opens with, without those of `Panel::LATER`. It is absent until the user shows or hides
  /// one, and empty when all are hidden.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) panels: Option<Vec<Panel>>,
  /// Whether its page showed its docs last, in place of the live panels.
  #[getset(get_copy = "pub", set_with = "pub")]
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub(crate) shows_docs: bool,
  /// The sizes of the rows of its layout, as the file holds them. The layout has them too.
  #[serde(default, deserialize_with = "read_sizes", skip_serializing_if = "Vec::is_empty")]
  pub(crate) sizes: Vec<SavedSize<Panel>>,
  #[getset(get_copy = "pub")]
  source: SourceType,
}

impl Host {
  pub fn new(name: &str, address: &str, source: SourceType) -> Result<Self, Error> {
    let address = match source {
      SourceType::Local => "",
      SourceType::Agent | SourceType::Ssh | SourceType::TrueNas => address.trim(),
    };
    let host = Self {
      address: address.to_owned(),
      approval: None,
      color: None,
      cpu_name: None,
      description: String::new(),
      docs_tab: None,
      hidden_panels: Vec::new(),
      id: ItemId::random().ok(),
      interface: None,
      key_name: None,
      key_owner: None,
      layout: None,
      name: name.trim().to_owned(),
      panels: None,
      shows_docs: false,
      sizes: Vec::new(),
      source,
    };
    host.validate()?;
    Ok(host)
  }

  /// The agent that approved this Mako, for a host that has one.
  pub fn approval(&self) -> Option<&KnownAgent> {
    self.approval.as_ref().filter(|_| self.source == SourceType::Agent)
  }

  pub fn color(&self) -> Gem {
    self.color.unwrap_or_default()
  }

  pub fn endpoint(&self) -> Result<(String, Option<u16>), Error> {
    Ok(self.target().endpoint()?)
  }

  /// What tells this host apart from others, also after a rename.
  pub fn id(&self) -> ItemId {
    self.id.unwrap_or_else(|| id_of(&self.name))
  }

  /// The panels its host view opens with, or nothing until the user shows or hides one.
  pub fn panels(&self) -> Option<Vec<Panel>> {
    let mut panels = self.panels.clone()?;
    for panel in Panel::LATER {
      if !self.hidden_panels.contains(&panel) && !panels.contains(&panel) {
        panels.push(panel);
      }
    }
    Some(panels)
  }

  /// What the code that reads hosts needs to know about this one.
  pub fn target(&self) -> Target {
    Target::new(&self.name, &self.address, self.source).with_key_owner(self.key_owner.clone())
  }

  pub fn url(&self) -> Result<Url, Error> {
    Ok(self.target().url()?)
  }

  pub fn validate(&self) -> Result<(), Error> {
    let is_local = self.source == SourceType::Local;
    if is_local && self.name.trim().is_empty() {
      return Err(Error::Invalid("Give the host a name first.".into()));
    }
    if !is_local && (self.name.trim().is_empty() || self.address.trim().is_empty()) {
      return Err(Error::Invalid("Give the host a name and an address first.".into()));
    }
    if self
      .name
      .chars()
      .chain(self.address.chars())
      .chain(self.description.chars())
      .chain(self.key_name.iter().flat_map(|name| name.chars()))
      .chain(self.key_owner.iter().flat_map(|owner| owner.chars()))
      .any(char::is_control)
    {
      return Err(Error::Invalid(
        "Names and addresses cannot hold control characters.".into(),
      ));
    }
    match self.source {
      SourceType::Local => Ok(()),
      SourceType::TrueNas => self.url().map(|_| ()),
      SourceType::Agent | SourceType::Ssh => self.endpoint().map(|_| ()),
    }
  }

  pub fn with_color(mut self, color: Gem) -> Self {
    self.color = Some(color);
    self
  }

  /// Takes a layout with its sizes, or clears both.
  pub fn with_layout(mut self, layout: Option<Layout<Panel>>) -> Self {
    self.sizes = layout.as_ref().map(Layout::sizes).unwrap_or_default();
    self.layout = layout;
    self
  }

  /// Sets which panels its host view opens with.
  pub fn with_panels(mut self, panels: Option<Vec<Panel>>) -> Self {
    let is_later = |panel: &Panel| Panel::LATER.contains(panel);
    self.hidden_panels = panels.as_ref().map_or_else(Vec::new, |shown| {
      let later = Panel::LATER.into_iter();
      later.filter(|panel| !shown.contains(panel)).collect()
    });
    self.panels = panels.map(|shown| shown.into_iter().filter(|panel| !is_later(panel)).collect());
    self
  }
}

/// The ID of a host that has none in the file, made from its name by FNV-1a, which gives the same in every version.
fn id_of(name: &str) -> ItemId {
  let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
    (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
  });
  hash.to_be_bytes().into()
}

/// Leaves out what this version does not know.
fn read_hidden<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Panel>, D::Error> {
  let Lenient::Known(names) = Lenient::<Vec<Lenient<Panel>>>::deserialize(deserializer)? else {
    log::warn!("the hidden panels of a host are damaged, so Mako shows them");
    return Ok(Vec::new());
  };
  let panels = names.into_iter().filter_map(|name| match name {
    Lenient::Known(panel) => Some(panel),
    Lenient::Other(_) => None,
  });
  Ok(panels.collect())
}

fn read_layout<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Layout<Panel>>, D::Error> {
  if let Lenient::Known(names) = Lenient::deserialize(deserializer)?
    && let Some(layout) = Layout::from_names(names)
  {
    return Ok(Some(layout));
  }
  log::warn!("a host has an invalid layout, so Mako will use the panel order");
  Ok(None)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod gem {
    use super::*;

    mod try_from {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_back_the_name_it_writes() {
        for gem in Gem::ALL.into_iter().chain([Gem::Custom(0x00_6c_ff)]) {
          assert_eq!(Gem::try_from(String::from(gem)).unwrap(), gem);
        }
        assert_eq!(String::from(Gem::Custom(0x00_6c_ff)), "#006cff");
        for wrong in ["purple", "#fff", "#+12345", ""] {
          assert!(Gem::try_from(wrong.to_owned()).is_err(), "{wrong}");
        }
      }
    }
  }

  mod host {
    use super::*;

    mod endpoint {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_a_user_only_for_ssh() {
        let host = Host::new("pi", "me@pi.lan:2222", SourceType::Ssh).unwrap();
        assert_eq!(host.endpoint().unwrap(), ("me@pi.lan".into(), Some(2222)));
        assert!(Host::new("pi", "me@pi.lan", SourceType::Agent).is_err());
      }

      #[test]
      fn it_reads_ipv6_addresses() {
        let bare = Host::new("pi", "fd00::9", SourceType::Agent).unwrap();
        assert_eq!(bare.endpoint().unwrap(), ("fd00::9".into(), None));
        let port = Host::new("pi", "[fd00::9]:7000", SourceType::Agent).unwrap();
        assert_eq!(port.endpoint().unwrap(), ("fd00::9".into(), Some(7000)));
      }

      #[test]
      fn it_refuses_a_query_and_a_fragment() {
        for address in [
          "box.lan?lab:2222",
          "box.lan#lab:2222",
          "box.lan:2222#",
          "sam@box.lan#lab",
        ] {
          assert!(Host::new("box", address, SourceType::Ssh).is_err(), "{address}");
        }
      }

      #[test]
      fn it_refuses_addresses_ssh_would_read_as_options() {
        for address in [
          "-oProxyCommand=id",
          "-l@pi.lan",
          "pi.lan/path",
          "ssh://pi.lan",
          "a:b@pi.lan",
        ] {
          assert!(Host::new("pi", address, SourceType::Ssh).is_err(), "{address}");
        }
      }
    }

    mod id {
      use pretty_assertions::assert_eq;

      use super::*;

      fn read(name: &str) -> Host {
        toml_edit::de::from_str(&format!("name = \"{name}\"\nsource = \"local\"")).unwrap()
      }

      #[test]
      fn it_gives_a_new_host_a_new_one() {
        let new = || Host::new("pi", "pi.lan", SourceType::Agent).unwrap();
        assert_ne!(new().id(), new().id());
      }

      #[test]
      fn it_makes_the_same_one_from_a_name_when_the_file_has_none() {
        // Other programs and older settings know the host by this one, so it can never change.
        assert_eq!(read("pi").id().to_string(), "08d53f07b5755532");
        assert_ne!(read("pi").id(), read("berry").id());
      }
    }

    mod new {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_needs_no_address_for_this_machine() {
        for address in ["", "desk.lan"] {
          assert_eq!(Host::new("desk", address, SourceType::Local).unwrap().address(), "");
        }
        assert!(Host::new(" ", "", SourceType::Local).is_err());
        assert!(Host::new("desk", "", SourceType::Agent).is_err());
      }
    }

    mod url {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_assumes_https() {
        let host = Host::new("nas", "nas.lan", SourceType::TrueNas).unwrap();
        assert_eq!(host.url().unwrap().as_str(), "https://nas.lan/");
      }

      #[test]
      fn it_refuses_paths_and_embedded_secrets() {
        for address in [
          "ftp://nas.lan",
          "https://a:b@nas.lan",
          "https://nas.lan/ui",
          "https://nas.lan/?key=1",
        ] {
          assert!(Host::new("nas", address, SourceType::TrueNas).is_err(), "{address}");
        }
      }
    }

    mod validate {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_refuses_control_characters_in_the_owner_of_a_key() {
        let host = Host::new("nas", "nas.lan", SourceType::TrueNas).unwrap();
        let owned = host.clone().with_key_owner(Some("sam=,é".into()));
        assert!(owned.validate().is_ok());
        assert_eq!(owned.target().key_owner().as_deref(), Some("sam=,é"));
        assert!(host.clone().with_key_owner(Some("sam\n".into())).validate().is_err());
        assert!(host.with_key_name(Some("mako\0".into())).validate().is_err());
      }
    }
  }
}
