//! The one file of the watcher. Two files could disagree after a crash, so each save writes all of it.

use std::{
  collections::VecDeque,
  hash::{DefaultHasher, Hasher},
  io::{ErrorKind, Result},
  path::PathBuf,
  time::Duration,
};

use mako_files::rights;
use mako_model::{Alert, ChangeId, Condition, RuleMetric, Saved, Setup, Trouble, Unusable, WatchedHost, WatcherId};
use serde::{Deserialize, Serialize, Serializer};

use crate::deliveries::Deliveries;

/// The newest format this watcher can read.
const FORMAT: u32 = 2;
const NAME: &str = "watcher.json";
/// How long to wait after a save that failed.
const PAUSE: Duration = Duration::from_secs(60);

/// The file as it is written.
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Contents {
  /// The alerts that are open.
  #[serde(default)]
  pub(crate) alerts: Vec<Alert>,
  /// How many changes were saved in this file.
  #[serde(default)]
  pub(crate) changes: u64,
  #[serde(default)]
  pub(crate) deliveries: Deliveries,
  pub(crate) id: WatcherId,
  /// The last changes, the oldest first.
  #[serde(default)]
  pub(crate) remembered: VecDeque<Remembered>,
  #[serde(serialize_with = "keyless")]
  pub(crate) setup: Setup,
}

impl Contents {
  pub(crate) fn new() -> Self {
    Self {
      alerts: Vec::new(),
      changes: 0,
      deliveries: Deliveries::default(),
      id: WatcherId::random().expect("the system gives random numbers"),
      remembered: VecDeque::new(),
      setup: Setup::default(),
    }
  }

  pub(crate) fn bytes(&self) -> serde_json::Result<Vec<u8>> {
    #[derive(Serialize)]
    struct File<'a> {
      #[serde(flatten)]
      contents: &'a Contents,
      format: u32,
    }

    let latency = self.setup.rules.iter().any(|rule| {
      matches!(
        rule.value().condition(),
        Condition::Metric {
          metric: RuleMetric::Latency,
          ..
        }
      )
    }) || self.alerts.iter().any(|alert| {
      matches!(
        alert.trouble,
        Trouble::Metric {
          metric: RuleMetric::Latency,
          ..
        }
      )
    }) || self.deliveries.has_latency();
    serde_json::to_vec(&File {
      contents: self,
      format: if latency { 2 } else { 1 },
    })
  }
}

/// A change that was saved.
#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct Remembered {
  pub(crate) change: ChangeId,
  pub(crate) saved: Saved,
}

/// `watcher.json` in a state folder that this process holds alone.
#[derive(Clone)]
pub struct StateFile(PathBuf);

impl StateFile {
  pub fn new(folder: &std::path::Path) -> Self {
    Self(folder.join(NAME))
  }

  /// Whether there is a file, without a look at what it holds.
  pub fn is_there(&self) -> bool {
    self.0.exists()
  }

  /// Puts a file that only this user can open in the place of one that others can read.
  fn close(&self, contents: &[u8]) {
    if rights::read(&self.0).is_ok_and(|rights| !rights.is_read_by_others) {
      return;
    }
    match mako_files::save(&self.0, contents) {
      Ok(_) => log::warn!("others could open {NAME}, which holds keys, and now they cannot"),
      Err(_) => log::error!("others may be able to open {NAME}, which holds keys, and the watcher cannot change that"),
    }
  }
}

impl Storage for StateFile {
  fn read(&self) -> Result<Option<Vec<u8>>> {
    if mako_files::sweep(&self.0).is_err() {
      log::warn!("cannot look for what an earlier save of {NAME} left behind");
    }
    // Whoever can write the file can change where the alerts go.
    match rights::check_own(&self.0).and_then(|()| std::fs::read(&self.0)) {
      Ok(contents) => {
        self.close(&contents);
        Ok(Some(contents))
      }
      Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
      Err(error) => {
        log::error!("cannot use {NAME}: {error}");
        Err(error)
      }
    }
  }

  fn write(&self, contents: &[u8]) -> Result<()> {
    mako_files::save(&self.0, contents).map(|_| ())
  }
}

/// Where the contents of the file lie.
pub trait Storage: Send {
  /// Reads all of it, or nothing when there is no file.
  fn read(&self) -> Result<Option<Vec<u8>>>;

  /// Puts these contents in the place of the old ones. After a stop, the one or the other is there.
  fn write(&self, contents: &[u8]) -> Result<()>;
}

/// Writes the file, and knows whether that works.
pub(crate) struct Store {
  /// When the last save failed, if it did.
  failed: Option<Duration>,
  storage: Box<dyn Storage>,
  /// The hash of what the file holds.
  written: Option<u64>,
}

impl Store {
  /// Reads the file, or starts with an empty setup when there is none. It leaves a file that it cannot use as it is.
  /// `now` is the time by a clock that never goes back.
  pub(crate) fn open(
    storage: impl Storage + 'static,
    now: Duration,
  ) -> std::result::Result<(Self, Contents), Unusable> {
    let read = storage
      .read()
      .map_err(|_| Unusable::Unreadable)
      .and_then(|file| file.as_deref().map(parse).transpose());
    let contents = read.inspect_err(|reason| log::error!("the watcher does not run, since {reason}"))?;
    let is_new = contents.is_none();
    let contents = contents.unwrap_or_else(Contents::new);
    let mut store = Self {
      failed: None,
      storage: Box::new(storage),
      written: None,
    };
    if is_new {
      store.save(now, &contents);
    }
    Ok((store, contents))
  }

  /// Whether the last save worked.
  pub(crate) const fn can_write(&self) -> bool {
    self.failed.is_none()
  }

  /// Whether a save may go ahead now. After one that failed, that is once a minute.
  pub(crate) fn may_try(&self, now: Duration) -> bool {
    self.failed.is_none_or(|failed| now.saturating_sub(failed) >= PAUSE)
  }

  /// Saves what is not in the file yet, and says whether the file holds it now.
  pub(crate) fn save(&mut self, now: Duration, contents: &Contents) -> bool {
    let bytes = contents.bytes().expect("all of it can be JSON");
    let mut hasher = DefaultHasher::new();
    hasher.write(&bytes);
    let hash = Some(hasher.finish());
    if self.can_write() && self.written == hash {
      return true;
    }
    let is_saved = self.storage.write(&bytes).is_ok();
    if is_saved != self.can_write() {
      if is_saved {
        log::info!("the watcher can write {NAME} again");
      } else {
        log::error!(
          "the watcher cannot write {NAME}. It goes on from memory and tries again each minute. If it stops before \
           that works, messages can go out twice, and an alert can stay open at a service"
        );
      }
    }
    self.failed = (!is_saved).then_some(now);
    // After a save that failed, nobody knows which of the two is there.
    self.written = hash.filter(|_| is_saved);
    is_saved
  }
}

pub(crate) fn parse(bytes: &[u8]) -> std::result::Result<Contents, Unusable> {
  #[derive(Deserialize)]
  struct Head {
    format: u32,
  }

  // A newer version may have changed all the rest.
  let head: Head = serde_json::from_slice(bytes).map_err(|_| Unusable::Damaged)?;
  if head.format > FORMAT {
    return Err(Unusable::Newer);
  }
  let mut contents: Contents = serde_json::from_slice(bytes).map_err(|_| Unusable::Damaged)?;
  contents.setup = contents.setup.checked().map_err(|_| Unusable::Damaged)?;
  if !contents.deliveries.is_linked() {
    return Err(Unusable::Damaged);
  }
  Ok(contents)
}

/// Writes the setup without the keys of the hosts, which come from Mako at each start.
fn keyless<S: Serializer>(setup: &Setup, serializer: S) -> std::result::Result<S::Ok, S::Error> {
  let mut setup = setup.clone();
  for host in &mut setup.hosts {
    *host = host.map(WatchedHost::without_key);
  }
  setup.serialize(serializer)
}

#[cfg(test)]
mod tests {
  use std::{path::Path, sync::LazyLock};

  use mako_model::{Destination, Edit, EditRefusal, ItemEdit, Secret, Service};
  use mako_stand_in::leaks;

  use super::*;
  use crate::{Now, Watcher, recorder::LINES};

  /// The file as the first version wrote it. It stays, so that each later version proves that it can read it.
  const WRITTEN: &str = include_str!("../tests-data/watcher-1.json");

  fn add(name: &str) -> Edit {
    let service = Service::Webhook {
      address: Some(Secret::new("http://192.0.2.1")),
      header: None,
    };
    Edit::Destination(ItemEdit::Add(Destination::new(name, service)))
  }

  fn names(watcher: &Watcher) -> Vec<&str> {
    watcher
      .setup()
      .destinations
      .iter()
      .map(|item| item.value().name().as_str())
      .collect()
  }

  fn open(folder: &Path) -> std::result::Result<Watcher, Unusable> {
    Watcher::open(StateFile::new(folder), Now::default())
  }

  mod store {
    use super::*;

    mod edit {
      use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
      };

      use mako_model::{Item, ItemId, Rule, RuleHosts};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::message::{Outcome, Verdict, tests::change};

      /// A disk that can be full.
      struct Disk {
        file: StateFile,
        is_full: Arc<AtomicBool>,
      }

      impl Storage for Disk {
        fn read(&self) -> Result<Option<Vec<u8>>> {
          self.file.read()
        }

        fn write(&self, contents: &[u8]) -> Result<()> {
          if self.is_full.load(Ordering::Relaxed) {
            return Err(ErrorKind::StorageFull.into());
          }
          self.file.write(contents)
        }
      }

      #[test]
      fn it_keeps_format_two_for_an_open_latency_alert_after_a_failed_save() {
        let folder = tempfile::tempdir().unwrap();
        let file = StateFile::new(folder.path());
        let full = Arc::new(AtomicBool::new(false));
        let disk = Disk {
          file: file.clone(),
          is_full: full.clone(),
        };
        let format = || {
          let bytes = file.read().unwrap().unwrap();
          let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
          json["format"].as_u64().unwrap()
        };
        let (mut store, mut contents) = Store::open(disk, Duration::ZERO).unwrap();
        assert_eq!(format(), 1);
        let trouble = Trouble::Metric {
          limit: 100.0,
          metric: RuleMetric::Latency,
          minutes: 5,
          value: Some(240.0),
        };
        contents.alerts.push(change(trouble, false).alert);
        full.store(true, Ordering::Relaxed);
        assert!(!store.save(Duration::ZERO, &contents));
        assert_eq!(format(), 1);
        full.store(false, Ordering::Relaxed);
        assert!(!store.may_try(PAUSE - Duration::from_secs(1)));
        assert!(store.may_try(PAUSE));
        assert!(store.save(PAUSE, &contents));
        assert_eq!(format(), 2);
        let (mut store, mut contents) = Store::open(file.clone(), Duration::ZERO).unwrap();
        assert_eq!(contents.alerts.len(), 1);
        contents.alerts.clear();
        assert!(store.save(Duration::ZERO, &contents));
        assert_eq!(format(), 1);
      }

      #[test]
      fn it_keeps_the_format_of_a_waiting_latency_message_across_restarts() {
        let now = Now::default();
        let arrived = Outcome {
          answer: Ok(200),
          verdict: Verdict::Arrived(None),
        };
        for sent in [false, true] {
          let folder = tempfile::tempdir().unwrap();
          let file = StateFile::new(folder.path());
          let restart = |store: &mut Store, contents: &Contents, format: u32| {
            assert!(store.save(now.steady, contents));
            let bytes = file.read().unwrap().unwrap();
            let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(json["format"], format);
            let (store, mut contents) = Store::open(file.clone(), now.steady).unwrap();
            contents.deliveries.resume(now);
            contents
              .deliveries
              .set_setup(now, &contents.setup, contents.alerts.iter());
            (store, contents)
          };
          let (mut store, mut contents) = Store::open(file.clone(), now.steady).unwrap();
          let metric = RuleMetric::Latency;
          let mut start = change(
            Trouble::Metric {
              limit: 100.0,
              metric,
              minutes: 5,
              value: Some(240.0),
            },
            false,
          );
          let destination = ItemId::random().unwrap();
          let condition = Condition::Metric {
            limit: 100.0,
            metric,
            minutes: 5,
          };
          let rule = Rule::new("Slow", condition, RuleHosts::Every, vec![destination], None);
          let service = Service::Webhook {
            address: Some(Secret::new("https://example.com")),
            header: None,
          };
          contents
            .setup
            .destinations
            .push(Item::new(destination, Destination::new("Home", service)));
          contents.setup.rules.push(Item::new(start.alert.rule, rule));
          let (mut store, mut contents) = restart(&mut store, &contents, 2);
          contents.alerts.push(start.alert.clone());
          contents.deliveries.take_changes(now, vec![start.clone()]);
          let (mut store, mut contents) = restart(&mut store, &contents, 2);
          let deliver = |contents: &mut Contents| {
            let job = contents.deliveries.take(now).pop().unwrap();
            contents.deliveries.done(now, job.place, arrived);
          };
          if sent {
            deliver(&mut contents);
          }
          start.is_end = true;
          contents.deliveries.take_changes(now, vec![start]);
          contents.alerts.clear();
          contents.setup.rules.clear();
          contents
            .deliveries
            .set_setup(now, &contents.setup, contents.alerts.iter());
          let (mut store, mut contents) = restart(&mut store, &contents, 2);
          if sent {
            deliver(&mut contents);
          } else {
            contents.setup.destinations.clear();
            contents
              .deliveries
              .set_setup(now, &contents.setup, contents.alerts.iter());
          }
          let _ = restart(&mut store, &contents, 1);
        }
      }

      #[test]
      fn it_keeps_the_old_setup_when_the_save_fails_and_tries_again() {
        let folder = tempfile::tempdir().unwrap();
        let is_full = Arc::new(AtomicBool::new(false));
        let disk = Disk {
          file: StateFile::new(folder.path()),
          is_full: is_full.clone(),
        };
        let mut store = Watcher::open(disk, Now::default()).unwrap();
        store.try_edit(Now::default(), add("one")).unwrap();
        is_full.store(true, Ordering::Relaxed);
        let at = |seconds| Now {
          steady: Duration::from_secs(seconds),
          wall: 0,
        };
        let start = at(100);
        assert_eq!(store.try_edit(start, add("two")), Err(EditRefusal::CannotWrite));
        assert_eq!((names(&store), store.can_write()), (vec!["one"], false));
        assert_eq!(names(&open(folder.path()).unwrap()), ["one"]);
        // A change that is wrong hears so first.
        assert!(matches!(store.try_edit(start, add("one")), Err(EditRefusal::Check(_))));
        is_full.store(false, Ordering::Relaxed);
        store.step(at(159));
        assert!(!store.can_write());
        store.step(at(160));
        assert!(store.can_write());
        // A change does not wait for the minute.
        is_full.store(true, Ordering::Relaxed);
        store.try_edit(start, add("two")).unwrap_err();
        is_full.store(false, Ordering::Relaxed);
        store.try_edit(start, add("two")).unwrap();
        assert_eq!((names(&store), store.can_write()), (vec!["one", "two"], true));
      }

      #[test]
      fn it_keeps_two_changes_of_the_same_moment() {
        let folder = tempfile::tempdir().unwrap();
        let store = Mutex::new(open(folder.path()).unwrap());
        std::thread::scope(|scope| {
          for name in ["one", "two"] {
            let store = &store;
            scope.spawn(move || store.lock().unwrap().try_edit(Now::default(), add(name)).unwrap());
          }
        });
        let id = store.lock().unwrap().id();
        drop(store);
        let again = open(folder.path()).unwrap();
        let mut names = names(&again);
        names.sort_unstable();
        assert_eq!((names, again.id()), (vec!["one", "two"], id));
      }
    }

    mod open {
      use mako_files::rights::share;
      use mako_model::{Item, ItemId, Region, Rule, RuleHosts, WatcherReport};
      use mako_updater::Updater;
      use pretty_assertions::assert_eq;
      use serde_json::Value;

      use super::*;
      use crate::{
        Running,
        alerts::Change,
        message::tests::{change, disk},
      };

      #[test]
      fn it_closes_a_file_that_others_can_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(NAME);
        mako_files::save(&path, WRITTEN.as_bytes()).unwrap();
        share(&path, "r");
        open(folder.path()).unwrap();
        let rights = rights::read(&path).unwrap();
        assert!(rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), WRITTEN);
      }

      #[test]
      fn it_leaves_a_file_that_it_cannot_use_and_says_no_word_of_it() {
        LazyLock::force(&LINES);
        let marked = serde_json::to_string(&leaks::setup()).unwrap();
        let id = "0".repeat(32);
        let whole = format!(r#"{{"format":1,"id":"{id}","setup":{marked}}}"#);
        assert!(parse(whole.as_bytes()).is_ok());
        let newer = whole.replace(r#""format":1"#, r#""format":3"#);
        let odd = whole.replace(r#""minutes":1"#, r#""minutes":0"#);
        let half = whole[..whole.len() / 2].to_owned();
        let wrong = whole.replace(r#""rules":["#, &format!(r#""rules":["{}","#, leaks::error()));
        for (text, reason) in [
          (newer.as_str(), Unusable::Newer),
          (r#"{"format":7,"moon":"full"}"#, Unusable::Newer),
          (&odd, Unusable::Damaged),
          (&half, Unusable::Damaged),
          (&wrong, Unusable::Damaged),
          ("", Unusable::Damaged),
        ] {
          let folder = tempfile::tempdir().unwrap();
          let path = folder.path().join(NAME);
          mako_files::save(&path, text.as_bytes()).unwrap();
          let error = open(folder.path()).err().unwrap();
          assert_eq!(error, reason);
          assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
          assert_eq!(leaks::find(format!("{error} {error:?}").as_bytes()), Default::default());
          // Without the file, it starts again with nothing.
          std::fs::rename(&path, folder.path().join("aside")).unwrap();
          assert_eq!(*open(folder.path()).unwrap().setup(), Setup::default());
        }
        let log = LINES.text();
        assert!(log.contains("a newer version wrote watcher.json"));
        assert!(log.contains("watcher.json is damaged"));
        assert_eq!(leaks::find(log.as_bytes()), Default::default());
      }

      #[test]
      fn it_leaves_a_file_that_it_may_not_read() {
        let folder = tempfile::tempdir().unwrap();
        // Nobody can read a folder as a file, whatever the user may do.
        std::fs::create_dir(folder.path().join(NAME)).unwrap();
        assert_eq!(open(folder.path()).err(), Some(Unusable::Unreadable));
      }

      #[test]
      fn it_leaves_a_file_that_others_can_change() {
        LazyLock::force(&LINES);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(NAME);
        mako_files::save(&path, WRITTEN.as_bytes()).unwrap();
        share(&path, "w");
        let before = rights::read(&path).unwrap();
        assert_eq!(open(folder.path()).err(), Some(Unusable::Unreadable));
        assert_eq!(rights::read(&path).unwrap(), before);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), WRITTEN);
        assert!(LINES.text().contains("open to changes by other users"));
      }

      #[test]
      fn it_leaves_a_file_whose_queue_names_the_wrong_alerts() {
        let (folder, place) = (tempfile::tempdir().unwrap(), ItemId::random().unwrap());
        let path = folder.path().join(NAME);
        let service = Service::PagerDuty {
          key: Some(Secret::new("0".repeat(32))),
          region: Region::Us,
        };
        let (mut contents, now) = (Contents::new(), Now::default());
        let destination = Destination::new("Pager", service);
        contents.setup.destinations.push(Item::new(place, destination));
        let start = |name| change(disk(name, Some(95.0)), false);
        let (first, second) = (start("/a"), start("/b"));
        let rule = |change: &Change| {
          let condition = Condition::Disk {
            limit: 90.0,
          };
          let name = change.alert.id.to_string();
          let rule = Rule::new(&name[..8], condition, RuleHosts::Every, vec![place], None);
          Item::new(change.alert.rule, rule)
        };
        contents.setup.rules = vec![rule(&first), rule(&second)];
        let deliveries = &mut contents.deliveries;
        deliveries.set_setup(now, &contents.setup, [].into_iter());
        // Both have a start in the line, the first has its end there too, and a test has only its closing.
        let end = Change {
          is_end: true,
          ..first.clone()
        };
        deliveries.take_changes(now, vec![first.clone(), second.clone(), end]);
        deliveries.test(now, place).unwrap();
        assert_eq!(deliveries.take(now).len(), 1);
        let whole: Value = serde_json::from_slice(&contents.bytes().unwrap()).unwrap();
        let queue = |file: &mut Value| file["deliveries"]["places"][0].take();
        assert_eq!(queue(&mut whole.clone())["line"].as_object().unwrap().len(), 4);
        let (first, second) = (first.alert.id.to_string(), second.alert.id.to_string());
        let report = |file: &Value| {
          mako_files::save(&path, file.to_string().as_bytes()).unwrap();
          let running = Running::start(StateFile::new(folder.path()), Updater::new()).unwrap();
          let report = running.handle().follow().borrow().clone();
          (report, running)
        };
        for damage in [
          &|queue: &mut Value| drop(queue["alerts"].as_object_mut().unwrap().remove(&second)),
          &|queue: &mut Value| queue["alerts"][&first]["start"] = queue["alerts"][&second]["start"].clone(),
          &|queue: &mut Value| queue["alerts"][&second]["end"] = queue["alerts"][&first]["end"].clone(),
          &|queue: &mut Value| queue["alerts"][&second]["start"] = 99.into(),
          &|queue: &mut Value| queue["alerts"][&first]["end"] = Value::Null,
        ] as [&dyn Fn(&mut Value); 5]
        {
          let mut file = whole.clone();
          let mut damaged = queue(&mut file);
          damage(&mut damaged);
          file["deliveries"]["places"][0] = damaged;
          let (report, _) = report(&file);
          assert_eq!(*report, WatcherReport::CannotRead(Unusable::Damaged));
          assert_eq!(std::fs::read_to_string(&path).unwrap(), file.to_string());
        }
        let (report, _running) = report(&whole);
        assert!(matches!(*report, WatcherReport::Watching(_)));
      }

      #[test]
      fn it_reads_a_file_from_before_it_kept_alerts() {
        let contents = parse(WRITTEN.as_bytes()).unwrap();
        assert_eq!(contents.setup, leaks::setup());
      }

      #[test]
      fn it_starts_with_an_empty_setup_in_a_file_for_this_user_alone() {
        let folder = tempfile::tempdir().unwrap();
        share(folder.path(), "rw");
        let store = open(folder.path()).unwrap();
        assert_eq!((store.setup(), store.can_write()), (&Setup::default(), true));
        let rights = rights::read(&folder.path().join(NAME)).unwrap();
        assert!(rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others);
        assert_eq!(open(folder.path()).unwrap().id(), store.id());
      }
    }

    mod save {
      use mako_model::{HostSource, Item, ItemId, WatchedHost};
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_writes_each_list_of_hosts_that_mako_takes_so_that_it_can_read_it() {
        let many = (0..201).map(|number| format!("host-{number}"));
        for names in [vec!["Pi".to_owned(), "pi".to_owned()], many.collect()] {
          let folder = tempfile::tempdir().unwrap();
          let mut watcher = open(folder.path()).unwrap();
          let host = |name: &String| {
            let value = WatchedHost::new(name, "box.lan", HostSource::Agent);
            Item::new(ItemId::random().unwrap(), value)
          };
          let hosts: Vec<_> = names.iter().map(host).collect();
          watcher.set_hosts(Now::default(), &hosts, &[]);
          drop(watcher);
          assert_eq!(open(folder.path()).unwrap().setup().hosts, hosts);
        }
      }

      #[test]
      fn it_writes_no_key_of_a_host() {
        let folder = tempfile::tempdir().unwrap();
        let mut watcher = open(folder.path()).unwrap();
        let source = HostSource::TrueNas {
          certificate: "0".repeat(64),
          key: Some(Secret::new("zq-host-key")),
          key_owner: "root".into(),
        };
        let host = Item::new(ItemId::random().unwrap(), WatchedHost::new("nas", "nas.lan", source));
        watcher.set_hosts(Now::default(), std::slice::from_ref(&host), &[]);
        let file = std::fs::read_to_string(folder.path().join(NAME)).unwrap();
        assert!(file.contains("nas.lan") && !file.contains("zq-host-key"), "{file}");
        assert_eq!(
          open(folder.path()).unwrap().setup().hosts,
          [host.map(WatchedHost::without_key)]
        );
      }
    }
  }
}
