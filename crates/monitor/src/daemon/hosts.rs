//! The hosts of Mako as the watcher reads them.

use std::collections::{HashMap, HashSet};

use mako_config::{Host, Keyring, Settings, SourceType};
use mako_model::{HostSource, Item, ItemId, RuleHosts, Secret, WatchedHost};
use mako_store::Store;

/// The keys that the keyring gave last, so that a keyring that locks stops no host that runs.
///
/// The system can ask the user each time a key is read, so the watcher reads the key of a host only once a rule covers
/// it, and then not again until the settings change.
#[derive(Default)]
pub struct Keys {
  kept: HashMap<ItemId, Secret>,
  /// The hosts whose key it read since the settings changed.
  read: HashSet<ItemId>,
}

impl Keys {
  /// Reads each key again when a rule needs it. Mako changed the settings, and maybe a key with them.
  pub fn forget_reads(&mut self) {
    self.read.clear();
  }

  /// The hosts of these settings that the watcher can read. It leaves out a TrueNAS host that Mako did not finish: one with no trusted certificate or no owner of its key. A host whose key the
  /// keyring does not give has none, and waits for it. `rules` are the hosts that each rule covers.
  pub fn watched(
    &mut self,
    settings: &Settings,
    keyring: &dyn Keyring,
    store: &Store,
    rules: &[RuleHosts],
  ) -> Result<Vec<Item<WatchedHost>>, mako_store::Error> {
    let mut sources = Vec::new();
    for host in settings.hosts() {
      let source = match host.source() {
        SourceType::Agent => HostSource::Agent,
        SourceType::Local => HostSource::Local,
        SourceType::Ssh => HostSource::Ssh,
        SourceType::TrueNas if settings.waiting().keys.contains(&host.id()) => continue,
        SourceType::TrueNas => {
          let Some(certificate) = store.certificate(host.name())? else {
            continue;
          };
          let Some(key_owner) = host.key_owner().clone().filter(|owner| !owner.is_empty()) else {
            continue;
          };
          HostSource::TrueNas {
            certificate,
            key: None,
            key_owner,
          }
        }
      };
      sources.push((host, source));
    }
    let is_covered = |host: &Host| rules.iter().any(|hosts| hosts.contains(host.id()));
    let hosts = sources.iter().map(|(host, _)| *host);
    let needed: Vec<_> = hosts
      .filter(|host| host.source() == SourceType::TrueNas && is_covered(host))
      .collect();
    self.read(keyring, needed);
    let mut watched = Vec::new();
    for (host, mut source) in sources {
      if let HostSource::TrueNas {
        key, ..
      } = &mut source
      {
        *key = self.kept.get(&host.id()).cloned();
      }
      let value = WatchedHost::new(host.name(), host.address(), source);
      match value.check() {
        Ok(()) => watched.push(Item::new(host.id(), value)),
        Err(error) => log::warn!("the watcher leaves out {}, since this is wrong: {error}", host.name()),
      }
    }
    self.kept.retain(|id, _| watched.iter().any(|host| host.id() == *id));
    Ok(watched)
  }

  /// Reads the keys of these hosts that it did not read since the settings changed. A host keeps the key that it had
  /// while the keyring does not answer.
  fn read(&mut self, keyring: &dyn Keyring, mut hosts: Vec<&Host>) {
    // Also after an error, so that a keyring that asks the user does not ask again and again.
    hosts.retain(|host| self.read.insert(host.id()));
    if hosts.is_empty() {
      return;
    }
    for (host, key) in hosts.iter().zip(keyring.load_all(&hosts)) {
      match key {
        Ok(Some(key)) => {
          self.kept.insert(host.id(), Secret::new(key.as_str()));
        }
        Ok(None) => {
          self.kept.remove(&host.id());
        }
        Err(error) => log::warn!("the keyring does not give the key of a host: {error}"),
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

      fn nas() -> (Host, Settings) {
        let nas = Host::new("nas", "nas.lan", SourceType::TrueNas)
          .unwrap()
          .with_key_owner(Some("root".into()));
        let settings = Settings::default().with_host(nas.clone()).unwrap();
        (nas, settings)
      }

      fn sources(hosts: &[Item<WatchedHost>]) -> Vec<(&str, &HostSource)> {
        hosts
          .iter()
          .map(|host| (host.value().name().as_str(), host.value().source()))
          .collect()
      }

      fn store(folder: &tempfile::TempDir) -> Store {
        let store = Store::open(&folder.path().join("history.db")).unwrap();
        store.trust("nas", &"ab".repeat(32)).unwrap();
        store
      }

      fn true_nas(key: Option<&str>) -> HostSource {
        HostSource::TrueNas {
          certificate: "ab".repeat(32),
          key: key.map(Secret::new),
          key_owner: "root".into(),
        }
      }

      #[test]
      fn it_ignores_a_key_after_an_import_even_when_it_knows_it_already() {
        let folder = tempfile::tempdir().unwrap();
        let store = store(&folder);
        let (nas, settings) = nas();
        let keyring = StandIn::default();
        keyring.save(&nas, "zq-key").unwrap();
        let mut keys = Keys::default();
        let watched =
          |keys: &mut Keys, settings: &Settings| keys.watched(settings, &keyring, &store, &[RuleHosts::Every]).unwrap();
        assert_eq!(
          sources(&watched(&mut keys, &settings)),
          [("nas", &true_nas(Some("zq-key")))]
        );
        let settings = settings.with_waiting(mako_config::setup::Waiting {
          keys: vec![nas.id()],
          ..Default::default()
        });
        for keys in [&mut keys, &mut Keys::default()] {
          keys.forget_reads();
          assert!(watched(keys, &settings).is_empty());
          assert!(keys.kept.is_empty());
        }
        assert_eq!(keyring.loads.load(Ordering::SeqCst), 1);
        keyring.save(&nas, "zq-new").unwrap();
        keys.forget_reads();
        let ready = settings.with_waiting(mako_config::setup::Waiting::default());
        assert_eq!(
          sources(&watched(&mut keys, &ready)),
          [("nas", &true_nas(Some("zq-new")))]
        );
      }

      #[test]
      fn it_ignores_each_key_when_the_marks_are_damaged() {
        let folder = tempfile::tempdir().unwrap();
        let store = store(&folder);
        let (nas, settings) = nas();
        let keyring = StandIn::default();
        keyring.save(&nas, "zq-key").unwrap();
        let path = folder.path().join("config.toml");
        let file = mako_config::File::new(Some(path.clone())).unwrap();
        file.save(&Settings::default(), &settings).unwrap();
        let sound = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("waiting = 'bad'\n{sound}")).unwrap();
        let settings = file.load().unwrap();
        let watched = Keys::default().watched(&settings, &keyring, &store, &[RuleHosts::Every]);
        assert!(watched.unwrap().is_empty());
        assert_eq!(keyring.loads.load(Ordering::SeqCst), 0);
      }

      #[test]
      fn it_keeps_the_last_key_while_the_keyring_does_not_answer() {
        let folder = tempfile::tempdir().unwrap();
        let store = store(&folder);
        let (nas, settings) = nas();
        let keyring = StandIn::default();
        keyring.save(&nas, "zq-key").unwrap();
        let mut keys = Keys::default();
        let mut watched = || {
          keys.forget_reads();
          keys.watched(&settings, &keyring, &store, &[RuleHosts::Every]).unwrap()
        };
        assert_eq!(sources(&watched()), [("nas", &true_nas(Some("zq-key")))]);
        keyring.is_locked.store(true, Ordering::SeqCst);
        assert_eq!(sources(&watched()), [("nas", &true_nas(Some("zq-key")))]);
        keyring.is_locked.store(false, Ordering::SeqCst);
        keyring.delete(&nas).unwrap();
        assert_eq!(sources(&watched()), [("nas", &true_nas(None))]);
      }

      #[test]
      fn it_leaves_out_a_truenas_host_that_mako_did_not_finish_and_watches_this_computer() {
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
        let keys = Keys::default().watched(&settings, &StandIn::default(), &store, &[RuleHosts::Every]);
        let watched = keys.unwrap();
        assert_eq!(
          sources(&watched),
          [
            ("desk", &HostSource::Local),
            ("pi", &HostSource::Agent),
            ("box", &HostSource::Ssh)
          ]
        );
        let ids: Vec<_> = watched.iter().map(Item::id).collect();
        assert_eq!(ids, [hosts[0].id(), hosts[1].id(), hosts[2].id()]);
      }

      #[test]
      fn it_reads_a_key_once_a_rule_covers_the_host_and_again_after_a_change() {
        let folder = tempfile::tempdir().unwrap();
        let store = store(&folder);
        let (nas, settings) = nas();
        let keyring = StandIn::default();
        keyring.save(&nas, "zq-key").unwrap();
        let mut keys = Keys::default();
        let loads = || keyring.loads.load(Ordering::SeqCst);
        let other = RuleHosts::Some(vec![ItemId::random().unwrap()]);
        let watched = keys.watched(&settings, &keyring, &store, &[other]).unwrap();
        assert_eq!(sources(&watched), [("nas", &true_nas(None))]);
        assert_eq!(loads(), 0);
        let covered = [RuleHosts::Some(vec![nas.id()])];
        for _ in 0..3 {
          let watched = keys.watched(&settings, &keyring, &store, &covered).unwrap();
          assert_eq!(sources(&watched), [("nas", &true_nas(Some("zq-key")))]);
        }
        assert_eq!(loads(), 1);
        keyring.save(&nas, "zq-new").unwrap();
        keys.forget_reads();
        let watched = keys.watched(&settings, &keyring, &store, &covered).unwrap();
        assert_eq!(sources(&watched), [("nas", &true_nas(Some("zq-new")))]);
        assert_eq!(loads(), 2);
      }
    }
  }
}
