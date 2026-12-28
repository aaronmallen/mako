//! The hosts of Mako as the watcher reads them.

use std::collections::HashMap;

use mako_config::{Host, Keyring, Settings, SourceType};
use mako_model::{HostSource, Item, ItemId, Secret, WatchedHost};
use mako_store::Store;

/// The keys that the keyring gave last, so that a keyring that locks stops no host that runs.
#[derive(Default)]
pub struct Keys(HashMap<ItemId, Secret>);

impl Keys {
  /// The hosts of these settings that the watcher can read. It leaves out this computer, which has no address, and a
  /// TrueNAS host that Mako did not finish: one with no trusted certificate or no owner of its key. A host whose key the
  /// keyring does not give has none, and waits for it.
  pub fn watched(
    &mut self,
    settings: &Settings,
    keyring: &dyn Keyring,
    store: &Store,
  ) -> Result<Vec<Item<WatchedHost>>, mako_store::Error> {
    let mut watched = Vec::new();
    for host in settings.hosts() {
      let source = match host.source() {
        SourceType::Agent => HostSource::Agent,
        SourceType::Local => continue,
        SourceType::Ssh => HostSource::Ssh,
        SourceType::TrueNas => {
          let Some(certificate) = store.certificate(host.name())? else {
            continue;
          };
          let Some(key_owner) = host.key_owner().clone().filter(|owner| !owner.is_empty()) else {
            continue;
          };
          HostSource::TrueNas {
            certificate,
            key: self.key(keyring, host),
            key_owner,
          }
        }
      };
      let value = WatchedHost::new(host.name(), host.address(), source);
      match value.check() {
        Ok(()) => watched.push(Item::new(host.id(), value)),
        Err(error) => log::warn!("the watcher leaves out {}, since this is wrong: {error}", host.name()),
      }
    }
    self.0.retain(|id, _| watched.iter().any(|host| host.id() == *id));
    Ok(watched)
  }

  /// The key of a host from the keyring, or the one it gave last while it does not answer.
  fn key(&mut self, keyring: &dyn Keyring, host: &Host) -> Option<Secret> {
    match keyring.load(host) {
      Ok(Some(key)) => {
        let key = Secret::new(key.as_str());
        self.0.insert(host.id(), key.clone());
        Some(key)
      }
      Ok(None) => {
        self.0.remove(&host.id());
        None
      }
      Err(error) => {
        log::warn!("the keyring does not give the key of a host: {error}");
        self.0.get(&host.id()).cloned()
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use std::sync::atomic::Ordering;

  use mako_config::Keyring;

  use super::*;
  use crate::monitor::tests::monitor::StandIn;

  mod keys {
    use super::*;

    mod watched {
      use pretty_assertions::assert_eq;

      use super::*;

      fn sources(hosts: &[Item<WatchedHost>]) -> Vec<(&str, &HostSource)> {
        hosts
          .iter()
          .map(|host| (host.value().name().as_str(), host.value().source()))
          .collect()
      }

      fn true_nas(key: Option<&str>) -> HostSource {
        HostSource::TrueNas {
          certificate: "ab".repeat(32),
          key: key.map(Secret::new),
          key_owner: "root".into(),
        }
      }

      #[test]
      fn it_keeps_the_last_key_while_the_keyring_does_not_answer() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("history.db")).unwrap();
        store.trust("nas", &"ab".repeat(32)).unwrap();
        let nas = Host::new("nas", "nas.lan", SourceType::TrueNas)
          .unwrap()
          .with_key_owner(Some("root".into()));
        let settings = Settings::default().with_host(nas.clone()).unwrap();
        let keyring = StandIn::default();
        keyring.save(&nas, "zq-key").unwrap();
        let mut keys = Keys::default();
        let mut watched = || keys.watched(&settings, &keyring, &store).unwrap();
        assert_eq!(sources(&watched()), [("nas", &true_nas(Some("zq-key")))]);
        keyring.is_locked.store(true, Ordering::SeqCst);
        assert_eq!(sources(&watched()), [("nas", &true_nas(Some("zq-key")))]);
        keyring.is_locked.store(false, Ordering::SeqCst);
        keyring.delete(&nas).unwrap();
        assert_eq!(sources(&watched()), [("nas", &true_nas(None))]);
      }

      #[test]
      fn it_leaves_out_this_computer_and_a_truenas_host_that_mako_did_not_finish() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(&folder.path().join("history.db")).unwrap();
        let host = |name, address, source| Host::new(name, address, source).unwrap();
        let hosts = [
          host("desk", "", SourceType::Local),
          host("pi", "pi.lan", SourceType::Agent),
          host("box", "sam@box.lan", SourceType::Ssh),
          host("nas", "nas.lan", SourceType::TrueNas),
          host("tank", "tank.lan", SourceType::TrueNas).with_key_owner(Some("root".into())),
        ];
        let settings = hosts.iter().fold(Settings::default(), |settings, host| {
          settings.with_host(host.clone()).unwrap()
        });
        // The owner of the key is missing on one, and the trusted certificate on the other.
        store.trust("nas", &"ab".repeat(32)).unwrap();
        let watched = Keys::default().watched(&settings, &StandIn::default(), &store).unwrap();
        assert_eq!(
          sources(&watched),
          [("pi", &HostSource::Agent), ("box", &HostSource::Ssh)]
        );
        let ids: Vec<_> = watched.iter().map(Item::id).collect();
        assert_eq!(ids, [hosts[1].id(), hosts[2].id()]);
      }
    }
  }
}
