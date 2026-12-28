use std::fmt;

use getset::{CopyGetters, Getters, WithSetters};
use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};
use url::Url;

use crate::{Error, Panel};

/// The color of a host's gem and of its lines.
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
          "{name} is not a gem color. Use a name such as blue, or a color such as #6cc6ff."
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
  name: String,
  /// The panels its host view opens with. It is absent until the user shows or hides one, and empty when all are hidden.
  #[getset(get = "pub", set_with = "pub")]
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub(crate) panels: Option<Vec<Panel>>,
  #[getset(get_copy = "pub")]
  source: SourceType,
  /// Whether the user chose this host as the watcher. `Settings::watcher` says whether that counts.
  #[serde(default, deserialize_with = "flag", skip_serializing_if = "std::ops::Not::not")]
  pub(crate) watcher: bool,
}

impl Host {
  pub fn new(name: &str, address: &str, source: SourceType) -> Result<Self, Error> {
    let address = match source {
      SourceType::Local => "",
      SourceType::Agent | SourceType::Ssh | SourceType::TrueNas => address.trim(),
    };
    let host = Self {
      address: address.to_owned(),
      color: None,
      cpu_name: None,
      description: String::new(),
      interface: None,
      key_name: None,
      key_owner: None,
      name: name.trim().to_owned(),
      panels: None,
      source,
      watcher: false,
    };
    host.validate()?;
    Ok(host)
  }

  pub fn color(&self) -> Gem {
    self.color.unwrap_or_default()
  }

  pub fn endpoint(&self) -> Result<(String, Option<u16>), Error> {
    let invalid = || {
      Error::Invalid(format!(
        "{}: use an address such as box.lan or box.lan:7332",
        self.address
      ))
    };
    if self.address.parse::<std::net::Ipv6Addr>().is_ok() {
      return Ok((self.address.clone(), None));
    }
    if self.address.contains("://") {
      return Err(invalid());
    }
    let url = Url::parse(&format!("ssh://{}", self.address)).map_err(|_| invalid())?;
    let host = url
      .host_str()
      .filter(|host| !host.starts_with('-'))
      .ok_or_else(invalid)?;
    let user = url.username();
    if user.starts_with('-') || url.password().is_some() || !matches!(url.path(), "" | "/") || url.query().is_some() {
      return Err(invalid());
    }
    if user.is_empty() {
      return Ok((host.trim_matches(['[', ']']).to_owned(), url.port()));
    }
    if self.source != SourceType::Ssh {
      return Err(invalid());
    }
    Ok((format!("{user}@{}", host.trim_matches(['[', ']'])), url.port()))
  }

  pub fn url(&self) -> Result<Url, Error> {
    let source = if self.address.contains("://") {
      self.address.clone()
    } else {
      format!("https://{}", self.address)
    };
    Url::parse(&source)
      .ok()
      .filter(|url| {
        matches!(url.scheme(), "http" | "https")
          && url.host_str().is_some()
          && url.username().is_empty()
          && url.password().is_none()
          && url.path() == "/"
          && url.query().is_none()
          && url.fragment().is_none()
      })
      .ok_or_else(|| {
        Error::Invalid(format!(
          "{}: use the address of the TrueNAS web page, such as https://nas.lan",
          self.address
        ))
      })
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
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceType {
  #[default]
  Agent,
  /// The computer Mako runs on.
  Local,
  Ssh,
  TrueNas,
}

impl SourceType {
  /// Whether this source cannot connect without a token.
  pub const fn needs_token(self) -> bool {
    matches!(self, Self::TrueNas)
  }

  /// Whether the keyring may hold a token for this source. An agent host has one if Mako 26.12.1 added it.
  pub const fn uses_keyring(self) -> bool {
    matches!(self, Self::Agent | Self::TrueNas)
  }
}

impl fmt::Display for SourceType {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str(match self {
      Self::Agent => "Agent",
      Self::Local => "This machine",
      Self::Ssh => "SSH",
      Self::TrueNas => "TrueNAS API",
    })
  }
}

/// Reads a flag, and takes anything else that somebody wrote there as off.
fn flag<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
  #[derive(Deserialize)]
  #[serde(untagged)]
  enum Flag {
    Is(bool),
    Other(IgnoredAny),
  }

  Ok(matches!(Flag::deserialize(deserializer)?, Flag::Is(true)))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod gem {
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

    mod new {
      use super::*;

      #[test]
      fn it_needs_no_address_for_this_machine() {
        assert!(Host::new("desk", "", SourceType::Local).is_ok());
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
      use super::*;

      #[test]
      fn it_refuses_control_characters_in_the_owner_of_a_key() {
        let host = Host::new("nas", "nas.lan", SourceType::TrueNas).unwrap();
        assert!(host.clone().with_key_owner(Some("sam=,é".into())).validate().is_ok());
        assert!(host.clone().with_key_owner(Some("sam\n".into())).validate().is_err());
        assert!(host.with_key_name(Some("mako\0".into())).validate().is_err());
      }
    }
  }
}
