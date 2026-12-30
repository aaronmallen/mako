//! Change a copy of a stopped watcher's file. Only the old file supplies secrets.

use std::collections::HashSet;

use mako_model::{
  Destination, Header, Item, ItemId, Rule, RuleHosts, Service, Setup, Unusable, WatchedHost, check_name,
};

use crate::{
  Alerts, Now,
  edit::known,
  store::{Contents, parse},
};

#[derive(Debug, thiserror::Error)]
pub enum ReplaceError {
  #[error("The rules or destinations of this setup are not valid.")]
  Invalid,
  #[error(transparent)]
  Old(#[from] Unusable),
  #[error("Mako could not write the watcher file.")]
  Write(#[from] serde_json::Error),
}

pub struct Replacement {
  /// Names and kinds only. Those with no matching ID wait in Mako for their secrets.
  pub destinations: Vec<Item<Destination>>,
  pub hosts: Vec<Item<WatchedHost>>,
  pub omitted: Vec<ItemId>,
  pub rules: Vec<Item<Rule>>,
}

impl Replacement {
  pub fn apply(self, old: Option<&[u8]>, now: Now) -> Result<Vec<u8>, ReplaceError> {
    let mut contents = old.map(parse).transpose()?.unwrap_or_else(Contents::new);
    let setup = self.checked(&contents.setup)?;
    let mut alerts = Alerts::restore(now, contents.setup.clone(), contents.alerts.drain(..));
    contents.deliveries.resume(now);
    contents.deliveries.set_setup(now, &contents.setup, alerts.open());
    // No alert carries across an import, even when the new rule asks the same question.
    let changes = alerts.set_setup(now, Setup::default());
    contents.deliveries.take_changes(now, changes);
    contents.deliveries.set_setup(now, &setup, alerts.open());
    contents.setup = setup;
    contents.changes = contents.changes.checked_add(1).ok_or(ReplaceError::Invalid)?;
    Ok(serde_json::to_vec(&contents)?)
  }

  fn checked(self, old: &Setup) -> Result<Setup, ReplaceError> {
    let mut ids = HashSet::new();
    if !self
      .hosts
      .iter()
      .map(Item::id)
      .chain(self.omitted.iter().copied())
      .chain(self.destinations.iter().map(Item::id))
      .chain(self.rules.iter().map(Item::id))
      .chain(old.outside.iter().map(Item::id))
      .all(|id| ids.insert(id))
    {
      return Err(ReplaceError::Invalid);
    }
    let mut destinations = Vec::new();
    for item in &self.destinations {
      let value = item.value().clone().checked().map_err(|_| ReplaceError::Invalid)?;
      check_name(&value, Some(item.id()), &self.destinations).map_err(|_| ReplaceError::Invalid)?;
      if !is_empty(value.service()) {
        return Err(ReplaceError::Invalid);
      }
      if let Some(known) = old.destinations.iter().find(|other| other.id() == item.id()) {
        if known.value().name().to_lowercase() != value.name().to_lowercase()
          || !matches_service(known.value().service(), value.service())
        {
          return Err(ReplaceError::Invalid);
        }
        destinations.push(if known.value().name() == value.name() {
          known.clone()
        } else {
          known.changed(Destination::new(value.name(), known.value().service().clone()))
        });
      }
    }
    let mut rules = Vec::new();
    for item in &self.rules {
      let rule = item.value();
      let hosts = match rule.hosts() {
        RuleHosts::Every => RuleHosts::Every,
        RuleHosts::Some(ids) => {
          RuleHosts::Some(known(ids, &self.hosts, &self.omitted).map_err(|_| ReplaceError::Invalid)?)
        }
      };
      let targets = known(rule.destinations(), &self.destinations, &[]).map_err(|_| ReplaceError::Invalid)?;
      rules.push(item.map(|rule| Rule::new(rule.name(), rule.condition(), hosts, targets, rule.starter())));
    }
    Setup {
      destinations,
      hosts: self.hosts,
      outside: old.outside.clone(),
      rules,
    }
    .checked()
    .map_err(|_| ReplaceError::Invalid)
  }
}

fn is_empty(service: &Service) -> bool {
  matches!(
    service,
    Service::Discord {
      address: None
    } | Service::PagerDuty {
      key: None,
      ..
    } | Service::Sentry {
      dsn: None
    } | Service::Webhook {
      address: None,
      header: None
        | Some(Header {
          value: None,
          ..
        })
    }
  )
}

fn matches_service(old: &Service, new: &Service) -> bool {
  match (old, new) {
    (
      Service::Discord {
        ..
      },
      Service::Discord {
        ..
      },
    )
    | (
      Service::Sentry {
        ..
      },
      Service::Sentry {
        ..
      },
    ) => true,
    (
      Service::PagerDuty {
        region: a, ..
      },
      Service::PagerDuty {
        region: b, ..
      },
    ) => a == b,
    (
      Service::Webhook {
        header: a, ..
      },
      Service::Webhook {
        header: b, ..
      },
    ) => a.as_ref().map(|h| &h.name) == b.as_ref().map(|h| &h.name),
    _ => false,
  }
}
