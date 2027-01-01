//! The hosts of Mako as the watcher reads them.

use std::collections::HashMap;

use mako_config::{Host, Keyring, Settings, SourceType};
use mako_model::{HostSource, Item, ItemId, RuleHosts, Secret, WatchedHost};
use mako_store::Store;

/// The keys that the keyring gave last, so that a keyring that locks stops no host that runs.
///
/// The system can ask the user each time a key is read, so the watcher reads the key of a host only once a rule covers
/// it, and then not again until the settings change.
#[derive(Default)]
pub struct Keys {
  kept: HashMap<ItemId, (Origin, Secret)>,
  /// The hosts whose key it read since the settings changed.
  read: HashMap<ItemId, Origin>,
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
    let origins: HashMap<_, _> = sources
      .iter()
      .filter_map(|(host, source)| Some((host.id(), Origin::of(host, source)?)))
      .collect();
    // A host that changed, or that Mako did not finish, may not get the key from before, also not later.
    self.kept.retain(|id, (origin, _)| origins.get(id) == Some(origin));
    self.read.retain(|id, origin| origins.get(id) == Some(origin));
    let needed: Vec<_> = sources
      .iter()
      .filter(|(host, _)| is_covered(host))
      .filter_map(|(host, _)| Some((*host, origins.get(&host.id())?)))
      .collect();
    self.read(keyring, needed);
    let mut watched = Vec::new();
    for (host, mut source) in sources {
      if let HostSource::TrueNas {
        key, ..
      } = &mut source
      {
        *key = self.kept.get(&host.id()).map(|(_, key)| key.clone());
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
  fn read(&mut self, keyring: &dyn Keyring, mut needed: Vec<(&Host, &Origin)>) {
    // Also after an error, so that a keyring that asks the user does not ask again and again.
    needed.retain(|(host, origin)| self.read.insert(host.id(), (*origin).clone()).is_none());
    if needed.is_empty() {
      return;
    }
    let hosts: Vec<_> = needed.iter().map(|(host, _)| *host).collect();
    for ((host, origin), key) in needed.into_iter().zip(keyring.load_all(&hosts)) {
      match key {
        Ok(Some(key)) => {
          let key = Secret::new(key.as_str());
          self.kept.insert(host.id(), (origin.clone(), key));
        }
        Ok(None) => {
          self.kept.remove(&host.id());
        }
        Err(error) => log::warn!("the keyring does not give the key of a host: {error}"),
      }
    }
  }
}

/// The host that a key is for. The keyring keeps a key under the name and the address.
#[derive(Clone, Eq, PartialEq)]
struct Origin {
  address: String,
  certificate: String,
  key_owner: String,
  name: String,
}

impl Origin {
  fn of(host: &Host, source: &HostSource) -> Option<Self> {
    let HostSource::TrueNas {
      certificate,
      key_owner,
      ..
    } = source
    else {
      return None;
    };
    Some(Self {
      address: host.address().clone(),
      certificate: certificate.clone(),
      key_owner: key_owner.clone(),
      name: host.name().clone(),
    })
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
      fn it_gives_a_kept_key_to_no_host_whose_details_changed() {
        let new_host = |name, address, owner: &str| {
          let host = Host::new(name, address, SourceType::TrueNas).unwrap();
          let host = host.with_key_owner(Some(owner.into()));
          move |settings: Settings, _: &Store| settings.with_changed_host("nas", host.clone()).unwrap()
        };
        let new_name = new_host("tank", "nas.lan", "root");
        let new_address = new_host("nas", "other.lan", "root");
        let new_owner = new_host("nas", "nas.lan", "sam");
        let new_certificate = |settings: Settings, store: &Store| {
          store.trust("nas", &"cd".repeat(32)).unwrap();
          settings
        };
        type Change<'a> = &'a dyn Fn(Settings, &Store) -> Settings;
        let changes: [Change; 4] = [&new_name, &new_address, &new_owner, &new_certificate];
        for (index, change) in changes.into_iter().enumerate() {
          let folder = tempfile::tempdir().unwrap();
          let store = store(&folder);
          store.trust("tank", &"ab".repeat(32)).unwrap();
          let (nas, settings) = nas();
          let keyring = StandIn::default();
          keyring.save(&nas, "zq-key").unwrap();
          let mut keys = Keys::default();
          let mut key = |settings: &Settings, rules: &[RuleHosts]| {
            let watched = keys.watched(settings, &keyring, &store, rules).unwrap();
            match watched[0].value().source() {
              HostSource::TrueNas {
                key, ..
              } => key.as_ref().map(|key| key.expose().to_owned()),
              source => panic!("{source:?}"),
            }
          };
          let known = Some("zq-key".to_owned());
          assert_eq!(key(&settings, &[RuleHosts::Every]), known);
          keyring.is_locked.store(true, Ordering::SeqCst);
          assert_eq!(key(&settings, &[]), known);
          let changed = change(settings, &store);
          // No rule covers it at first, and one does later.
          assert_eq!(key(&changed, &[]), None, "{index}");
          assert_eq!(key(&changed, &[RuleHosts::Every]), None, "{index}");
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
