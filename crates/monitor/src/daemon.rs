//! The watcher of Mako, which runs without a window on the computer of Mako and sends alerts also while Mako is closed.
//! It watches the hosts of one settings file, with the keys in the keyring, and stops while the computer sleeps.

mod hosts;
pub mod way;

use std::{
  fs::{File as Lock, OpenOptions, TryLockError},
  io::ErrorKind,
  path::{Path, PathBuf},
  sync::Arc,
  time::{Duration, SystemTime},
};

use hosts::Keys;
use mako_config::{File, Keyring, SystemKeyring};
use mako_store::Store;
use mako_updater::Updater;
use mako_watcher::{Handle, Running, StateFile};
use tokio::{sync::mpsc, time::Instant};
use way::Way;

use crate::{Error, monitor::history_path};

/// How often the watcher looks whether the settings file changed.
const GLANCE: Duration = Duration::from_secs(2);
const LOCK: &str = "watcher.lock";
/// How often the watcher asks the keyring and the history again, where a change leaves the settings file as it is.
const LOOK: Duration = Duration::from_secs(60);

/// The folder of the watcher for one settings file: `mako/watcher-…` in the state folder of this user.
pub fn folder(settings: &File) -> Option<PathBuf> {
  let path = settings.path().to_string_lossy();
  let hash = path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
    (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
  });
  Some(dir_spec::state_home()?.join(format!("mako/watcher-{hash:016x}")))
}

/// Runs the watcher of this settings file until a Mako stops it. It returns at once when another one runs.
pub fn run(config: Option<PathBuf>) -> Result<(), Error> {
  let file = File::new(config)?;
  let folder = folder(&file).ok_or(mako_config::Error::XdgDirNotFound("state"))?;
  let Some(_lock) = hold(&folder)? else {
    log::info!("another watcher runs for these settings");
    return Ok(());
  };
  let store = Store::open(&history_path()?)?;
  let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
  runtime.block_on(async {
    let running = Running::start(StateFile::new(&folder), Updater::new())?;
    let (stop, mut stopped) = mpsc::channel(1);
    tokio::spawn(Way::open(&folder).await?.serve(running.handle(), stop));
    let follow = follow(file, Arc::new(SystemKeyring), Arc::new(store), running.handle());
    tokio::select! {
      () = follow => {}
      _ = stopped.recv() => {}
    }
    log::info!("the watcher stops");
    running.stop().await;
    Ok(())
  })
}

/// Gives the hosts of the settings file to the watcher at once, and again after each change, for as long as it runs.
async fn follow(file: File, keyring: Arc<dyn Keyring>, store: Arc<Store>, handle: Handle) {
  let keys = Arc::new(std::sync::Mutex::new(Keys::default()));
  let mut seen: Option<(SystemTime, u64)> = None;
  let mut looked = Instant::now();
  let mut is_first = true;
  loop {
    let stamp = std::fs::metadata(file.path()).and_then(|file| Ok((file.modified()?, file.len())));
    let stamp = stamp.ok();
    if is_first || stamp != seen || looked.elapsed() >= LOOK {
      let (file, keyring, store, keys) = (file.clone(), keyring.clone(), store.clone(), keys.clone());
      // The keyring and the history can block.
      let hosts = tokio::task::spawn_blocking(move || {
        let settings = file.load()?;
        let mut keys = keys.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok::<_, Error>(keys.watched(&settings, keyring.as_ref(), &store)?)
      });
      match hosts.await {
        Ok(Ok(hosts)) => handle.set_hosts(hosts),
        // The watcher goes on with the hosts it has, and tries again at the next look.
        Ok(Err(error)) => log::warn!("the watcher cannot read the hosts of Mako: {error}"),
        Err(_) => log::error!("the watcher failed to read the hosts of Mako"),
      }
      (seen, looked, is_first) = (stamp, Instant::now(), false);
    }
    tokio::time::sleep(GLANCE).await;
  }
}

/// Takes the folder for this watcher alone, or gives nothing when another one holds it. The system gives it back when
/// the process ends in any way.
fn hold(folder: &Path) -> Result<Option<Lock>, Error> {
  mako_files::rights::create_folder(folder)?;
  let path = folder.join(LOCK);
  let file = match mako_files::rights::create_file(&path) {
    Err(error) if error.kind() == ErrorKind::AlreadyExists => OpenOptions::new().read(true).write(true).open(&path),
    file => file,
  }?;
  match file.try_lock() {
    Ok(()) => Ok(Some(file)),
    Err(TryLockError::WouldBlock) => Ok(None),
    Err(TryLockError::Error(error)) => Err(error.into()),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod folder {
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
    fn it_lets_one_watcher_hold_a_folder() {
      let state = tempfile::tempdir().unwrap();
      let folder = state.path().join("mako/watcher-1");
      let first = hold(&folder).unwrap();
      assert!(first.is_some());
      assert!(hold(&folder).unwrap().is_none());
      drop(first);
      assert!(hold(&folder).unwrap().is_some());
      let rights = mako_files::rights::read(&folder).unwrap();
      assert!(!rights.is_read_by_others && !rights.is_written_by_others);
    }
  }
}
