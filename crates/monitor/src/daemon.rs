//! The watcher of Mako, which runs without a window on the computer of Mako and sends alerts also while Mako is closed.
//! It watches the hosts of one settings file, with the keys in the keyring, and stops while the computer sleeps.

pub(crate) mod hosts;
pub mod way;

use std::{
  fs::{File as Lock, OpenOptions, TryLockError},
  io::ErrorKind,
  path::{Path, PathBuf},
  process::{Command, Stdio},
  sync::Arc,
  time::{Duration, SystemTime},
};

use hosts::Keys;
use mako_config::{File, Keyring, SystemKeyring};
use mako_files::rights;
use mako_model::{Item, ItemId, RuleHosts, WatchedHost, WatcherReport};
use mako_store::Store;
use mako_updater::Updater;
use mako_watcher::{Handle, Running, StateFile, call::Caller};
use tokio::{
  sync::{mpsc, oneshot},
  time::Instant,
};
use way::Way;

use crate::{Error, Start, monitor::history_path};

/// How often the watcher looks whether the settings file changed.
const GLANCE: Duration = Duration::from_secs(2);
const LOCK: &str = "watcher.lock";
/// How often the watcher asks the keyring and the history again, where a change leaves the settings file as it is.
const LOOK: Duration = Duration::from_secs(60);
/// How long a watcher waits for an older one to stop, which a newer Mako asked to.
const PATIENCE: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(50);

struct Hosts {
  omitted: Vec<ItemId>,
  watched: Vec<Item<WatchedHost>>,
}

/// The folder of the watcher for one settings file: `mako/watcher-…` in the state folder of this user.
pub fn folder(settings: &File) -> Option<PathBuf> {
  let path = settings.path().to_string_lossy();
  let hash = path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
    (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
  });
  Some(dir_spec::state_home()?.join(format!("mako/watcher-{hash:016x}")))
}

/// Takes the folder for this watcher alone, or gives nothing when another one holds it for longer than an old watcher
/// takes to stop. The system gives it back when the process ends in any way.
pub(crate) fn hold(folder: &Path, patience: Duration) -> Result<Option<Lock>, Error> {
  rights::create_folder(folder)?;
  // It leaves a folder that is there as it is, and whoever can write in this one can change where the alerts go.
  rights::check_own(folder)?;
  let path = folder.join(LOCK);
  let file = match rights::create_file(&path) {
    Err(error) if error.kind() == ErrorKind::AlreadyExists => OpenOptions::new().read(true).write(true).open(&path),
    file => file,
  }?;
  let deadline = Instant::now() + patience;
  loop {
    match file.try_lock() {
      Ok(()) => return Ok(Some(file)),
      Err(TryLockError::WouldBlock) if Instant::now() < deadline => std::thread::sleep(STEP),
      Err(TryLockError::WouldBlock) => return Ok(None),
      Err(TryLockError::Error(error)) => return Err(error.into()),
    }
  }
}

/// Starts `program --watcher` for this settings file, as a program that goes on after Mako, apart from its terminal.
pub fn launcher(program: PathBuf, settings: &File) -> Start {
  let config = settings.path().clone();
  Box::new(move || {
    let mut command = Command::new(&program);
    command.arg("--watcher").arg("--config").arg(&config);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    // A new group with no console of its own.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0000_0008 | 0x0000_0200);
    let mut child = command.spawn()?;
    // Takes in its end, so that no dead process stays behind while Mako runs.
    std::thread::spawn(move || child.wait());
    Ok(())
  })
}

/// Runs the watcher of this settings file until a Mako stops it. It returns when another one runs.
pub fn run(config: Option<PathBuf>) -> Result<(), Error> {
  let file = File::new(config)?;
  let folder = folder(&file).ok_or(mako_config::Error::XdgDirNotFound("state"))?;
  run_with(file, &folder, Arc::new(SystemKeyring), &history_path()?, Caller::new())
}

/// Runs the watcher as `run` does, with this folder, keyring and history, and this caller for its messages.
pub(crate) fn run_with(
  file: File,
  folder: &Path,
  keyring: Arc<dyn Keyring>,
  history: &Path,
  caller: Caller,
) -> Result<(), Error> {
  let Some(_lock) = hold(folder, PATIENCE)? else {
    log::info!("another watcher runs for these settings");
    return Ok(());
  };
  if !crate::import::watcher_may_start(history)? {
    log::warn!("the watcher waits for Mako to finish an import");
    return Ok(());
  }
  let store = Store::open(history)?;
  let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
  runtime.block_on(async {
    let running = Running::start_with(StateFile::new(folder), Updater::new(), caller)?;
    let (ready, is_ready) = oneshot::channel();
    let following = tokio::spawn(follow(file, keyring, Arc::new(store), running.handle(), ready));
    // So the first report that Mako gets has the hosts.
    let _ = is_ready.await;
    let (stop, mut stopped) = mpsc::channel(1);
    tokio::spawn(Way::open(folder).await?.serve(running.handle(), stop));
    tokio::select! {
      _ = following => {}
      _ = stopped.recv() => {}
    }
    log::info!("the watcher stops");
    running.stop().await;
    Ok(())
  })
}

/// Gives the hosts of the settings file to the watcher at once, and again after each change, for as long as it runs.
/// `ready` hears when the first try is over.
async fn follow(file: File, keyring: Arc<dyn Keyring>, store: Arc<Store>, handle: Handle, ready: oneshot::Sender<()>) {
  let mut ready = Some(ready);
  let keys = Arc::new(std::sync::Mutex::new(Keys::default()));
  let reports = handle.follow();
  let mut seen: Option<(SystemTime, u64)> = None;
  let mut seen_rules = None;
  let mut looked = Instant::now();
  let mut is_first = true;
  loop {
    let stamp = std::fs::metadata(file.path()).and_then(|file| Ok((file.modified()?, file.len())));
    let stamp = stamp.ok();
    let rules = rules(&reports.borrow());
    let is_changed = is_first || stamp != seen;
    if is_changed || seen_rules.as_ref() != Some(&rules) || looked.elapsed() >= LOOK {
      let (file, keyring, store, keys) = (file.clone(), keyring.clone(), store.clone(), keys.clone());
      let given = rules.clone();
      // The keyring and the history can block.
      let hosts = tokio::task::spawn_blocking(move || {
        let mut keys = keys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        read_hosts(&file, is_changed, &mut keys, keyring.as_ref(), &store, &given)
      });
      match hosts.await {
        Ok(Ok(hosts)) => handle.set_hosts(hosts.watched, hosts.omitted),
        // The watcher goes on with the hosts it has, and tries again at the next look.
        Ok(Err(error)) => log::warn!("the watcher cannot read the hosts of Mako: {error}"),
        Err(_) => log::error!("the watcher failed to read the hosts of Mako"),
      }
      (seen, seen_rules, looked, is_first) = (stamp, Some(rules), Instant::now(), false);
      if let Some(ready) = ready.take() {
        let _ = ready.send(());
      }
    }
    tokio::time::sleep(GLANCE).await;
  }
}

/// Reads the hosts of the settings file, with the keys that these rules need.
fn read_hosts(
  file: &File,
  is_changed: bool,
  keys: &mut Keys,
  keyring: &dyn Keyring,
  store: &Store,
  rules: &[RuleHosts],
) -> Result<Hosts, Error> {
  // Before the load, so that the next one that works reads the keys again when this one fails.
  if is_changed {
    keys.forget_reads();
  }
  let settings = file.load()?;
  let watched = keys.watched(&settings, keyring, store, rules)?;
  let omitted = settings
    .hosts()
    .iter()
    .map(|host| host.id())
    .filter(|id| !watched.iter().any(|host| host.id() == *id))
    .collect();
  Ok(Hosts {
    omitted,
    watched,
  })
}

/// The hosts that each rule of the watcher covers.
fn rules(report: &WatcherReport) -> Vec<RuleHosts> {
  match report {
    WatcherReport::Watching(watching) => {
      let rules = watching.setup.rules.iter();
      rules.map(|rule| rule.value().hosts().clone()).collect()
    }
    WatcherReport::CannotRead(_) | WatcherReport::Stopped => Vec::new(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod folder {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_each_settings_file_its_own() {
      let file = |path: &str| File::new(Some(path.into())).unwrap();
      let one = folder(&file("/tmp/one/config.toml")).unwrap();
      assert_eq!(folder(&file("/tmp/one/config.toml")).unwrap(), one);
      assert_ne!(folder(&file("/tmp/two/config.toml")).unwrap(), one);
    }
  }

  mod hold {
    use super::*;

    #[test]
    fn it_leaves_a_folder_that_others_can_change() {
      let state = tempfile::tempdir().unwrap();
      let folder = state.path().join("watcher-1");
      rights::create_folder(&folder).unwrap();
      rights::share(&folder, "w");
      let error = hold(&folder, Duration::ZERO).unwrap_err();
      assert!(error.to_string().contains("open to changes by other users"), "{error}");
      assert!(!folder.join(LOCK).exists());
      assert!(rights::read(&folder).unwrap().is_written_by_others);
    }

    #[test]
    fn it_lets_one_watcher_hold_a_folder() {
      let state = tempfile::tempdir().unwrap();
      let folder = state.path().join("mako/watcher-1");
      let first = hold(&folder, Duration::ZERO).unwrap();
      assert!(first.is_some());
      assert!(hold(&folder, Duration::from_millis(100)).unwrap().is_none());
      drop(first);
      assert!(hold(&folder, Duration::ZERO).unwrap().is_some());
      let rights = rights::read(&folder).unwrap();
      assert!(!rights.is_read_by_others && !rights.is_written_by_others);
    }
  }

  mod read_hosts {
    use mako_config::{Host, SourceType};
    use mako_model::{HostSource, Secret};
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::monitor::tests::monitor::StandIn;

    #[test]
    fn it_finds_the_hosts_beside_bad_appearance_settings() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("config.toml");
      let host = "[[hosts]]\nname = 'pi'\naddress = 'pi.lan'\nsource = 'ssh'\n";
      let file = File::new(Some(path.clone())).unwrap();
      let store = Store::open(&folder.path().join("history.db")).unwrap();
      for appearance in [
        "orb = 3\n",
        "orb = 'bad'\n",
        "area_overlay = 3\nfont = 3\ngraph_titles = 3\ntext_size = '200%'\npixel_titles = []\n",
        "theme_dark = 3\ntheme_light = []\n",
        "theme_dark = '../../etc/passwd'\n",
      ] {
        std::fs::write(&path, format!("{appearance}{host}")).unwrap();
        let (keyring, mut keys) = (StandIn::default(), Keys::default());
        let hosts = read_hosts(&file, true, &mut keys, &keyring, &store, &[RuleHosts::Every]).unwrap();
        assert_eq!(hosts.watched.len(), 1);
      }
    }

    #[test]
    fn it_ignores_panel_layouts() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("config.toml");
      let file = File::new(Some(path.clone())).unwrap();
      let store = Store::open(&folder.path().join("history.db")).unwrap();
      let (keyring, mut keys) = (StandIn::default(), Keys::default());
      let mut read = |line: &str| {
        std::fs::write(
          &path,
          format!("[[hosts]]\nname = 'pi'\naddress = 'pi.lan'\nsource = 'ssh'\n{line}\n"),
        )
        .unwrap();
        read_hosts(&file, true, &mut keys, &keyring, &store, &[RuleHosts::Every]).unwrap()
      };
      let before = read("");
      assert_eq!(before.watched.len(), 1);
      for line in ["layout = [[['cpu', 'gpu']]]", "", "layout = 4"] {
        let after = read(line);
        assert_eq!(after.omitted, before.omitted);
        assert_eq!(after.watched, before.watched);
      }
    }

    #[test]
    fn it_lists_each_host_that_the_watcher_leaves_out() {
      let folder = tempfile::tempdir().unwrap();
      let file = File::new(Some(folder.path().join("config.toml"))).unwrap();
      let store = Store::open(&folder.path().join("history.db")).unwrap();
      let before = file.load().unwrap();
      let mut settings = before.clone();
      for (name, address, owner) in [
        ("untrusted", "nas.lan", Some("root")),
        ("missing", "nas.lan", None),
        ("empty", "nas.lan", Some("")),
        (&"n".repeat(101), "nas.lan", Some("root")),
        ("long", &"a".repeat(261), Some("root")),
        ("plain", "http://nas.lan", Some("root")),
      ] {
        if name != "untrusted" {
          store.trust(name, &"ab".repeat(32)).unwrap();
        }
        let host = Host::new(name, address, SourceType::TrueNas)
          .unwrap()
          .with_key_owner(owner.map(str::to_owned));
        settings = settings.with_host(host).unwrap();
      }
      file.save(&before, &settings).unwrap();
      let hosts = read_hosts(
        &file,
        true,
        &mut Keys::default(),
        &StandIn::default(),
        &store,
        &[RuleHosts::Every],
      )
      .unwrap();
      assert!(hosts.watched.is_empty());
      assert_eq!(hosts.omitted, settings.hosts().iter().map(Host::id).collect::<Vec<_>>());
    }

    #[test]
    fn it_reads_a_changed_key_after_the_settings_could_not_be_read() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("config.toml");
      let file = File::new(Some(path.clone())).unwrap();
      let nas = Host::new("nas", "nas.lan", SourceType::TrueNas).unwrap();
      let nas = nas.with_key_owner(Some("root".into()));
      let settings = file.load().unwrap();
      let with_nas = settings.clone().with_host(nas.clone()).unwrap();
      file.save(&settings, &with_nas).unwrap();
      let store = Store::open(&folder.path().join("history.db")).unwrap();
      store.trust("nas", &"ab".repeat(32)).unwrap();
      let (keyring, mut keys) = (StandIn::default(), Keys::default());
      let mut key = |is_changed| {
        let hosts = read_hosts(&file, is_changed, &mut keys, &keyring, &store, &[RuleHosts::Every])?;
        let HostSource::TrueNas {
          key, ..
        } = hosts.watched[0].value().source()
        else {
          panic!("{:?}", hosts.watched);
        };
        Ok::<_, Error>(key.clone())
      };
      keyring.save(&nas, "zq-key").unwrap();
      assert_eq!(key(true).unwrap(), Some(Secret::new("zq-key")));
      keyring.save(&nas, "zq-new").unwrap();
      let text = std::fs::read(&path).unwrap();
      std::fs::write(&path, "half of a").unwrap();
      assert!(key(true).is_err());
      std::fs::write(&path, text).unwrap();
      assert_eq!(key(false).unwrap(), Some(Secret::new("zq-new")));
    }
  }

  mod run_with;
}
