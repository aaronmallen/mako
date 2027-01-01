//! Save the setup that the window shows, including what an earlier import left to do.

use std::{
  fs,
  io::{self, ErrorKind},
  path::{Path, PathBuf},
  sync::Arc,
};

use mako_config::setup::{Export, Refusal};
use mako_files::{Saved, rights};
use mako_model::{WatcherId, Watching, fingerprint, now};
use serde::{Deserialize, Serialize};

use crate::{Monitor, WatcherState, changes::lock};

pub struct Backup {
  pub counts: Counts,
  pub marks: Marks,
  pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Counts {
  pub destinations: usize,
  pub hosts: usize,
  #[serde(default)]
  pub missing_theme: bool,
  pub rules: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
  #[error("The setup changed. Try again.")]
  Changed,
  #[error(transparent)]
  Config(#[from] mako_config::Error),
  #[error(transparent)]
  Invalid(#[from] Refusal),
  #[error("Mako could not save the setup here: {0}")]
  Place(#[from] io::Error),
  #[error("{0}")]
  Watcher(String),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Marks {
  pub changes: u64,
  pub id: WatcherId,
  /// Compare every byte, including comments. The note must never hold the settings themselves.
  pub settings: Option<String>,
}

impl Marks {
  pub(crate) fn read(path: &Path, watching: &Watching) -> Result<Self, io::Error> {
    let settings = match fs::read(path) {
      Ok(bytes) => Some(fingerprint(&bytes)),
      Err(e) if e.kind() == ErrorKind::NotFound => None,
      Err(e) => return Err(e),
    };
    Ok(Self {
      changes: watching.changes,
      id: watching.id,
      settings,
    })
  }
}

impl Monitor {
  pub fn backup(&self) -> Result<Backup, ExportError> {
    let at = now();
    let (bytes, counts, marks) = self.export_bytes(at)?;
    let folder = self.copies_folder();
    rights::create_folder(&folder)?;
    rights::check_own(&folder)?;
    if rights::read(&folder)?.is_read_by_others {
      rights::make_private(&folder)?;
    }
    let stamp = mako_docs::stamp(at).replace(':', "-");
    for n in 1u64.. {
      let path = folder.join(format!("mako-setup-{stamp}-{n}.json"));
      match rights::create_file(&path) {
        Ok(file) => drop(file),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
        Err(error) => return Err(error.into()),
      }
      if let Err(error) = save(&path, &bytes) {
        let _ = fs::remove_file(&path);
        return Err(error);
      }
      return Ok(Backup {
        counts,
        marks,
        path,
      });
    }
    unreachable!()
  }

  pub fn copies_folder(&self) -> PathBuf {
    self.history.with_file_name("setups")
  }

  pub(crate) fn current(&self) -> Result<Arc<Watching>, ExportError> {
    let watcher = lock(&self.watcher);
    let reason = match watcher.state() {
      WatcherState::CannotRead(reason) => reason.to_string(),
      WatcherState::Connecting => "Mako is connecting to the watcher.".into(),
      WatcherState::MakoTooOld => "The watcher is newer. Update Mako first.".into(),
      WatcherState::NoAnswer {
        ..
      } => "The watcher did not answer.".into(),
      WatcherState::Stopped => "The watcher stopped.".into(),
      WatcherState::Watching => {
        if let Some(shown) = watcher.shown().as_ref().filter(|shown| !shown.is_old) {
          return Ok(shown.watching.clone());
        }
        "The watcher's setup is out of date.".into()
      }
    };
    Err(ExportError::Watcher(reason))
  }

  pub fn export(&self, path: &Path) -> Result<Counts, ExportError> {
    let (bytes, counts, _) = self.export_bytes(now())?;
    save(path, &bytes)?;
    Ok(counts)
  }

  fn export_bytes(&self, at: i64) -> Result<(Vec<u8>, Counts, Marks), ExportError> {
    let watching = self.current()?;
    let marks = Marks::read(self.file.path(), &watching)?;
    let settings = self.settings();
    let mut export = Export::new(&settings, &watching.setup, at)?;
    let themes = mako_config::setup::Selection::new(&settings, &self.themes());
    let missing_theme = themes.missing();
    export.themes = Some(themes);
    let bytes = export.bytes()?;
    Export::parse(&bytes)?;
    if marks != Marks::read(self.file.path(), &*self.current()?)? || settings != self.settings() {
      return Err(ExportError::Changed);
    }
    let counts = Counts {
      destinations: export.destinations.len(),
      hosts: export.hosts.len(),
      missing_theme,
      rules: export.rules.len(),
    };
    Ok((bytes, counts, marks))
  }
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), ExportError> {
  match mako_files::save(path, bytes)? {
    Saved::Kept => Ok(()),
    Saved::Loose(error) => {
      log::warn!("could not flush the setup folder: {error}");
      Ok(())
    }
  }
}

#[cfg(feature = "stand-in")]
impl Monitor {
  pub fn show_watcher(&self, watcher: crate::Watcher) {
    let _ = self.watcher_folder.set(self.history.with_file_name("watcher"));
    *lock(&self.watcher) = watcher;
  }
}

#[cfg(test)]
mod tests {
  use mako_config::{
    Host, SourceType,
    setup::{self, Waiting},
  };
  use mako_model::{Condition, Item, ItemId, Rule, RuleHosts, Setup, Unusable};
  use mako_stand_in::leaks;
  use mako_watcher::{StateFile, Storage};
  use serde_json::json;

  use super::*;
  use crate::{Watcher, monitor::tests::monitor::open_with, waiting::tests::follow};

  fn seed(folder: &tempfile::TempDir, setup: Setup) {
    let path = folder.path().join("watcher");
    fs::create_dir(&path).unwrap();
    let bytes = serde_json::to_vec(&json!({"format":1,"id":WatcherId::random().unwrap(),"setup":setup})).unwrap();
    StateFile::new(&path).write(&bytes).unwrap();
  }

  mod monitor {
    use super::*;

    mod backup {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_both_copies_and_notices_a_change_of_one_byte() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open_with(&folder, &Arc::default());
        let running = follow(&monitor, &folder);
        let first = monitor.backup().unwrap();
        let second = monitor.backup().unwrap();
        assert_ne!(first.path, second.path);
        assert_eq!(first.marks, second.marks);
        for path in [&first.path, &second.path, &folder.path().join("setups")] {
          let access = rights::read(path).unwrap();
          assert!(access.is_own && !access.is_read_by_others && !access.is_written_by_others);
        }
        fs::write(monitor.file.path(), "\n").unwrap();
        assert_ne!(first.marks, monitor.backup().unwrap().marks);
        monitor.runtime.block_on(running.stop());
      }
    }

    mod export {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_checks_the_text_and_leaves_the_old_file_on_failure() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open_with(&folder, &Arc::default());
        let running = follow(&monitor, &folder);
        let path = folder.path().join("setup.json");
        fs::write(&path, b"old").unwrap();
        let place = || {
          Item::new(
            ItemId::random().unwrap(),
            setup::Destination {
              name: "Same".into(),
              service: setup::Service::Discord,
            },
          )
        };
        monitor
          .update_settings(|s| {
            s.with_waiting(Waiting {
              destinations: vec![place(), place()],
              ..Waiting::default()
            })
          })
          .unwrap();
        assert!(matches!(monitor.export(&path), Err(ExportError::Invalid(_))));
        assert_eq!(fs::read(&path).unwrap(), b"old");
        monitor.update_settings(|s| s.with_waiting(Waiting::default())).unwrap();
        assert!(matches!(
          monitor.export(&folder.path().join("gone/file")),
          Err(ExportError::Place(_))
        ));
        monitor.runtime.block_on(running.stop());
      }

      #[test]
      fn it_keeps_what_waits_and_the_rules_that_name_it() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open_with(&folder, &Arc::default());
        let host = Host::new("box", "127.0.0.1:1", SourceType::Agent).unwrap();
        let id = ItemId::random().unwrap();
        let waiting = Waiting {
          approvals: vec![host.id()],
          destinations: vec![Item::new(
            id,
            setup::Destination {
              name: "Place".into(),
              service: setup::Service::Discord,
            },
          )],
          outside: true,
          ..Waiting::default()
        };
        monitor.add_host(host, "").unwrap();
        monitor.update_settings(|s| s.with_waiting(waiting)).unwrap();
        let rule = Rule::new("Updates", Condition::Update, RuleHosts::Every, vec![id], None);
        seed(
          &folder,
          Setup {
            rules: vec![Item::new(ItemId::random().unwrap(), rule)],
            ..Setup::default()
          },
        );
        let running = follow(&monitor, &folder);
        let copy = monitor.backup().unwrap();
        let file = Export::read(&copy.path).unwrap();
        assert!(file.outside && file.hosts[0].approval);
        assert_eq!(file.destinations[0].name, "Place");
        assert_eq!(file.rules[0].destinations, ["Place"]);
        monitor.runtime.block_on(running.stop());
      }

      #[test]
      fn it_keeps_only_the_chosen_colors_in_the_copy_and_reports_a_broken_theme() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open_with(&folder, &Arc::default());
        let running = follow(&monitor, &folder);
        let themes = monitor.themes();
        themes
          .create(
            "north",
            b"# private comment\ntheme[main_bg]=\"#123456\"\ntheme[private]=\"#abcdef\"",
          )
          .unwrap();
        monitor
          .update_settings(|s| {
            s.with_theme_dark(Some("north".into()))
              .with_theme_light(Some("north".into()))
          })
          .unwrap();
        let copy = monitor.backup().unwrap();
        assert!(!copy.counts.missing_theme);
        let bytes = fs::read(copy.path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("private"));
        let choice = Export::parse(&bytes).unwrap().themes.unwrap();
        assert_eq!(choice.colors.len(), 1);
        assert_eq!(choice.colors["north"]["main_bg"], 0x123456);
        let path = themes.folder().join("north.theme");
        fs::write(&path, "broken").unwrap();
        assert!(monitor.backup().unwrap().counts.missing_theme);
        fs::remove_file(path).unwrap();
        let copy = monitor.backup().unwrap();
        assert!(copy.counts.missing_theme);
        assert_eq!(Export::read(&copy.path).unwrap().themes.unwrap().dark, "north");
        monitor.runtime.block_on(running.stop());
      }

      #[test]
      fn it_leaves_every_secret_of_the_running_watcher_out() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open_with(&folder, &Arc::default());
        seed(&folder, leaks::setup());
        let running = follow(&monitor, &folder);
        let path = folder.path().join("setup.json");
        let counts = monitor.export(&path).unwrap();
        assert_eq!(
          counts,
          Counts {
            destinations: 4,
            hosts: 0,
            missing_theme: false,
            rules: 6
          }
        );
        assert!(leaks::find(&fs::read(&path).unwrap()).is_empty());
        assert!(!rights::read(&path).unwrap().is_read_by_others);
        monitor.runtime.block_on(running.stop());
      }

      #[test]
      fn it_writes_nothing_without_a_current_setup() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open_with(&folder, &Arc::default());
        let path = folder.path().join("setup.json");
        for state in [
          WatcherState::Connecting,
          WatcherState::Stopped,
          WatcherState::NoAnswer {
            since: None,
          },
          WatcherState::MakoTooOld,
          WatcherState::CannotRead(Unusable::Damaged),
        ] {
          *lock(&monitor.watcher) = Watcher::new(None, state);
          assert!(matches!(monitor.export(&path), Err(ExportError::Watcher(_))));
          assert!(!path.exists());
        }
      }
    }
  }
}
