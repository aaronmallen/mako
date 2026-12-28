use std::fmt;

use getset::Getters;
use serde::{Deserialize, Serialize};
use url::Url;

use super::{
  ListKind, Named,
  check::{self, CheckError, Field, Problem},
};
use crate::Secret;

/// How many characters an address has at most.
const ADDRESS: usize = 2000;

/// A place that alerts go to.
#[derive(Clone, Debug, Deserialize, Eq, Getters, PartialEq, Serialize)]
#[getset(get = "pub")]
pub struct Destination {
  name: String,
  service: Service,
}

impl Destination {
  pub fn new(name: &str, service: Service) -> Self {
    Self {
      name: name.trim().to_owned(),
      service,
    }
  }

  pub fn check(&self) -> Result<(), CheckError> {
    check::line(Field::Name, &self.name, check::NAME)
  }

  /// Checks that each secret is there, for a destination that the watcher is about to keep.
  pub fn check_secrets(&self) -> Result<(), CheckError> {
    let field = match &self.service {
      Service::Discord {
        address: None,
      }
      | Service::Webhook {
        address: None, ..
      } => Field::Address,
      Service::PagerDuty {
        key: None, ..
      }
      | Service::Sentry {
        dsn: None,
      } => Field::Key,
      Service::Webhook {
        header: Some(Header {
          value: None, ..
        }),
        ..
      } => Field::HeaderValue,
      _ => return Ok(()),
    };
    Err(CheckError::new(field, Problem::Missing))
  }

  pub fn shown(&self) -> ShownDestination {
    ShownDestination {
      name: self.name.clone(),
      service: self.service.shown(),
    }
  }
}

impl Named for Destination {
  const LIST: ListKind = ListKind::Destinations;

  fn name(&self) -> &str {
    &self.name
  }
}

/// A header that a webhook gets with each message.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Header {
  pub name: String,
  pub value: Option<Secret>,
}

/// The scheme, host and port of an address. The rest of the address can hold a secret, and so can a user name and
/// password, so this type has no way to keep them, also when it comes from a message.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(into = "String", try_from = "String")]
pub struct Origin(String);

impl Origin {
  /// Takes what may be shown from an address, if it is one at `http` or `https`.
  pub fn of(address: &str) -> Option<Self> {
    let url = Url::parse(address.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| Self(url.origin().ascii_serialization()))
  }

  /// Whether others on the network can read what goes there.
  pub fn is_plain(&self) -> bool {
    self.0.starts_with("http://")
  }
}

impl fmt::Display for Origin {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str(&self.0)
  }
}

impl From<Origin> for String {
  fn from(origin: Origin) -> Self {
    origin.0
  }
}

impl TryFrom<String> for Origin {
  type Error = &'static str;

  fn try_from(address: String) -> Result<Self, Self::Error> {
    Self::of(&address).ok_or("this is not the start of a web address")
  }
}

/// The address that the watcher calls every minute, so that a service can tell when the watcher itself is gone.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Outside {
  pub address: Secret,
}

impl Outside {
  pub fn check(&self) -> Result<(), CheckError> {
    check::line(Field::Address, self.address.expose(), ADDRESS)
  }

  pub fn shown(&self) -> Option<Origin> {
    Origin::of(self.address.expose())
  }
}

/// Where a PagerDuty account lives.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Region {
  Eu,
  #[default]
  Us,
}

/// The service behind a destination, with what it takes to reach it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
  Discord {
    address: Option<Secret>,
  },
  PagerDuty {
    key: Option<Secret>,
    region: Region,
  },
  Sentry {
    dsn: Option<Secret>,
  },
  Webhook {
    address: Option<Secret>,
    /// None takes a header away. A header with no value keeps the value that is there.
    header: Option<Header>,
  },
}

impl Service {
  fn shown(&self) -> ShownService {
    let origin = |address: &Option<Secret>| address.as_ref().and_then(|address| Origin::of(address.expose()));
    match self {
      Self::Discord {
        address,
      } => ShownService::Discord {
        address: origin(address),
      },
      Self::PagerDuty {
        key,
        region,
      } => ShownService::PagerDuty {
        has_key: key.is_some(),
        region: *region,
      },
      Self::Sentry {
        dsn,
      } => ShownService::Sentry {
        address: origin(dsn),
      },
      Self::Webhook {
        address,
        header,
      } => ShownService::Webhook {
        address: origin(address),
        header: header.as_ref().map(|header| header.name.clone()),
      },
    }
  }
}

/// A destination as a Mako sees it.
#[derive(Clone, Debug, Deserialize, Eq, Getters, PartialEq, Serialize)]
#[getset(get = "pub")]
pub struct ShownDestination {
  name: String,
  service: ShownService,
}

impl Named for ShownDestination {
  const LIST: ListKind = ListKind::Destinations;

  fn name(&self) -> &str {
    &self.name
  }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShownService {
  Discord {
    address: Option<Origin>,
  },
  PagerDuty {
    has_key: bool,
    region: Region,
  },
  Sentry {
    address: Option<Origin>,
  },
  Webhook {
    address: Option<Origin>,
    /// The name of its secret header.
    header: Option<String>,
  },
}
