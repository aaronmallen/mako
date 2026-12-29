use getset::Getters;
use serde::{Deserialize, Serialize};

use super::{
  ListKind, Named,
  check::{self, CheckError, Field, Problem},
};
use crate::{Secret, SourceType, Target};

/// How many characters the address of a host has at most.
const ADDRESS: usize = 260;

/// How the watcher reads a host.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostSource {
  Agent,
  /// The computer that the watcher and Mako run on. It has no address.
  Local,
  Ssh,
  TrueNas {
    /// The fingerprint of the certificate that the user trusts.
    certificate: String,
    key: Option<Secret>,
    /// The TrueNAS user that the key belongs to.
    key_owner: String,
  },
}

/// A host as a Mako sees it.
#[derive(Clone, Debug, Deserialize, Eq, Getters, PartialEq, Serialize)]
#[getset(get = "pub")]
pub struct ShownHost {
  address: String,
  name: String,
  source: ShownSource,
}

impl Named for ShownHost {
  const LIST: ListKind = ListKind::Hosts;

  fn name(&self) -> &str {
    &self.name
  }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShownSource {
  Agent,
  Local,
  Ssh,
  TrueNas {
    certificate: String,
    has_key: bool,
    key_owner: String,
  },
}

/// A host that the watcher watches.
#[derive(Clone, Debug, Deserialize, Eq, Getters, PartialEq, Serialize)]
#[getset(get = "pub")]
pub struct WatchedHost {
  address: String,
  name: String,
  source: HostSource,
}

impl WatchedHost {
  pub fn new(name: &str, address: &str, source: HostSource) -> Self {
    Self {
      address: address.trim().to_owned(),
      name: name.trim().to_owned(),
      source,
    }
  }

  /// Checks all but whether a key is there, since a changed host may leave it out.
  pub fn check(&self) -> Result<(), CheckError> {
    check::line(Field::Name, &self.name, check::NAME)?;
    if self.source == HostSource::Local {
      return Ok(());
    }
    check::line(Field::Address, &self.address, ADDRESS)?;
    let target = self.target();
    let wrong = |problem| CheckError::new(Field::Address, problem);
    let HostSource::TrueNas {
      certificate,
      key_owner,
      ..
    } = &self.source
    else {
      return target.endpoint().map(|_| ()).map_err(|_| wrong(Problem::WrongAddress));
    };
    let url = target.url().map_err(|_| wrong(Problem::WrongAddress))?;
    if url.scheme() != "https" {
      return Err(wrong(Problem::PlainHttp));
    }
    check::line(Field::KeyOwner, key_owner, check::NAME)?;
    if certificate.len() != 64 || !certificate.bytes().all(|digit| digit.is_ascii_hexdigit()) {
      return Err(CheckError::new(Field::Certificate, Problem::WrongCertificate));
    }
    Ok(())
  }

  /// Checks that the key is there, for a host that the watcher is about to read.
  pub fn check_secrets(&self) -> Result<(), CheckError> {
    match &self.source {
      HostSource::TrueNas {
        key: None, ..
      } => Err(CheckError::new(Field::Key, Problem::Missing)),
      _ => Ok(()),
    }
  }

  pub fn shown(&self) -> ShownHost {
    ShownHost {
      address: self.address.clone(),
      name: self.name.clone(),
      source: match &self.source {
        HostSource::Agent => ShownSource::Agent,
        HostSource::Local => ShownSource::Local,
        HostSource::Ssh => ShownSource::Ssh,
        HostSource::TrueNas {
          certificate,
          key,
          key_owner,
        } => ShownSource::TrueNas {
          certificate: certificate.clone(),
          has_key: key.is_some(),
          key_owner: key_owner.clone(),
        },
      },
    }
  }

  /// What the code that reads hosts has to know.
  pub fn target(&self) -> Target {
    let source = match &self.source {
      HostSource::Agent => SourceType::Agent,
      HostSource::Local => SourceType::Local,
      HostSource::Ssh => SourceType::Ssh,
      HostSource::TrueNas {
        key_owner, ..
      } => {
        return Target::new(&self.name, &self.address, SourceType::TrueNas).with_key_owner(Some(key_owner.clone()));
      }
    };
    Target::new(&self.name, &self.address, source)
  }

  /// The same host with no key, as the file of the watcher keeps it.
  pub fn without_key(&self) -> Self {
    let mut host = self.clone();
    if let HostSource::TrueNas {
      key, ..
    } = &mut host.source
    {
      *key = None;
    }
    host
  }
}

impl Named for WatchedHost {
  const LIST: ListKind = ListKind::Hosts;

  fn name(&self) -> &str {
    &self.name
  }
}
