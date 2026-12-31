//! The history decides which pair of files to keep after a stop.

use std::{
  fs,
  io::{self, ErrorKind},
  path::{Path, PathBuf},
  time::Duration,
};

use mako_config::{Host, Keyring, SourceType};
use mako_files::{Saved, rights};
use mako_model::fingerprint;
use mako_store::Store;
use serde::{Deserialize, Serialize};

use crate::{Error, Windows, daemon};

const COPIES: [&str; 4] = ["old.toml", "new.toml", "old.json", "new.json"];
const NOTE: &str = "note.json";
const WAIT: Duration = Duration::from_secs(30);

#[derive(Deserialize, Serialize)]
struct Changing {
  checks: [Option<String>; 4],
  entries: Vec<Entry>,
  id: String,
  result: Outcome,
  settings: PathBuf,
  watcher: PathBuf,
}

impl Changing {
  fn finish(self, history: &Path, folder: &Path, keyring: &dyn Keyring, step: &mut impl FnMut()) -> Result<(), Error> {
    if !self.settings.is_absolute() || !self.watcher.is_absolute() || self.id.is_empty() {
      return Err(problem(folder, &folder.join(NOTE), "incomplete note"));
    }
    let _lock = daemon::hold(&self.watcher, WAIT)
      .map_err(|e| problem(folder, &self.watcher, e))?
      .ok_or_else(|| problem(folder, &self.watcher, "the watcher is still running"))?;
    let committed = Store::has_import(history, &self.id).map_err(|e| problem(folder, history, e))?;
    let mut copies = Vec::new();
    for (name, check) in COPIES.iter().zip(&self.checks) {
      let path = folder.join(name);
      let bytes = read(&path, true).map_err(|e| problem(folder, &path, e))?;
      if &bytes.as_deref().map(fingerprint) != check {
        return Err(problem(folder, &path, "damaged copy"));
      }
      copies.push(bytes);
    }
    let paths = [self.settings, self.watcher.join("watcher.json")];
    let mut writes = Vec::new();
    // Check both places before writing either. A missing file can always be put back.
    for (path, pair) in paths.iter().zip(copies.as_chunks::<2>().0) {
      let current = read(path, false).map_err(|e| problem(folder, path, e))?;
      if current.is_some() && !pair.contains(&current) {
        return Err(problem(folder, path, "the file has changed"));
      }
      let wanted = &pair[usize::from(committed)];
      if &current != wanted {
        writes.push((path, wanted));
      }
    }
    let hosts = self
      .entries
      .into_iter()
      .map(|entry| Host::new(&entry.name, &entry.address, entry.source))
      .collect::<Result<Vec<_>, _>>()
      .map_err(|_| problem(folder, &folder.join(NOTE), "invalid keyring entry"))?;
    for (path, bytes) in writes {
      match bytes {
        Some(bytes) => write(path, bytes),
        None => remove(path),
      }
      .map_err(|e| problem(folder, path, e))?;
      step();
    }
    let mut result = self.result;
    if committed {
      for host in hosts {
        if keyring.delete(&host).is_err() {
          result.left.push(host.name().clone());
        }
        step();
      }
    } else {
      result.failure = Some("Mako stopped before it saved the history.".into());
    }
    let path = folder.join(NOTE);
    write(
      &path,
      &serde_json::to_vec(&Note::Over(result)).map_err(io::Error::other)?,
    )
    .map_err(|e| problem(folder, &path, e))?;
    step();
    clean(folder, step)
  }
}

#[derive(Deserialize, Serialize)]
struct Entry {
  address: String,
  name: String,
  source: SourceType,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum Note {
  Asked {
    plan: serde_json::Value,
    settings: PathBuf,
    version: String,
  },
  Changing(Changing),
  Over(Outcome),
}

#[derive(Default, Deserialize, Serialize)]
struct Outcome {
  at: i64,
  copy: PathBuf,
  failure: Option<String>,
  left: Vec<String>,
}

pub(crate) fn open(history: &Path, keyring: &dyn Keyring) -> Result<Windows, Error> {
  let folder = history.with_file_name("import");
  loop {
    let shared = Windows::shared(history, WAIT)?;
    match note(&folder)? {
      Some(Note::Changing(_)) => {}
      Some(Note::Over(_)) if has_copies(&folder)? => {}
      _ => return Ok(shared),
    }
    drop(shared);
    let _alone = Windows::alone(history, WAIT)?;
    match note(&folder)? {
      Some(Note::Changing(change)) => change.finish(history, &folder, keyring, &mut || {})?,
      Some(Note::Over(_)) => clean(&folder, &mut || {})?,
      _ => {}
    }
  }
}

pub(crate) fn watcher_may_start(history: &Path) -> Result<bool, Error> {
  Ok(!matches!(
    note(&history.with_file_name("import"))?,
    Some(Note::Changing(_))
  ))
}

fn clean(folder: &Path, step: &mut impl FnMut()) -> Result<(), Error> {
  for name in COPIES {
    let path = folder.join(name);
    remove(&path).map_err(|e| problem(folder, &path, e))?;
    step();
  }
  Ok(())
}

fn has_copies(folder: &Path) -> Result<bool, Error> {
  for name in COPIES {
    let path = folder.join(name);
    match fs::symlink_metadata(&path) {
      Ok(_) => return Ok(true),
      Err(e) if e.kind() == ErrorKind::NotFound => {}
      Err(e) => return Err(problem(folder, &path, e)),
    }
  }
  Ok(false)
}

fn note(folder: &Path) -> Result<Option<Note>, Error> {
  let path = folder.join(NOTE);
  let result = (|| -> io::Result<Option<Note>> {
    if !folder.try_exists()? {
      return Ok(None);
    }
    private(folder)?;
    match read(&path, true)? {
      Some(bytes) => serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "damaged note")),
      None => Ok(None),
    }
  })();
  match result {
    Ok(Some(note)) => Ok(Some(note)),
    _ if has_copies(folder)? => Err(problem(folder, &path, "cannot read the import note")),
    Ok(None) => Ok(None),
    Err(error) => {
      log::warn!("cannot read {}: {error}", path.display());
      Ok(None)
    }
  }
}

fn private(path: &Path) -> io::Result<()> {
  if path.is_symlink() || rights::read(path)?.is_read_by_others {
    return Err(io::Error::new(ErrorKind::PermissionDenied, "the import is not private"));
  }
  rights::check_own(path)
}

fn problem(folder: &Path, path: &Path, why: impl std::fmt::Display) -> Error {
  Error::Import(format!(
    "Mako cannot finish the import in {}. Check {}: {why}",
    folder.display(),
    path.display()
  ))
}

fn read(path: &Path, secret: bool) -> io::Result<Option<Vec<u8>>> {
  match fs::symlink_metadata(path) {
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
    Ok(meta) if meta.is_file() => {}
    Ok(_) => return Err(io::Error::new(ErrorKind::InvalidData, "expected a regular file")),
    Err(error) => return Err(error),
  }
  if secret {
    private(path)?;
  }
  fs::read(path).map(Some)
}

fn remove(path: &Path) -> io::Result<()> {
  match fs::remove_file(path) {
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
    result => result?,
  }
  #[cfg(unix)]
  mako_files::sync(&fs::File::open(path.parent().unwrap())?)?;
  Ok(())
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
  match mako_files::save(path, bytes)? {
    Saved::Kept => Ok(()),
    Saved::Loose(error) => Err(error),
  }
}

#[cfg(test)]
mod tests {
  use std::{process::Command, sync::Arc};

  use super::*;
  use crate::{Monitor, monitor::tests::monitor::StandIn};

  const DATA: [&[u8]; 4] = [b"old settings", b"new settings", b"old watcher", b"new watcher"];
  const SAMPLE: &str = include_str!("../tests-data/changing.json");

  struct Lab {
    folder: PathBuf,
    history: PathBuf,
    keyring: Arc<StandIn>,
    paths: [PathBuf; 2],
    root: tempfile::TempDir,
  }

  impl Lab {
    fn new(committed: bool, exists: u8) -> Self {
      let root = tempfile::tempdir().unwrap();
      let history = root.path().join("history.db");
      let folder = root.path().join("import");
      let watcher = root.path().join("watcher");
      rights::create_folder(&folder).unwrap();
      rights::create_folder(&watcher).unwrap();
      let paths = [root.path().join("settings.toml"), watcher.join("watcher.json")];
      let store = Store::open(&history).unwrap();
      if committed {
        store.begin_import("test").unwrap().commit().unwrap();
      }
      let Note::Changing(mut change) = serde_json::from_str(SAMPLE).unwrap() else {
        unreachable!()
      };
      change.settings = paths[0].clone();
      change.watcher = watcher;
      for (i, name) in COPIES.iter().enumerate() {
        if exists & (1 << i) != 0 {
          write(&folder.join(name), DATA[i]).unwrap();
        } else {
          change.checks[i] = None;
        }
      }
      write(
        &folder.join(NOTE),
        &serde_json::to_vec(&Note::Changing(change)).unwrap(),
      )
      .unwrap();
      Self {
        folder,
        history,
        keyring: Arc::default(),
        paths,
        root,
      }
    }

    fn start(&self) -> Result<(), Error> {
      open(&self.history, &*self.keyring).map(drop)
    }
  }

  mod changing {
    use super::*;

    mod finish {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_finishes_after_a_stop_at_each_step() {
        const CHILD: &str = "MAKO_TEST_FINISH";
        if let Some(path) = std::env::var_os(CHILD) {
          let history = Path::new(&path);
          let folder = history.with_file_name("import");
          let mut steps = std::env::var("MAKO_TEST_STEP").unwrap().parse::<usize>().unwrap();
          let _held = Windows::alone(history, WAIT).unwrap();
          let Some(Note::Changing(change)) = note(&folder).unwrap() else {
            unreachable!()
          };
          change
            .finish(history, &folder, &StandIn::default(), &mut || {
              steps -= 1;
              if steps == 0 {
                std::process::exit(23);
              }
            })
            .unwrap();
          panic!("missed a step");
        }
        for committed in [false, true] {
          for step in 1..=7 + usize::from(committed) {
            let lab = Lab::new(committed, 15);
            let child = Command::new(std::env::current_exe().unwrap())
              .args(["--exact", std::thread::current().name().unwrap()])
              .env(CHILD, &lab.history)
              .env("MAKO_TEST_STEP", step.to_string())
              .output()
              .unwrap();
            assert_eq!(child.status.code(), Some(23), "{child:?}");
            lab.start().unwrap();
            let offset = usize::from(committed);
            assert_eq!(fs::read(&lab.paths[0]).unwrap(), DATA[offset]);
            assert_eq!(fs::read(&lab.paths[1]).unwrap(), DATA[offset + 2]);
            assert!(!has_copies(&lab.folder).unwrap());
          }
        }
      }

      #[test]
      fn it_uses_only_the_history_to_choose_both_files() {
        for committed in [false, true] {
          for exists in 0..16 {
            let lab = Lab::new(committed, exists);
            let saved = fs::read(lab.folder.join(NOTE)).unwrap();
            let bytes = |i: usize| (exists & (1 << i) != 0).then_some(DATA[i]);
            for first in [None, bytes(0), bytes(1)] {
              for second in [None, bytes(2), bytes(3)] {
                for (i, name) in COPIES.iter().enumerate() {
                  if let Some(data) = bytes(i) {
                    write(&lab.folder.join(name), data).unwrap();
                  }
                }
                write(&lab.folder.join(NOTE), &saved).unwrap();
                for (path, contents) in lab.paths.iter().zip([first, second]) {
                  if let Some(data) = contents {
                    write(path, data).unwrap();
                  } else {
                    remove(path).unwrap();
                  }
                }
                lab.start().unwrap();
                let Some(Note::Over(result)) = note(&lab.folder).unwrap() else {
                  unreachable!()
                };
                assert_eq!(result.failure.is_none(), committed);
                for (index, path) in lab.paths.iter().enumerate() {
                  assert_eq!(
                    read(path, false).unwrap().as_deref(),
                    bytes(index * 2 + usize::from(committed))
                  );
                }
                assert!(!has_copies(&lab.folder).unwrap());
              }
            }
          }
        }
      }
    }
  }

  mod open {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_checks_every_copy_and_both_places_before_a_write() {
      for name in COPIES.into_iter().chain([NOTE, "watcher.json", "history.db"]) {
        let lab = Lab::new(true, 15);
        let path = match name {
          "watcher.json" => lab.paths[1].clone(),
          "history.db" => lab.history.clone(),
          _ => lab.folder.join(name),
        };
        write(&path, b"private-marker").unwrap();
        let error = lab.start().unwrap_err().to_string();
        assert!(
          error.contains(name) && error.contains("import") && !error.contains("private-marker"),
          "{error}"
        );
        assert!(!lab.paths[0].exists());
        assert_eq!(fs::read(path).unwrap(), b"private-marker");
        assert!(has_copies(&lab.folder).unwrap());
      }
    }

    #[test]
    fn it_finishes_before_reading_other_settings_and_leaves_new_keys_alone() {
      let lab = Lab::new(true, 15);
      let host = Host::new("box", "box.lan", SourceType::TrueNas).unwrap();
      lab.keyring.save(&host, "old").unwrap();
      let start = || {
        Monitor::open_with(
          Some(lab.root.path().join("other.toml")),
          Some(lab.history.clone()),
          lab.keyring.clone(),
        )
        .unwrap()
      };
      drop(start());
      assert!(lab.keyring.load(&host).unwrap().is_none());
      lab.keyring.save(&host, "new").unwrap();
      drop(start());
      assert_eq!(lab.keyring.load(&host).unwrap().unwrap().as_str(), "new");
    }

    #[test]
    fn it_ignores_a_bad_note_only_when_no_copies_remain() {
      let lab = Lab::new(false, 0);
      write(&lab.folder.join(NOTE), b"{").unwrap();
      lab.start().unwrap();
      write(&lab.folder.join(COPIES[1]), b"copy").unwrap();
      assert!(lab.start().is_err());
      assert!(watcher_may_start(&lab.history).is_err());
    }

    #[test]
    fn it_leaves_a_missing_history_missing_also_for_the_watcher() {
      let lab = Lab::new(false, 15);
      fs::remove_file(&lab.history).unwrap();
      assert!(lab.start().is_err());
      let file = mako_config::File::new(Some(lab.paths[0].clone())).unwrap();
      daemon::run_with(
        file,
        lab.paths[1].parent().unwrap(),
        lab.keyring.clone(),
        &lab.history,
        mako_watcher::call::Caller::new(),
      )
      .unwrap();
      assert!(!lab.history.exists());
      assert!(!lab.paths[1].exists());
    }

    #[test]
    fn it_refuses_a_copy_that_others_can_read() {
      let lab = Lab::new(true, 15);
      let path = lab.folder.join(COPIES[3]);
      rights::share(&path, "r");
      assert!(lab.start().is_err());
      assert!(!lab.paths[0].exists());
    }

    #[test]
    fn it_tries_again_when_the_folder_can_take_the_file() {
      let lab = Lab::new(true, 15);
      let path = lab.folder.join(NOTE);
      let Some(Note::Changing(mut change)) = note(&lab.folder).unwrap() else {
        unreachable!()
      };
      let parent = lab.root.path().join("gone");
      change.settings = parent.join("settings.toml");
      write(&path, &serde_json::to_vec(&Note::Changing(change)).unwrap()).unwrap();
      let error = lab.start().unwrap_err().to_string();
      assert!(error.contains("settings.toml"), "{error}");
      assert!(has_copies(&lab.folder).unwrap());
      fs::create_dir(&parent).unwrap();
      lab.start().unwrap();
      assert_eq!(fs::read(parent.join("settings.toml")).unwrap(), DATA[1]);
    }
  }
}
