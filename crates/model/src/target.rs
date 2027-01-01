use std::fmt;

use getset::{CopyGetters, Getters, WithSetters};
use serde::{Deserialize, Serialize};
use url::Url;

/// Why an address is no good, in words for the user. It never repeats the address, since that can hold a password.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{0}")]
pub struct AddressError(&'static str);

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

/// A host to read: what a source needs to know to connect to it.
#[derive(Clone, CopyGetters, Debug, Getters, WithSetters)]
pub struct Target {
  #[getset(get = "pub")]
  address: String,
  /// The TrueNAS user that the key belongs to. It is absent until Mako asks, and empty when Mako asked and got no name.
  #[getset(get = "pub", set_with = "pub")]
  key_owner: Option<String>,
  #[getset(get = "pub")]
  name: String,
  #[getset(get_copy = "pub")]
  source: SourceType,
}

impl Target {
  pub fn new(name: &str, address: &str, source: SourceType) -> Self {
    Self {
      address: address.to_owned(),
      key_owner: None,
      name: name.to_owned(),
      source,
    }
  }

  /// The host to connect to, with the user in front for SSH, and the port.
  pub fn endpoint(&self) -> Result<(String, Option<u16>), AddressError> {
    let invalid = || AddressError("use an address such as box.lan or box.lan:7332");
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
    if user.starts_with('-')
      || url.password().is_some()
      || !matches!(url.path(), "" | "/")
      || url.query().is_some()
      || url.fragment().is_some()
    {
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

  /// The web page of a TrueNAS host.
  pub fn url(&self) -> Result<Url, AddressError> {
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
      .ok_or(AddressError(
        "use the address of the TrueNAS web page, such as https://nas.lan",
      ))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod target {
    use super::*;

    /// Checks that an error gives an example and no word of the address.
    fn check(error: &AddressError, example: &str) {
      let printed = format!("{error} {error:?}");
      assert!(printed.contains(example) && !printed.contains("0000"), "{printed}");
    }

    mod endpoint {
      use super::*;

      #[test]
      fn it_repeats_no_secret_of_a_wrong_address() {
        for address in ["sam:0000@box.lan", "box.lan/?key=0000", "https://sam:0000@box.lan"] {
          let error = Target::new("box", address, SourceType::Agent).endpoint().unwrap_err();
          check(&error, "box.lan:7332");
        }
      }
    }

    mod url {
      use super::*;

      #[test]
      fn it_repeats_no_secret_of_a_wrong_address() {
        for address in ["https://sam:0000@nas.lan", "https://nas.lan/?key=0000"] {
          let error = Target::new("nas", address, SourceType::TrueNas).url().unwrap_err();
          check(&error, "https://nas.lan");
        }
      }
    }
  }
}
