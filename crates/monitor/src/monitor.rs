use std::{
  path::PathBuf,
  sync::{
    Arc, Mutex, MutexGuard, TryLockError,
    atomic::{AtomicBool, Ordering},
  },
  time::Duration,
};

use mako_config::{File, Gem, Host, Keyring, Settings, SystemKeyring};
use mako_model::{Averager, Reading};
use mako_sources::{Event, Source};
use mako_store::{Change, Store};
use tokio::{runtime::Runtime, sync::mpsc, task::JoinHandle};
use zeroize::Zeroizing;

use crate::{HostState, LIVE_WINDOW_MS, Status};

const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("{0} shows another certificate now. Look at it again.")]
  CertificateMoved(String),
  #[error(transparent)]
  Configuration(#[from] mako_config::Error),
  #[error("{0}")]
  Io(#[from] std::io::Error),
  #[error("{cause} Mako also could not put the old settings back, so look at this host after a restart: {lost}")]
  SettingsLost {
    cause: Box<Error>,
    lost: mako_config::Error,
  },
  #[error(transparent)]
  Store(#[from] mako_store::Error),
  #[error("{0}")]
  Token(String),
  #[error("{cause} Mako also lost the old token, so edit this host and paste it again: {lost}")]
  TokenLost {
    cause: Box<Error>,
    lost: mako_config::Error,
  },
}

/// Watches the hosts in the settings until it is dropped.
///
/// Its methods read and write files, the database and the keyring, so a window calls all but `hosts` and `settings`
/// from a background thread.
pub struct Monitor {
  /// Held while a host is added, edited, removed or trusted, so that those run one at a time.
  changes: Mutex<()>,
  collecting: AtomicBool,
  file: File,
  keyring: Arc<dyn Keyring>,
  runtime: Runtime,
  settings: Arc<Mutex<Settings>>,
  store: Arc<Store>,
  watches: Mutex<Vec<Watch>>,
}

impl Monitor {
  pub fn add_host(&self, host: Host, token: &str) -> Result<(), Error> {
    self.change(|| self.add(host, token))
  }

  /// Changes a host in place. An empty token keeps the saved one, and a new name keeps the history.
  pub fn edit_host(&self, name: &str, host: Host, token: &str) -> Result<(), Error> {
    self.change(|| self.edit(name, host, token))
  }

  pub fn history(&self, host: &str, from: i64, to: i64, points: i64) -> Result<Vec<Reading>, Error> {
    Ok(self.store.history(host, from, to, points)?)
  }

  pub fn hosts(&self) -> Vec<HostState> {
    self.watches().iter().map(|watch| lock(&watch.state).clone()).collect()
  }

  /// Moves a host up or down the list that every screen follows.
  pub fn move_host(&self, name: &str, by: isize) -> Result<(), Error> {
    let settings = self.commit(|settings| Ok(settings.with_moved_host(name, by)))?;
    self.watches().sort_by_key(|watch| {
      let state = lock(&watch.state);
      settings
        .hosts()
        .iter()
        .position(|host| host.name() == state.host().name())
    });
    Ok(())
  }

  pub fn open(config: Option<PathBuf>, history: Option<PathBuf>) -> Result<Self, Error> {
    Self::open_with(config, history, Arc::new(SystemKeyring))
  }

  pub fn open_with(
    config: Option<PathBuf>,
    history: Option<PathBuf>,
    keyring: Arc<dyn Keyring>,
  ) -> Result<Self, Error> {
    let file = File::new(config)?;
    let settings = file.load()?;
    let history = match history {
      Some(path) => path,
      None => dir_spec::data_home()
        .ok_or(mako_config::Error::XdgDirNotFound("data"))?
        .join("mako/history.db"),
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
      .enable_all()
      .worker_threads(2)
      .build()?;
    let monitor = Self {
      changes: Mutex::new(()),
      collecting: AtomicBool::new(true),
      file,
      keyring,
      runtime,
      store: Arc::new(Store::open(&history)?),
      watches: Mutex::new(Vec::new()),
      settings: Arc::new(Mutex::new(settings.clone())),
    };
    for host in settings.hosts() {
      let watch = monitor.watch(host.clone());
      monitor.watches().push(watch);
    }
    monitor.follow_collecting();
    monitor.start_pruning();
    Ok(monitor)
  }

  pub fn remove_host(&self, name: &str) -> Result<(), Error> {
    self.change(|| self.remove(name))
  }

  /// Stops or restarts every watch, for a window that should not collect while it is hidden. While a host is being
  /// changed this returns at once, and the end of that change does it.
  pub fn set_collecting(&self, collecting: bool) {
    self.collecting.store(collecting, Ordering::SeqCst);
    self.follow_collecting();
  }

  pub fn set_color(&self, name: &str, color: Gem) -> Result<(), Error> {
    self.change_host(name, |host| host.with_color(color))
  }

  /// Remembers which network interface the view of a host shows.
  pub fn set_interface(&self, name: &str, interface: String) -> Result<(), Error> {
    self.change_host(name, |host| host.with_interface(Some(interface)))
  }

  pub fn settings(&self) -> Settings {
    lock(&self.settings).clone()
  }

  /// Trusts the certificate that the user saw, if the host still shows it, and connects again.
  pub fn trust_certificate(&self, name: &str, fingerprint: &str) -> Result<(), Error> {
    self.change(|| self.trust(name, fingerprint))
  }

  pub fn update_settings(&self, change: impl FnOnce(Settings) -> Settings) -> Result<Settings, Error> {
    self.commit(|settings| Ok(change(settings)))
  }

  fn add(&self, host: Host, token: &str) -> Result<(), Error> {
    self.settings().with_host(host.clone())?;
    let token = token.trim();
    check_token(&host, token)?;
    let name = host.name().clone();
    let settings = self.commit_with_token(
      &host,
      token,
      |settings| settings.with_host(host.clone()),
      |store| store.forget(&name),
    )?;
    if let Some(host) = settings.hosts().iter().find(|host| *host.name() == name) {
      let watch = self.watch(host.clone());
      self.watches().push(watch);
    }
    Ok(())
  }

  /// Runs one change to the hosts at a time. It ends with a task for every watch that should have one, which also
  /// starts the old watch again when an edit failed.
  fn change(&self, change: impl FnOnce() -> Result<(), Error>) -> Result<(), Error> {
    let result = {
      let _guard = lock(&self.changes);
      change()
    };
    self.follow_collecting();
    result
  }

  /// Changes how a host is shown, without a new connection.
  fn change_host(&self, name: &str, change: impl FnOnce(Host) -> Host) -> Result<(), Error> {
    let settings = self.commit(|settings| {
      let host = settings.hosts().iter().find(|host| host.name() == name).cloned();
      match host {
        Some(host) => settings.with_changed_host(name, change(host)),
        None => Ok(settings),
      }
    })?;
    self.show_changes(settings.hosts());
    Ok(())
  }

  /// Saves one change to the settings, with no other change between reading and writing them.
  fn commit(&self, change: impl FnOnce(Settings) -> Result<Settings, mako_config::Error>) -> Result<Settings, Error> {
    let mut settings = lock(&self.settings);
    let after = change(settings.clone())?;
    self.file.save(&settings, &after)?;
    *settings = after.clone();
    Ok(after)
  }

  /// Saves a change to the settings together with what the database keeps for its host, or neither of them.
  fn commit_with_store(
    &self,
    change: impl FnOnce(Settings) -> Result<Settings, mako_config::Error>,
    change_store: impl FnOnce(&Change) -> Result<(), mako_store::Error>,
  ) -> Result<Settings, Error> {
    let store = self.store.begin()?;
    change_store(&store)?;
    let mut settings = lock(&self.settings);
    let after = change(settings.clone())?;
    self.file.save(&settings, &after)?;
    if let Err(error) = store.commit() {
      return Err(match self.file.save(&after, &settings) {
        Ok(()) => error.into(),
        Err(lost) => Error::SettingsLost {
          cause: Box::new(error.into()),
          lost,
        },
      });
    }
    *settings = after.clone();
    Ok(after)
  }

  /// Saves a change to the settings and the database, with the token of its host. If that fails, the keyring goes back
  /// to what it held, because two sources at one name and address share an entry.
  fn commit_with_token(
    &self,
    host: &Host,
    token: &str,
    change: impl FnOnce(Settings) -> Result<Settings, mako_config::Error>,
    change_store: impl FnOnce(&Change) -> Result<(), mako_store::Error>,
  ) -> Result<Settings, Error> {
    if !host.source().needs_token() {
      return self.commit_with_store(change, change_store);
    }
    let before = self.keyring.load(host)?;
    self.keyring.save(host, token)?;
    self.commit_with_store(change, change_store).map_err(|error| {
      let Some(before) = before else {
        self.forget_token(host);
        return error;
      };
      match self.keyring.save(host, &before) {
        Ok(()) => error,
        Err(lost) => Error::TokenLost {
          cause: Box::new(error),
          lost,
        },
      }
    })
  }

  fn edit(&self, name: &str, host: Host, token: &str) -> Result<(), Error> {
    let before = self.settings();
    let after = before.clone().with_changed_host(name, host.clone())?;
    let find = |settings: &Settings, name: &str| settings.hosts().iter().find(|host| host.name() == name).cloned();
    let (Some(old), Some(new)) = (find(&before, name), find(&after, host.name())) else {
      return Ok(());
    };
    let token = if new.source().needs_token() { token.trim() } else { "" };
    let connects_alike = old.source() == new.source() && old.address() == new.address();
    if connects_alike && old.name() == new.name() && token.is_empty() {
      self.commit(|settings| settings.with_changed_host(name, new.clone()))?;
      self.show_changes(&[new]);
      return Ok(());
    }
    self.stop_watch(name);
    let kept = if token.is_empty() && old.source() == new.source() {
      saved_token(&*self.keyring, &old)?
    } else {
      None
    };
    let token = kept.as_ref().map_or(token, |kept| kept.as_str());
    check_token(&new, token)?;
    self.commit_with_token(
      &new,
      token,
      |settings| settings.with_changed_host(name, new.clone()),
      |store| {
        if old.name() != new.name() {
          store.rename(old.name(), new.name())?;
        }
        if !connects_alike {
          store.distrust(new.name())?;
        }
        Ok(())
      },
    )?;
    let has_new_entry = old.name() != new.name() || old.address() != new.address();
    if has_new_entry || !new.source().needs_token() {
      self.forget_token(&old);
    }
    if !new.source().needs_token()
      && let Some(kept) = &kept
      && let Err(error) = self.keyring.save(&new, kept)
    {
      log::warn!("{}: the old agent token is gone: {error}", new.name());
    }
    self.replace_watch(name, new);
    Ok(())
  }

  /// Starts or stops the watches as the last call to `set_collecting` asked. Whoever holds the lock asks again after
  /// letting it go, so a request that finds it held is not lost.
  fn follow_collecting(&self) {
    loop {
      let guard = match self.changes.try_lock() {
        Err(TryLockError::WouldBlock) => return,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Ok(guard) => guard,
      };
      let collecting = self.collecting.load(Ordering::SeqCst);
      for watch in self.watches().iter_mut() {
        if collecting && watch.task.is_none() {
          let host = lock(&watch.state).host().clone();
          watch.task = Some(self.spawn(host, watch.state.clone()));
        } else if !collecting {
          self.stop(watch.task.take());
        }
      }
      drop(guard);
      if self.collecting.load(Ordering::SeqCst) == collecting {
        return;
      }
    }
  }

  fn forget_token(&self, host: &Host) {
    if host.source().uses_keyring()
      && let Err(error) = self.keyring.delete(host)
    {
      log::warn!("{}: the token is still in the keyring: {error}", host.name());
    }
  }

  fn remove(&self, name: &str) -> Result<(), Error> {
    self.stop_watch(name);
    self.commit_with_store(|settings| Ok(settings.without_host(name)), |store| store.forget(name))?;
    let removed: Vec<Watch> = self
      .watches()
      .extract_if(.., |watch| lock(&watch.state).host().name() == name)
      .collect();
    for watch in removed {
      self.forget_token(lock(&watch.state).host());
    }
    Ok(())
  }

  /// Watches a host in the place of the one that had this name.
  fn replace_watch(&self, name: &str, host: Host) {
    let watch = self.watch(host);
    let mut watches = self.watches();
    if let Some(old) = watches
      .iter_mut()
      .find(|watch| lock(&watch.state).host().name() == name)
    {
      *old = watch;
    }
  }

  /// Hands hosts whose color or description changed to their watches, which keep their connections.
  fn show_changes(&self, hosts: &[Host]) {
    for watch in self.watches().iter() {
      let mut state = lock(&watch.state);
      if let Some(host) = hosts.iter().find(|host| host.name() == state.host().name()) {
        state.host = host.clone();
      }
    }
  }

  fn spawn(&self, host: Host, state: Arc<Mutex<HostState>>) -> JoinHandle<()> {
    let (keyring, store) = (self.keyring.clone(), self.store.clone());
    self.runtime.spawn(async move {
      let name = host.name().clone();
      let credentials = host.clone();
      let saved = store.clone();
      let loaded = tokio::task::spawn_blocking(move || {
        let token = saved_token(&*keyring, &credentials)?;
        let certificate = saved.certificate(credentials.name())?;
        let latest = saved.latest(credentials.name())?;
        Ok::<_, Error>((token, certificate, latest))
      })
      .await;
      let (token, certificate, latest) = match loaded {
        Ok(Ok(loaded)) => loaded,
        Ok(Err(error)) => {
          log::error!("{name}: {error}");
          lock(&state).apply(&Event::Disconnected {
            reason: error.to_string(),
            retrying: false,
          });
          return;
        }
        Err(error) => {
          log::error!("{name}: {error}");
          return;
        }
      };
      let (sender, mut receiver) = mpsc::unbounded_channel();
      let source = Source::new(host)
        .with_certificate(certificate)
        .with_latest(latest)
        .with_token(token);
      let mut averager = Averager::default();
      let ingest = async {
        while let Some(event) = receiver.recv().await {
          lock(&state).apply(&event);
          let saved = match event {
            Event::Connected(_) => Ok(()),
            Event::CertificateChanged {
              ..
            }
            | Event::Disconnected {
              ..
            } => record(&store, &name, averager.flush().as_slice()),
            Event::History(readings) => record(&store, &name, &readings),
            Event::Snapshot(snapshot) => record(&store, &name, averager.push(snapshot.reading()).as_slice()),
            Event::Trusted(certificate) => tokio::task::block_in_place(|| store.trust(&name, &certificate)),
          };
          if let Err(error) = saved {
            log::error!("{name}: {error}");
          }
        }
      };
      tokio::join!(source.run(sender), ingest);
    })
  }

  fn start_pruning(&self) {
    let (settings, store) = (self.settings.clone(), self.store.clone());
    self.runtime.spawn(async move {
      let mut timer = tokio::time::interval(PRUNE_EVERY);
      loop {
        timer.tick().await;
        let keep = Duration::from_secs(lock(&settings).history().days() as u64 * 24 * 60 * 60);
        if let Err(error) = tokio::task::block_in_place(|| store.prune(mako_model::now(), keep)) {
          log::error!("cannot drop old history: {error}");
        }
      }
    });
  }

  fn stop(&self, task: Option<JoinHandle<()>>) {
    if let Some(task) = task {
      task.abort();
      let _ = self.runtime.block_on(task);
    }
  }

  fn stop_watch(&self, name: &str) {
    let task = self
      .watches()
      .iter_mut()
      .find(|watch| lock(&watch.state).host().name() == name)
      .and_then(|watch| watch.task.take());
    self.stop(task);
  }

  fn trust(&self, name: &str, fingerprint: &str) -> Result<(), Error> {
    let host = self.watches().iter().find_map(|watch| {
      let state = lock(&watch.state);
      match state.status() {
        Status::CertificateChanged {
          presented, ..
        } if state.host().name() == name => Some((state.host().clone(), presented.clone())),
        _ => None,
      }
    });
    let Some((host, presented)) = host else {
      return Ok(());
    };
    if presented != fingerprint {
      return Err(Error::CertificateMoved(name.to_owned()));
    }
    self.stop_watch(name);
    self.store.trust(name, fingerprint)?;
    self.replace_watch(name, host);
    Ok(())
  }

  /// Makes the watch of a host. `follow_collecting` starts it. A host with history that cannot be read is still watched.
  fn watch(&self, host: Host) -> Watch {
    let now = mako_model::now();
    let recent = self.store.history(host.name(), now - LIVE_WINDOW_MS, now, 12);
    let kept = recent.and_then(|recent| Ok((recent, self.store.latest(host.name())?)));
    let (recent, last_seen) = kept.unwrap_or_else(|error| {
      log::error!("{}: cannot read its history: {error}", host.name());
      (Vec::new(), None)
    });
    Watch {
      state: Arc::new(Mutex::new(HostState::new(host, last_seen, recent))),
      task: None,
    }
  }

  fn watches(&self) -> MutexGuard<'_, Vec<Watch>> {
    lock(&self.watches)
  }
}

struct Watch {
  state: Arc<Mutex<HostState>>,
  task: Option<JoinHandle<()>>,
}

fn check_token(host: &Host, token: &str) -> Result<(), Error> {
  if host.source().needs_token() && token.is_empty() {
    return Err(Error::Token("Paste the API token first.".into()));
  }
  Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reads the token of a host. An agent does without one, so there a keyring that does not answer is no error.
fn saved_token(keyring: &dyn Keyring, host: &Host) -> Result<Option<Zeroizing<String>>, Error> {
  if !host.source().uses_keyring() {
    return Ok(None);
  }
  match keyring.load(host) {
    Err(error) if !host.source().needs_token() => {
      log::warn!("{}: no old agent token: {error}", host.name());
      Ok(None)
    }
    token => Ok(token?),
  }
}

fn record(store: &Store, host: &str, readings: &[Reading]) -> Result<(), mako_store::Error> {
  if readings.is_empty() {
    return Ok(());
  }
  tokio::task::block_in_place(|| store.record(host, readings))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod monitor {
    use std::collections::BTreeMap;

    use mako_config::SourceType;

    use super::*;

    /// A keyring in memory that fails when a test asks it to.
    #[derive(Default)]
    struct StandIn {
      entries: Mutex<BTreeMap<String, String>>,
      is_locked: AtomicBool,
      /// How many more saves work, or nothing when all do.
      saves_left: Mutex<Option<usize>>,
    }

    impl StandIn {
      fn token(&self, host: &Host) -> Option<String> {
        self.load(host).unwrap().map(|token| token.to_string())
      }
    }

    impl Keyring for StandIn {
      fn delete(&self, host: &Host) -> Result<(), mako_config::Error> {
        lock(&self.entries).remove(&entry(host));
        Ok(())
      }

      fn load(&self, host: &Host) -> Result<Option<Zeroizing<String>>, mako_config::Error> {
        if self.is_locked.load(Ordering::SeqCst) {
          return Err(mako_config::Error::Invalid("the keyring is locked".into()));
        }
        Ok(lock(&self.entries).get(&entry(host)).cloned().map(Zeroizing::new))
      }

      fn save(&self, host: &Host, token: &str) -> Result<(), mako_config::Error> {
        if let Some(left) = lock(&self.saves_left).as_mut() {
          *left = left
            .checked_sub(1)
            .ok_or_else(|| mako_config::Error::Invalid("the keyring is locked".into()))?;
        }
        lock(&self.entries).insert(entry(host), token.to_owned());
        Ok(())
      }
    }

    fn entry(host: &Host) -> String {
      format!("{} {}", host.name(), host.address())
    }

    /// Puts a folder where the settings file goes, so that no settings can be saved.
    fn block_settings(folder: &tempfile::TempDir) {
      let path = folder.path().join("config.toml");
      let _ = std::fs::remove_file(&path);
      std::fs::create_dir(path).unwrap();
    }

    /// Runs SQL on the history as another program would.
    fn sql(folder: &tempfile::TempDir, sql: &str) {
      let history = rusqlite::Connection::open(folder.path().join("history.db")).unwrap();
      history.execute_batch(sql).unwrap();
    }

    /// Makes one kind of write to a table of the history fail, at once or only when the transaction ends.
    fn break_history(folder: &tempfile::TempDir, write: &str, at_the_end: bool) {
      let fail = if at_the_end {
        "INSERT INTO child VALUES (1)"
      } else {
        "SELECT RAISE(ABORT, 'broken')"
      };
      sql(
        folder,
        &format!(
          "CREATE TABLE IF NOT EXISTS parent (id INTEGER PRIMARY KEY);
           CREATE TABLE IF NOT EXISTS child (id REFERENCES parent (id) DEFERRABLE INITIALLY DEFERRED);
           DROP TRIGGER IF EXISTS broken;
           CREATE TRIGGER broken BEFORE {write} BEGIN {fail}; END;"
        ),
      );
    }

    fn open(folder: &tempfile::TempDir) -> Monitor {
      open_with(folder, &Arc::default())
    }

    fn open_with(folder: &tempfile::TempDir, keyring: &Arc<StandIn>) -> Monitor {
      Monitor::open_with(
        Some(folder.path().join("config.toml")),
        Some(folder.path().join("history.db")),
        keyring.clone(),
      )
      .unwrap()
    }

    mod add_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_needs_no_token_and_no_keyring_for_an_agent() {
        let folder = tempfile::tempdir().unwrap();
        let keyring: Arc<StandIn> = Arc::default();
        keyring.is_locked.store(true, Ordering::SeqCst);
        *lock(&keyring.saves_left) = Some(0);
        let monitor = open_with(&folder, &keyring);
        let host = Host::new("box", "127.0.0.1:1", SourceType::Agent).unwrap();
        monitor.add_host(host, "a key typed for TrueNAS").unwrap();
        assert!(lock(&keyring.entries).is_empty());
        let reason = loop {
          if let Status::Offline(reason) = monitor.hosts()[0].status() {
            break reason.clone();
          }
          std::thread::sleep(Duration::from_millis(10));
        };
        assert!(!reason.contains("keyring"), "{reason}");
      }

      #[test]
      fn it_refuses_a_truenas_host_with_no_token_before_it_saves_anything() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = Host::new("nas", "nas.lan", SourceType::TrueNas).unwrap();
        assert!(monitor.add_host(host, " ").is_err());
        assert!(monitor.hosts().is_empty());
        assert!(!folder.path().join("config.toml").exists());
      }

      #[test]
      fn it_survives_a_restart_until_the_host_is_removed() {
        let folder = tempfile::tempdir().unwrap();
        let host = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        open(&folder).add_host(host.clone(), "").unwrap();
        let monitor = open(&folder);
        assert_eq!(monitor.hosts()[0].host(), &host.clone().with_color(Gem::Blue));
        assert!(monitor.add_host(host, "").is_err());
        monitor.remove_host("pi").unwrap();
        drop(monitor);
        assert!(open(&folder).hosts().is_empty());
      }

      #[test]
      fn it_keeps_old_history_when_the_host_is_not_saved() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let at = mako_model::now();
        let reading = Reading::default().with_at(at).with_cpu(Some(5.0));
        monitor.store.record("nas", &[reading]).unwrap();
        monitor.store.trust("nas", "abc").unwrap();
        let host = Host::new("nas", "127.0.0.1:1", SourceType::TrueNas).unwrap();
        let keeps_all = || {
          assert_eq!(monitor.store.latest("nas").unwrap(), Some(at));
          assert_eq!(monitor.store.certificate("nas").unwrap().as_deref(), Some("abc"));
          assert_eq!(keyring.token(&host), None);
          assert!(monitor.hosts().is_empty());
        };
        *lock(&keyring.saves_left) = Some(0);
        assert!(monitor.add_host(host.clone(), "1-key").is_err());
        keeps_all();
        *lock(&keyring.saves_left) = None;
        block_settings(&folder);
        assert!(monitor.add_host(host.clone(), "1-key").is_err());
        keeps_all();
        std::fs::remove_dir(folder.path().join("config.toml")).unwrap();
        monitor.add_host(host.clone(), "1-key").unwrap();
        assert_eq!(monitor.store.latest("nas").unwrap(), None);
        monitor.remove_host("nas").unwrap();
        monitor.add_host(host.clone(), "2-key").unwrap();
        assert_eq!(keyring.token(&host).as_deref(), Some("2-key"));
      }

      #[test]
      fn it_keeps_a_token_until_the_host_is_removed() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let host = Host::new("nas", "127.0.0.1:1", SourceType::TrueNas).unwrap();
        monitor.add_host(host.clone(), " 1-key ").unwrap();
        assert_eq!(keyring.token(&host).as_deref(), Some("1-key"));
        monitor.remove_host("nas").unwrap();
        assert_eq!(keyring.token(&host), None);
        *lock(&keyring.saves_left) = Some(0);
        assert!(monitor.add_host(host, "1-key").is_err());
        assert!(monitor.hosts().is_empty());
      }
    }

    mod edit_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_puts_the_old_token_back_when_a_new_source_is_not_saved() {
        for (from, to) in [
          (SourceType::Agent, SourceType::TrueNas),
          (SourceType::TrueNas, SourceType::Agent),
        ] {
          let folder = tempfile::tempdir().unwrap();
          let keyring = Arc::default();
          let monitor = open_with(&folder, &keyring);
          let host = |source| Host::new("box", "127.0.0.1:1", source).unwrap();
          monitor.add_host(host(from), "old").unwrap();
          keyring.save(&host(from), "old").unwrap();
          block_settings(&folder);
          assert!(monitor.edit_host("box", host(to), "new").is_err());
          assert_eq!(keyring.token(&host(from)).as_deref(), Some("old"));
          assert_eq!(monitor.settings().hosts()[0].source(), from);
          assert!(monitor.watches()[0].task.is_some());
          if to == SourceType::TrueNas {
            *lock(&keyring.saves_left) = Some(1);
            let error = monitor.edit_host("box", host(to), "new").unwrap_err();
            assert!(matches!(error, Error::TokenLost { .. }), "{error}");
          }
        }
      }

      #[test]
      fn it_moves_the_token_of_an_old_agent_and_forgets_it_with_the_source() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let host = |name, source| Host::new(name, "127.0.0.1:1", source).unwrap();
        let (first, second) = (host("box", SourceType::Agent), host("crate", SourceType::Agent));
        monitor.add_host(first.clone(), "").unwrap();
        keyring.save(&first, "mako1-old").unwrap();
        monitor.edit_host("box", second.clone(), "").unwrap();
        assert_eq!(keyring.token(&first), None);
        assert_eq!(keyring.token(&second).as_deref(), Some("mako1-old"));
        monitor
          .edit_host("crate", host("crate", SourceType::TrueNas), "1-key")
          .unwrap();
        assert_eq!(keyring.token(&second).as_deref(), Some("1-key"));
        monitor.edit_host("crate", second.clone(), "1-key").unwrap();
        assert_eq!(keyring.token(&second), None);
      }

      #[test]
      fn it_moves_the_token_with_the_name_and_the_address() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let host = |name, address| Host::new(name, address, SourceType::TrueNas).unwrap();
        let (first, second, third) = (
          host("nas", "127.0.0.1:1"),
          host("tank", "127.0.0.1:1"),
          host("tank", "127.0.0.1:2"),
        );
        monitor.add_host(first.clone(), "1-key").unwrap();
        monitor.edit_host("nas", second.clone(), "").unwrap();
        assert_eq!(keyring.token(&first), None);
        assert_eq!(keyring.token(&second).as_deref(), Some("1-key"));
        monitor.edit_host("tank", third.clone(), "").unwrap();
        assert_eq!(keyring.token(&second), None);
        assert_eq!(keyring.token(&third).as_deref(), Some("1-key"));
        let ssh = Host::new("tank", "127.0.0.1:2", SourceType::Ssh).unwrap();
        monitor.edit_host("tank", ssh, "").unwrap();
        assert_eq!(keyring.token(&third), None);
      }

      #[test]
      fn it_renames_a_host_in_place_and_keeps_its_history() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        for name in ["pi", "nas"] {
          let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
        }
        let at = mako_model::now();
        monitor
          .store
          .record("pi", &[Reading::default().with_at(at).with_cpu(Some(5.0))])
          .unwrap();
        let berry = Host::new("berry", "127.0.0.1:2", SourceType::Ssh).unwrap();
        monitor.edit_host("pi", berry, "").unwrap();
        let hosts = monitor.hosts();
        assert_eq!(hosts[0].host().name(), "berry");
        assert_eq!(hosts[0].host().color(), Gem::Blue);
        assert_eq!(hosts[0].last_seen(), Some(at));
        let taken = Host::new("nas", "127.0.0.1:2", SourceType::Ssh).unwrap();
        assert!(monitor.edit_host("berry", taken, "").is_err());
        assert_eq!(monitor.hosts().len(), 2);
      }

      #[test]
      fn it_keeps_the_connection_when_only_the_looks_change() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = Host::new("desk", "", SourceType::Local).unwrap();
        monitor.add_host(host.clone(), "").unwrap();
        let task = monitor.watches()[0].task.as_ref().unwrap().id();
        monitor
          .edit_host("desk", host.with_description("Mine".into()), "")
          .unwrap();
        monitor.set_color("desk", Gem::Teal).unwrap();
        assert_eq!(monitor.watches()[0].task.as_ref().unwrap().id(), task);
        let shown = monitor.hosts()[0].host().clone();
        assert_eq!((shown.description().as_str(), shown.color()), ("Mine", Gem::Teal));
        assert_eq!(monitor.settings().hosts(), [shown]);
      }
    }

    mod history {
      use pretty_assertions::assert_eq;

      use super::*;

      const BREAKS: [(&str, bool); 5] = [
        ("DELETE ON readings", false),
        ("UPDATE ON readings", false),
        ("DELETE ON certificates", false),
        ("DELETE ON certificates", true),
        ("UPDATE ON readings", true),
      ];

      fn seed(monitor: &Monitor, name: &str, at: i64) {
        let reading = Reading::default().with_at(at).with_cpu(Some(5.0));
        monitor.store.record(name, &[reading]).unwrap();
        monitor.store.trust(name, "abc").unwrap();
      }

      #[test]
      fn it_keeps_a_host_whole_when_the_database_fails() {
        for (write, at_the_end) in BREAKS {
          let folder = tempfile::tempdir().unwrap();
          let keyring = Arc::default();
          let monitor = open_with(&folder, &keyring);
          let host = |name, address| Host::new(name, address, SourceType::TrueNas).unwrap();
          let nas = host("nas", "127.0.0.1:1");
          monitor.add_host(nas.clone(), "1-key").unwrap();
          let at = mako_model::now();
          seed(&monitor, "nas", at);
          // What an earlier host of that name left behind.
          seed(&monitor, "tank", at - 1);
          let settings = std::fs::read(folder.path().join("config.toml")).unwrap();
          break_history(&folder, write, at_the_end);
          let is_whole = |what: &str| {
            let what = format!("{what}: {write}, {at_the_end}");
            assert_eq!(monitor.store.latest("nas").unwrap(), Some(at), "{what}");
            assert_eq!(monitor.store.latest("tank").unwrap(), Some(at - 1), "{what}");
            assert_eq!(
              monitor.store.certificate("nas").unwrap().as_deref(),
              Some("abc"),
              "{what}"
            );
            assert_eq!(keyring.token(&nas).as_deref(), Some("1-key"), "{what}");
            assert_eq!(lock(&keyring.entries).len(), 1, "{what}");
            assert_eq!(monitor.settings().hosts().len(), 1, "{what}");
            assert_eq!(
              std::fs::read(folder.path().join("config.toml")).unwrap(),
              settings,
              "{what}"
            );
            assert!(monitor.watches()[0].task.is_some(), "{what}");
          };
          monitor.edit_host("nas", host("tank", "127.0.0.1:2"), "").unwrap_err();
          is_whole("edit");
          if !write.starts_with("UPDATE") {
            monitor.add_host(host("tank", "127.0.0.1:3"), "2-key").unwrap_err();
            is_whole("add");
            monitor.remove_host("nas").unwrap_err();
            is_whole("remove");
          }
          sql(&folder, "DROP TRIGGER broken");
          monitor.add_host(host("tank", "127.0.0.1:3"), "2-key").unwrap();
          assert_eq!(monitor.hosts()[1].last_seen(), None);
        }
      }

      #[test]
      fn it_watches_a_host_whose_history_cannot_be_read() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        sql(&folder, "DROP TABLE readings");
        let watch = monitor.watch(Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap());
        assert!(lock(&watch.state).live().is_empty());
      }
    }

    mod move_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reorders_the_hosts_and_remembers_it() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        for name in ["a", "b", "c"] {
          let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
        }
        monitor.move_host("c", -1).unwrap();
        let order = |monitor: &Monitor| {
          monitor
            .hosts()
            .iter()
            .map(|host| host.host().name().clone())
            .collect::<String>()
        };
        assert_eq!(order(&monitor), "acb");
        drop(monitor);
        assert_eq!(order(&open(&folder)), "acb");
      }
    }

    mod trust_certificate {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_trusts_what_a_truenas_host_shows_and_connects_again() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let changed = Event::CertificateChanged {
          known: "old".into(),
          presented: "new".into(),
        };
        let host = Host::new("nas", "127.0.0.1:1", SourceType::TrueNas).unwrap();
        let state = Arc::new(Mutex::new(HostState::new(host, None, Vec::new())));
        lock(&state).apply(&changed);
        monitor.watches().push(Watch {
          state,
          task: Some(monitor.runtime.spawn(async {})),
        });
        let is_waiting = || matches!(monitor.hosts()[0].status(), Status::CertificateChanged { .. });
        let error = monitor.trust_certificate("nas", "seen before").unwrap_err();
        assert!(matches!(error, Error::CertificateMoved(_)), "{error}");
        assert_eq!(monitor.store.certificate("nas").unwrap(), None);
        assert!(is_waiting());
        break_history(&folder, "INSERT ON certificates", false);
        monitor.trust_certificate("nas", "new").unwrap_err();
        assert_eq!(monitor.store.certificate("nas").unwrap(), None);
        assert!(is_waiting() || monitor.watches()[0].task.is_some());
        sql(&folder, "DROP TRIGGER broken");
        lock(&monitor.watches()[0].state).apply(&changed);
        monitor.trust_certificate("nas", "new").unwrap();
        assert_eq!(monitor.store.certificate("nas").unwrap().as_deref(), Some("new"));
        assert!(!is_waiting());
      }
    }

    mod set_collecting {
      use super::*;

      #[test]
      fn it_stops_and_restarts_every_watch() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        monitor.add_host(host, "").unwrap();
        monitor.set_collecting(false);
        assert!(monitor.watches()[0].task.is_none());
        monitor.set_collecting(true);
        assert!(monitor.watches()[0].task.is_some());
      }

      #[test]
      fn it_waits_for_the_end_of_a_change_and_follows_the_newest_request() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = |name| Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
        monitor.add_host(host("pi"), "").unwrap();
        let failed = monitor.change(|| {
          monitor.stop_watch("pi");
          monitor.set_collecting(true);
          assert!(monitor.watches()[0].task.is_none());
          Err(Error::Token("no".into()))
        });
        assert!(failed.is_err());
        assert!(monitor.watches()[0].task.is_some());
        monitor
          .change(|| {
            monitor.set_collecting(false);
            assert!(monitor.watches()[0].task.is_some());
            Ok(())
          })
          .unwrap();
        assert!(monitor.watches()[0].task.is_none());
        monitor.add_host(host("nas"), "").unwrap();
        monitor.edit_host("nas", host("box"), "").unwrap();
        assert!(monitor.watches().iter().all(|watch| watch.task.is_none()));
      }
    }
  }
}
