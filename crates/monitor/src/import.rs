//! The history decides which pair of files to keep after a stop.

use std::{
  fs,
  io::{self, ErrorKind},
  path::{Path, PathBuf},
  time::{Duration, Instant},
};

use mako_config::{
  File, Host, Keyring, SourceType,
  setup::{Export, Refusal},
};
use mako_files::{Saved, rights};
use mako_model::{fingerprint, now};
use mako_store::Store;
use mako_watcher::{Now, Replacement};
use serde::{Deserialize, Serialize};

use crate::{Counts, Error, LeftKey, Marks, Monitor, Plan, Windows, daemon, watcher};

const COPIES: [&str; 4] = ["old.toml", "new.toml", "old.json", "new.json"];
const NOTE: &str = "note.json";
const WAIT: Duration = Duration::from_secs(30);

#[derive(Deserialize, Serialize)]
struct Asked {
  copy: PathBuf,
  marks: Marks,
  // A newer plan may not make sense to this version.
  plan: serde_json::Value,
  settings: PathBuf,
  version: String,
  watcher: PathBuf,
}

impl Asked {
  fn apply(self, history: &Path, folder: &Path, keyring: &dyn Keyring, step: &mut impl FnMut()) -> Result<(), Error> {
    let mut result = Outcome {
      at: now(),
      copy: self.copy.clone(),
      ..Outcome::default()
    };
    let mut stage = "Checking the setup";
    let prepared = (|| -> Result<_, Error> {
      if self.version != mako_updater::Updater::VERSION {
        return Err(Error::Import("Another version of Mako asked for this import.".into()));
      }
      let plan: Plan =
        serde_json::from_value(self.plan.clone()).map_err(|_| Error::Import("The plan is damaged.".into()))?;
      stage = "Stopping the watcher";
      let lock = stop(&self.watcher)?;
      stage = "Opening the history";
      let store = Store::open(history)?;
      stage = "Checking the setup";
      let settings = read(&self.settings, false)?;
      let watcher = read(&self.watcher.join("watcher.json"), false)?;
      if settings.as_deref().map(fingerprint) != self.marks.settings || !self.matches(watcher.as_deref()) {
        return Err(Error::Import("The setup changed since the question.".into()));
      }
      stage = "Preparing the settings";
      let file = File::new(Some(folder.join(COPIES[1])))?;
      for name in COPIES {
        remove(&folder.join(name))?;
      }
      if let Some(bytes) = &settings {
        write(&folder.join(COPIES[0]), bytes)?;
        write(file.path(), bytes)?;
      }
      step();
      let before = file.load()?;
      let after = plan.settings(&before)?;
      let mut kept = before.clone();
      for name in &plan.hosts.go {
        kept = kept.without_host(name);
      }
      file.save(&before, &kept)?;
      if let Some((from, to)) = &plan.renamed {
        let local = after
          .hosts()
          .iter()
          .find(|host| host.name() == to && host.source() == SourceType::Local)
          .ok_or_else(|| Error::Import("The local host is missing.".into()))?;
        let renamed = kept.clone().with_changed_host(from, local.clone())?;
        file.save(&kept, &renamed)?;
        kept = renamed;
      }
      file.save(&kept, &after)?;
      let new = fs::read(file.path())?;
      write(file.path(), &new)?;
      step();
      stage = "Preparing the watcher file";
      if let Some(bytes) = &watcher {
        write(&folder.join(COPIES[2]), bytes)?;
      }
      step();
      let hosts = daemon::hosts::Keys::default().watched(&after, keyring, &store, &[])?;
      let omitted = after
        .hosts()
        .iter()
        .map(Host::id)
        .filter(|id| !hosts.iter().any(|host| host.id() == *id))
        .collect();
      let replacement = Replacement {
        destinations: plan.places.iter().map(|item| item.map(|d| d.incomplete())).collect(),
        hosts,
        omitted,
        rules: plan.watch.clone(),
      };
      let changed = replacement
        .apply(
          watcher.as_deref(),
          Now {
            steady: Duration::ZERO,
            wall: now(),
          },
        )
        .map_err(|e| Error::Import(e.to_string()))?;
      write(&folder.join(COPIES[3]), &changed)?;
      step();
      let entries = before
        .hosts()
        .iter()
        .filter(|h| h.source().uses_keyring() && plan.hosts.go.contains(h.name()))
        .map(|h| Entry {
          address: h.address().clone(),
          name: h.name().clone(),
          source: h.source(),
        })
        .collect();
      result.came = Counts {
        hosts: plan.servers.len(),
        missing_theme: false,
        destinations: plan.places.len(),
        rules: plan.watch.len(),
      };
      result.keys = plan.keys.clone();
      result.lost = plan.lost().into_iter().map(str::to_owned).collect();
      result.outside = plan.outside.clone();
      let mut themes = Vec::new();
      if let Some(chosen) = &plan.themes {
        result.themes = chosen.notes.clone();
        for (name, bytes) in &chosen.files {
          mako_config::check_name(name, []).map_err(|_| Error::Import("Invalid theme name.".into()))?;
          themes.push((name.clone(), fingerprint(bytes)));
        }
      }
      let change = Changing {
        checks: [
          self.marks.settings.clone(),
          Some(fingerprint(&new)),
          watcher.as_deref().map(fingerprint),
          Some(fingerprint(&changed)),
        ],
        entries,
        id: mako_model::ItemId::random().map_err(io::Error::other)?.to_string(),
        result: result.clone(),
        settings: self.settings.clone(),
        themes,
        watcher: self.watcher.clone(),
      };
      Ok((lock, store, plan, change, new, changed))
    })();
    let (_lock, store, plan, change, new, changed) = match prepared {
      Ok(prepared) => prepared,
      Err(error) => {
        result.failure = Some(match error {
          Error::Configuration(_) => format!("{stage}: Mako could not read or write the settings."),
          _ => format!("{stage}: {error}"),
        });
        write_note(folder, &Note::Over(result))?;
        return clean(folder, step);
      }
    };
    let note = Note::Changing(Box::new(change));
    write_note(folder, &note)?;
    step();
    let Note::Changing(mut change) = note else {
      unreachable!()
    };
    let saved = (|| -> Result<(), Error> {
      if let Some(chosen) = &plan.themes {
        let themes = File::new(Some(self.settings.clone()))?.themes();
        for (index, (name, bytes)) in chosen.files.iter().enumerate() {
          if let Err(e) = themes.create(name, bytes) {
            change.themes.truncate(index);
            return Err(Error::Import(format!("Mako could not save the theme {name}: {e}")));
          }
          step();
        }
      }
      let transaction = store.begin_import(&change.id)?;
      for name in plan.hosts.go.iter().chain(&plan.hosts.come) {
        if !plan.renamed.as_ref().is_some_and(|(from, _)| from == name) {
          transaction.forget(name)?;
        }
      }
      if let Some((from, to)) = &plan.renamed
        && from != to
      {
        transaction.rename(from, to)?;
      }
      step();
      if let Some(parent) = self.settings.parent() {
        fs::create_dir_all(parent)?;
      }
      write(&self.settings, &new)?;
      step();
      write(&self.watcher.join("watcher.json"), &changed)?;
      step();
      transaction.commit()?;
      step();
      Ok(())
    })();
    if let Err(error) = saved {
      change.result.failure = Some(format!("Saving the setup: {error}"));
    }
    change.resolve(history, folder, keyring, step)
  }

  fn matches(&self, bytes: Option<&[u8]>) -> bool {
    #[derive(Deserialize)]
    struct Header {
      #[serde(default)]
      changes: u64,
      id: mako_model::WatcherId,
    }
    match bytes {
      None => self.marks.changes == 0,
      Some(bytes) => {
        serde_json::from_slice::<Header>(bytes).is_ok_and(|h| h.id == self.marks.id && h.changes == self.marks.changes)
      }
    }
  }
}

#[derive(Deserialize, Serialize)]
struct Changing {
  checks: [Option<String>; 4],
  entries: Vec<Entry>,
  id: String,
  result: Outcome,
  settings: PathBuf,
  #[serde(default)]
  themes: Vec<(String, String)>,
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
    self.resolve(history, folder, keyring, step)
  }

  fn resolve(self, history: &Path, folder: &Path, keyring: &dyn Keyring, step: &mut impl FnMut()) -> Result<(), Error> {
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
        return Err(Error::Import(format!(
          "Mako cannot tell which setup counts: the file has changed during the import ({}). Mako changed nothing. The old and the new setup are in {}. Until you settle this by hand, no alert goes out.",
          path.display(),
          folder.display()
        )));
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
      .map_err(|e| write_error(folder, path, e))?;
      step();
    }
    if !committed && !self.themes.is_empty() {
      let themes = File::new(Some(paths[0].clone()))?.themes();
      for (name, check) in self.themes {
        if mako_config::check_name(&name, []).is_ok()
          && let Ok(bytes) = themes.source(&name)
          && fingerprint(&bytes) == check
        {
          themes
            .remove(&name, &bytes)
            .map_err(|e| problem(folder, themes.folder(), e))?;
        }
      }
    }
    let mut result = self.result;
    if committed {
      result.failure = None;
      for host in hosts {
        if keyring.delete(&host).is_err() {
          result.left.push(host.name().clone());
        }
        step();
      }
    } else if result.failure.is_none() {
      result.failure = Some("Mako stopped before it saved the history.".into());
    }
    let path = folder.join(NOTE);
    write(
      &path,
      &serde_json::to_vec(&Note::Over(result)).map_err(io::Error::other)?,
    )
    .map_err(|e| write_error(folder, &path, e))?;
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

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
  #[error("Another import is waiting for a restart.")]
  Busy,
  #[error("The setup changed. Look at the question again.")]
  Changed,
  #[error(transparent)]
  Export(#[from] crate::ExportError),
  #[error(transparent)]
  File(#[from] io::Error),
  #[error(transparent)]
  Monitor(#[from] Error),
  #[error("The watcher is newer. Update Mako first.")]
  Newer,
  #[error("The watcher cannot save its file.")]
  ReadOnly,
  #[error(transparent)]
  Refused(#[from] Refusal),
}

#[derive(Clone, Debug)]
pub struct ImportQuestion {
  export: Export,
  marks: Marks,
  pub path: PathBuf,
  plan: Plan,
}

impl ImportQuestion {
  pub const fn export(&self) -> &Export {
    &self.export
  }

  pub const fn plan(&self) -> &Plan {
    &self.plan
  }
}

impl Monitor {
  /// Save the copy before asking the next start to change either file.
  pub fn ask_import(&self, question: &ImportQuestion) -> Result<PathBuf, ImportError> {
    let marks = self.import_marks()?;
    if marks != question.marks {
      return Err(ImportError::Changed);
    }
    let mut plan = question.plan.clone();
    let current = self.plan(&question.export)?;
    if current.themes != plan.themes {
      return Err(ImportError::Changed);
    }
    plan.approvals = current.approvals;
    let watcher = self.watcher_folder.get().ok_or(ImportError::Changed)?.clone();
    let folder = self.history.with_file_name("import");
    rights::create_folder(&folder)?;
    private(&folder)?;
    if matches!(note(&folder)?, Some(Note::Asked(_) | Note::Changing(_))) {
      return Err(ImportError::Busy);
    }
    let backup = self.backup()?;
    if backup.marks != marks || self.import_marks()? != marks {
      return Err(ImportError::Changed);
    }
    let asked = Note::Asked(Asked {
      copy: backup.path.clone(),
      marks,
      plan: serde_json::to_value(plan).map_err(io::Error::other)?,
      settings: self.file.path().clone(),
      version: mako_updater::Updater::VERSION.into(),
      watcher,
    });
    if let Err(error) = write_note(&folder, &asked) {
      self.cancel_import(&backup.path)?;
      return Err(error.into());
    }
    Ok(backup.path)
  }

  pub fn cancel_import(&self, copy: &Path) -> Result<(), Error> {
    let folder = self.history.with_file_name("import");
    if let Some(Note::Asked(asked)) = note(&folder)?
      && asked.settings == *self.file.path()
      && asked.copy == copy
    {
      remove(&folder.join(NOTE))?;
    }
    Ok(())
  }

  pub fn dismiss_import(&self) -> Result<(), Error> {
    let folder = self.history.with_file_name("import");
    match note(&folder)? {
      Some(Note::Over(_)) => remove(&folder.join(NOTE))?,
      None if !folder.join(NOTE).try_exists()? => {}
      _ => return Err(Error::Import("The import note changed or cannot be read.".into())),
    }
    Ok(())
  }

  pub fn import_result(&self) -> Result<Option<Outcome>, Error> {
    match note(&self.history.with_file_name("import"))? {
      Some(Note::Over(result)) => Ok(Some(result)),
      _ => Ok(None),
    }
  }

  pub fn read_import(&self, path: &Path) -> Result<ImportQuestion, ImportError> {
    let export = Export::read(path)?;
    let marks = self.import_marks()?;
    let plan = self.plan(&export)?;
    if self.import_marks()? != marks {
      return Err(ImportError::Changed);
    }
    Ok(ImportQuestion {
      export,
      marks,
      path: path.to_owned(),
      plan,
    })
  }

  pub fn see_import(&self) -> Result<(), Error> {
    let folder = self.history.with_file_name("import");
    if let Some(Note::Over(mut result)) = note(&folder)?
      && !result.seen
    {
      result.seen = true;
      write_note(&folder, &Note::Over(result))?;
    }
    Ok(())
  }

  fn import_marks(&self) -> Result<Marks, ImportError> {
    if self.another_window()? {
      return Err(Error::AnotherWindow.into());
    }
    let watching = self.current()?;
    if *self.watcher().is_newer() {
      return Err(ImportError::Newer);
    }
    if !watching.can_write {
      return Err(ImportError::ReadOnly);
    }
    Ok(Marks::read(self.file.path(), &watching)?)
  }

  #[cfg(feature = "stand-in")]
  pub fn show_result(&self, result: Outcome) -> Result<(), Error> {
    let folder = self.history.with_file_name("import");
    rights::create_folder(&folder)?;
    write_note(&folder, &Note::Over(result))
  }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum Note {
  Asked(Asked),
  Changing(Box<Changing>),
  Over(Outcome),
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Outcome {
  pub at: i64,
  pub came: Counts,
  pub copy: PathBuf,
  pub failure: Option<String>,
  pub keys: Vec<LeftKey>,
  pub left: Vec<String>,
  pub lost: Vec<String>,
  pub outside: Vec<String>,
  pub seen: bool,
  #[serde(default)]
  pub themes: Vec<String>,
}

pub(crate) fn open(history: &Path, settings: &Path, keyring: &dyn Keyring) -> Result<Windows, Error> {
  let folder = history.with_file_name("import");
  loop {
    let shared = Windows::shared(history, WAIT)?;
    match note(&folder)? {
      Some(Note::Asked(asked)) if asked.settings == settings => {}
      Some(Note::Changing(_)) => {}
      Some(Note::Over(_)) if has_copies(&folder)? => {}
      _ => return Ok(shared),
    }
    drop(shared);
    let _alone = Windows::alone(history, WAIT)?;
    match note(&folder)? {
      Some(Note::Asked(asked)) if asked.settings == settings => asked.apply(history, &folder, keyring, &mut || {})?,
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

fn stop(folder: &Path) -> Result<fs::File, Error> {
  let start = Instant::now();
  if let Some(lock) = daemon::hold(folder, Duration::ZERO)? {
    return Ok(lock);
  }
  let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
  runtime.block_on(async {
    let _ = tokio::time::timeout(WAIT, async {
      if let Ok(talk) = daemon::way::meet(folder).await {
        watcher::stop(talk).await;
      }
    })
    .await;
  });
  daemon::hold(folder, WAIT.saturating_sub(start.elapsed()))?
    .ok_or_else(|| Error::Import("The watcher is still running.".into()))
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
  match mako_files::save(path, bytes)? {
    Saved::Kept => Ok(()),
    Saved::Loose(error) => Err(error),
  }
}

fn write_error(folder: &Path, path: &Path, error: io::Error) -> Error {
  if error.kind() == ErrorKind::StorageFull {
    Error::Import("The imported setup could not be put in place: the disk is full. Make room, then open Mako again. Until then no alert goes out.".into())
  } else {
    problem(folder, path, error)
  }
}

fn write_note(folder: &Path, note: &Note) -> Result<(), Error> {
  Ok(write(
    &folder.join(NOTE),
    &serde_json::to_vec(note).map_err(io::Error::other)?,
  )?)
}

#[cfg(test)]
mod tests {
  use std::{process::Command, sync::Arc};

  use super::*;
  use crate::monitor::tests::monitor::StandIn;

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
      open(&self.history, &self.paths[0], &*self.keyring).map(drop)
    }
  }

  mod asked {
    use mako_config::{Layout, Panel, Settings, setup::Export};
    use mako_model::{ShownSetup, WatcherId};

    use super::*;

    fn ask(before: Settings, after: Settings, with_watcher: bool) -> Lab {
      let lab = Lab::new(false, 0);
      let file = File::new(Some(lab.paths[0].clone())).unwrap();
      if before != Settings::default() {
        write(file.path(), b"# keep\nextra = 7\n").unwrap();
        file.save(&Settings::default(), &before).unwrap();
      }
      let shown = ShownSetup::default();
      let export = Export::new(&after, &shown, now()).unwrap();
      let plan = Plan::new(&file.load().unwrap(), &shown, 0, &[], &export).unwrap();
      let mut marks = Marks {
        settings: read(file.path(), false).unwrap().as_deref().map(fingerprint),
        changes: 0,
        id: WatcherId::random().unwrap(),
      };
      if with_watcher {
        let bytes = Replacement {
          hosts: vec![],
          omitted: vec![],
          rules: vec![],
          destinations: vec![],
        }
        .apply(
          None,
          Now {
            steady: Duration::ZERO,
            wall: now(),
          },
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        marks.id = serde_json::from_value(json["id"].clone()).unwrap();
        marks.changes = 1;
        write(&lab.paths[1], &bytes).unwrap();
      }
      let asked = Asked {
        copy: lab.root.path().join("copy.json"),
        marks,
        plan: serde_json::to_value(plan).unwrap(),
        settings: file.path().clone(),
        version: mako_updater::Updater::VERSION.into(),
        watcher: lab.paths[1].parent().unwrap().to_owned(),
      };
      write_note(&lab.folder, &Note::Asked(asked)).unwrap();
      lab
    }

    fn choose(lab: &Lab, missing: bool) {
      let Some(Note::Asked(mut asked)) = note(&lab.folder).unwrap() else {
        panic!()
      };
      let folder = File::new(Some(lab.paths[0].clone())).unwrap().themes();
      let mut selection = mako_config::setup::Selection {
        dark: "north".into(),
        light: "north".into(),
        colors: Default::default(),
      };
      if !missing {
        selection
          .colors
          .insert("north".into(), [("main_bg".into(), 0x112233)].into());
      }
      asked.plan["themes"] = serde_json::to_value(crate::plan::ThemePlan::new(&selection, &folder).unwrap()).unwrap();
      write_note(&lab.folder, &Note::Asked(asked)).unwrap();
    }

    fn host(name: &str, source: SourceType) -> Host {
      Host::new(
        name,
        if source == SourceType::Local {
          ""
        } else {
          "test.example"
        },
        source,
      )
      .unwrap()
    }

    mod apply {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_a_theme_beside_another_or_uses_the_same_colors() {
        for kind in ["other", "same", "gone", "missing", "blocked", "old"] {
          let lab = ask(
            Settings::default().with_theme_dark(Some("mine".into())),
            Settings::default(),
            false,
          );
          let file = File::new(Some(lab.paths[0].clone())).unwrap();
          let themes = file.themes();
          if kind == "other" {
            themes.create("NORTH", b"theme[main_bg]=#123456").unwrap();
            themes.create("North-2", b"other").unwrap();
          }
          if kind == "same" {
            themes.create("north", b"# mine\ntheme[main_bg]=#112233").unwrap();
          }
          if kind != "old" {
            choose(&lab, kind == "missing");
          }
          if kind == "blocked" {
            fs::write(themes.folder(), b"blocked").unwrap();
          }
          lab.start().unwrap();
          let after = file.load().unwrap();
          let name = match kind {
            "other" => "north-3",
            "blocked" | "old" => "mine",
            _ => "north",
          };
          assert_eq!(after.theme(true), name, "{kind}");
          if kind == "other" {
            assert_eq!(themes.read("NORTH").unwrap().color("main_bg"), Some(0x123456));
          }
          if kind == "same" {
            assert!(themes.source(name).unwrap().starts_with(b"# mine"));
          }
          if matches!(kind, "other" | "same" | "gone") {
            assert_eq!(themes.read(name).unwrap().color("main_bg"), Some(0x112233));
          }
          if kind == "missing" {
            assert!(themes.read(name).is_err());
          }
        }
      }

      #[test]
      fn it_gives_a_new_host_a_clean_table_and_marks_it_as_waiting() {
        let before = Settings::default().with_host(host("same", SourceType::Ssh)).unwrap();
        let after = Settings::default()
          .with_host(host("same", SourceType::TrueNas))
          .unwrap();
        let lab = ask(before, after, false);
        let mut old = fs::read_to_string(&lab.paths[0]).unwrap();
        old.push_str("\ncustom = 42\n");
        write(&lab.paths[0], old.as_bytes()).unwrap();
        let Some(Note::Asked(mut asked)) = note(&lab.folder).unwrap() else {
          panic!()
        };
        asked.marks.settings = Some(fingerprint(old.as_bytes()));
        write_note(&lab.folder, &Note::Asked(asked)).unwrap();
        lab.start().unwrap();
        let settings = File::new(Some(lab.paths[0].clone())).unwrap().load().unwrap();
        assert_eq!(settings.waiting().keys, [settings.hosts()[0].id()]);
        assert!(!fs::read_to_string(&lab.paths[0]).unwrap().contains("custom"));
      }

      #[test]
      fn it_keeps_only_the_history_of_the_same_computer() {
        let before = Settings::default()
          .with_host(host("tower", SourceType::Local))
          .unwrap()
          .with_host(host("laptop", SourceType::Ssh))
          .unwrap()
          .with_host(host("same", SourceType::Ssh))
          .unwrap();
        for rename in [false, true] {
          let mut after = Settings::default()
            .with_host(host("tower", SourceType::Ssh))
            .unwrap()
            .with_host(host("same", SourceType::Ssh))
            .unwrap();
          if rename {
            after = after.with_host(host("laptop", SourceType::Local)).unwrap();
          }
          let lab = ask(before.clone(), after, true);
          let store = Store::open(&lab.history).unwrap();
          for name in ["tower", "laptop", "same"] {
            store.trust(name, name).unwrap();
          }
          lab.start().unwrap();
          assert_eq!(store.certificate("tower").unwrap(), None);
          assert_eq!(store.certificate("laptop").unwrap(), rename.then(|| "tower".into()));
          assert_eq!(store.certificate("same").unwrap().as_deref(), Some("same"));
          assert!(fs::read_to_string(&lab.paths[0]).unwrap().contains("# keep\nextra = 7"));
        }
      }

      #[test]
      fn it_leaves_a_locked_entry_and_does_not_try_again() {
        let old = host("box", SourceType::TrueNas);
        let lab = ask(
          Settings::default().with_host(old.clone()).unwrap(),
          Settings::default().with_host(host("box", SourceType::Agent)).unwrap(),
          false,
        );
        lab.keyring.save(&old, "sample").unwrap();
        lab.keyring.is_locked.store(true, std::sync::atomic::Ordering::SeqCst);
        lab.start().unwrap();
        lab.keyring.is_locked.store(false, std::sync::atomic::Ordering::SeqCst);
        lab.start().unwrap();
        let Some(Note::Over(result)) = note(&lab.folder).unwrap() else {
          panic!()
        };
        assert_eq!(result.left, ["box"]);
        assert!(lab.keyring.load(&old).unwrap().is_some());
        assert!(!fs::read_to_string(&lab.paths[1]).unwrap().contains("sample"));
      }

      #[test]
      fn it_leaves_both_files_when_the_watcher_refuses_the_plan() {
        use mako_model::{Condition, Item, ItemId, Rule, RuleHosts};
        let after = Settings::default().with_host(host("new", SourceType::Ssh)).unwrap();
        let lab = ask(Settings::default(), after, true);
        let Some(Note::Asked(mut asked)) = note(&lab.folder).unwrap() else {
          panic!()
        };
        // No destination has this ID.
        let gone = vec![ItemId::random().unwrap()];
        let rule = Rule::new("Updates", Condition::Update, RuleHosts::Every, gone, None);
        asked.plan["watch"] = serde_json::to_value([Item::new(ItemId::random().unwrap(), rule)]).unwrap();
        write_note(&lab.folder, &Note::Asked(asked)).unwrap();
        let old = lab.paths.each_ref().map(|path| read(path, false).unwrap());
        assert!(old[1].is_some());
        lab.start().unwrap();
        let Some(Note::Over(result)) = note(&lab.folder).unwrap() else {
          panic!()
        };
        let failure = result.failure.unwrap();
        assert!(
          failure.starts_with("Preparing the watcher file: The rules"),
          "{failure}"
        );
        assert_eq!(lab.paths.each_ref().map(|path| read(path, false).unwrap()), old);
      }

      #[test]
      fn it_refuses_a_changed_setup_and_leaves_another_file_for_its_own_start() {
        for kind in ["version", "settings", "id", "changes"] {
          let lab = ask(Settings::default(), Settings::default(), true);
          let Some(Note::Asked(mut asked)) = note(&lab.folder).unwrap() else {
            panic!()
          };
          match kind {
            "version" => asked.version = "0.1.0".into(),
            "settings" => write(&lab.paths[0], b"# changed").unwrap(),
            "id" => asked.marks.id = WatcherId::random().unwrap(),
            _ => asked.marks.changes += 1,
          }
          write_note(&lab.folder, &Note::Asked(asked)).unwrap();
          let old = lab.paths.each_ref().map(|path| read(path, false).unwrap());
          open(&lab.history, &lab.root.path().join("other.toml"), &*lab.keyring).unwrap();
          assert!(matches!(note(&lab.folder).unwrap(), Some(Note::Asked(_))));
          lab.start().unwrap();
          let Some(Note::Over(result)) = note(&lab.folder).unwrap() else {
            panic!()
          };
          assert!(
            result
              .failure
              .unwrap()
              .contains(if kind == "version" { "version" } else { "changed" })
          );
          assert_eq!(lab.paths.each_ref().map(|path| read(path, false).unwrap()), old);
        }
      }

      #[test]
      fn it_restarts_on_either_side_of_the_commit_with_or_without_old_files() {
        const CHILD: &str = "MAKO_TEST_APPLY";
        if let Some(path) = std::env::var_os(CHILD) {
          let history = Path::new(&path);
          let folder = history.with_file_name("import");
          let Some(Note::Asked(asked)) = note(&folder).unwrap() else {
            panic!()
          };
          let mut steps = std::env::var("MAKO_TEST_STEP").unwrap().parse::<usize>().unwrap();
          let _held = Windows::alone(history, WAIT).unwrap();
          asked
            .apply(history, &folder, &StandIn::default(), &mut || {
              steps -= 1;
              if steps == 0 {
                std::process::exit(23);
              }
            })
            .unwrap();
          panic!("missed a step");
        }
        for settings in [false, true] {
          for watcher in [false, true] {
            for step in 1..=11 {
              let mut before = Settings::default();
              if settings {
                before = before.with_host(host("old", SourceType::Ssh)).unwrap();
              }
              let layout = Layout::first(&Panel::ALL, &Panel::ALL).with_height(0, Some(300.0));
              let after = Settings::default()
                .with_graph_titles(false)
                .with_host(host("new", SourceType::Ssh).with_layout(Some(layout.clone())))
                .unwrap()
                .with_overview(Layout::default().with_height(0, Some(400.0)));
              let lab = ask(before, after, watcher);
              choose(&lab, false);
              Store::open(&lab.history).unwrap().trust("new", "old").unwrap();
              let old = lab.paths.each_ref().map(|p| read(p, false).unwrap());
              let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap()])
                .env(CHILD, &lab.history)
                .env("MAKO_TEST_STEP", step.to_string())
                .output()
                .unwrap();
              assert_eq!(child.status.code(), Some(23), "{child:?}");
              let theme = lab.root.path().join("themes/north.theme");
              let edited = step == 7;
              if edited {
                assert!(theme.exists());
                fs::write(&theme, b"mine").unwrap();
              }
              lab.start().unwrap();
              let committed = !(5..10).contains(&step);
              assert_eq!(theme.exists(), committed || edited, "step {step}");
              if edited {
                assert_eq!(fs::read(&theme).unwrap(), b"mine");
              }
              assert_eq!(
                Store::open(&lab.history).unwrap().certificate("new").unwrap().is_none(),
                committed
              );
              if committed {
                for path in &lab.paths {
                  assert!(fs::read_to_string(path).unwrap().contains("new"));
                }
                let loaded = File::new(Some(lab.paths[0].clone())).unwrap().load().unwrap();
                assert!(!loaded.graph_titles());
                assert_eq!(loaded.overview().height(0), Some(400));
                assert_eq!(loaded.hosts()[0].layout(), &Some(layout));
              } else {
                assert_eq!(lab.paths.each_ref().map(|p| read(p, false).unwrap()), old);
              }
              assert!(!has_copies(&lab.folder).unwrap());
            }
          }
        }
      }

      #[cfg(unix)]
      #[test]
      fn it_rolls_back_at_once_when_the_second_write_fails() {
        let lab = ask(
          Settings::default(),
          Settings::default().with_host(host("new", SourceType::Ssh)).unwrap(),
          false,
        );
        let Some(Note::Asked(asked)) = note(&lab.folder).unwrap() else {
          panic!()
        };
        let mut step = 0;
        asked
          .apply(&lab.history, &lab.folder, &*lab.keyring, &mut || {
            step += 1;
            if step == 7 {
              fs::rename(lab.paths[1].parent().unwrap(), lab.root.path().join("away")).unwrap();
            }
          })
          .unwrap();
        let Some(Note::Over(result)) = note(&lab.folder).unwrap() else {
          panic!()
        };
        assert!(result.failure.unwrap().contains("Saving the setup"));
        lab.start().unwrap();
        assert!(!lab.paths.iter().any(|path| path.exists()));
      }

      #[test]
      fn it_stops_a_live_watcher_and_holds_its_lock_before_writing() {
        let lab = ask(Settings::default(), Settings::default(), true);
        let watcher = lab.paths[1].parent().unwrap().to_owned();
        let file = File::new(Some(lab.paths[0].clone())).unwrap();
        let history = lab.history.clone();
        let place = watcher.clone();
        let thread = std::thread::spawn(move || {
          daemon::run_with(
            file,
            &place,
            Arc::new(StandIn::default()),
            &history,
            mako_watcher::call::Caller::new(),
          )
          .unwrap()
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
          .enable_all()
          .build()
          .unwrap();
        let deadline = Instant::now() + WAIT;
        while runtime.block_on(daemon::way::meet(&watcher)).is_err() {
          assert!(Instant::now() < deadline);
          std::thread::sleep(Duration::from_millis(10));
        }
        let Some(Note::Asked(asked)) = note(&lab.folder).unwrap() else {
          panic!()
        };
        asked
          .apply(&lab.history, &lab.folder, &*lab.keyring, &mut || {
            assert!(daemon::hold(&watcher, Duration::ZERO).unwrap().is_none());
          })
          .unwrap();
        thread.join().unwrap();
        let Some(Note::Over(result)) = note(&lab.folder).unwrap() else {
          panic!()
        };
        assert_eq!(result.failure, None);
      }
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

  mod monitor {
    use super::*;
    use crate::{monitor::tests::monitor::open_with, waiting::tests::follow};

    const SAVED: &[u8] = include_bytes!("../../config/tests-data/setup-1.json");

    mod ask_import {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_checks_again_before_the_copy_and_cancels_only_its_own_restart() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("from.json");
        write(&path, SAVED).unwrap();
        let monitor = open_with(&root, &Arc::default());
        assert!(matches!(monitor.read_import(&path), Err(ImportError::Export(_))));
        let running = follow(&monitor, &root);
        let question = monitor.read_import(&path).unwrap();
        let other = Windows::shared(&monitor.history, WAIT).unwrap();
        assert!(matches!(
          monitor.ask_import(&question),
          Err(ImportError::Monitor(Error::AnotherWindow))
        ));
        drop(other);
        monitor.update_settings(|s| s.with_network_maximum(77)).unwrap();
        assert!(matches!(monitor.ask_import(&question), Err(ImportError::Changed)));
        assert!(!monitor.copies_folder().exists());
        let question = monitor.read_import(&path).unwrap();
        let copy = monitor.ask_import(&question).unwrap();
        let folder = root.path().join("import");
        monitor.cancel_import(&path).unwrap();
        assert!(matches!(note(&folder).unwrap(), Some(Note::Asked(_))));
        assert_eq!(Export::read(&copy).unwrap().options.network_maximum, Some(77));
        monitor.cancel_import(&copy).unwrap();
        assert!(note(&folder).unwrap().is_none());
        monitor.runtime.block_on(running.stop());
      }

      #[test]
      fn it_checks_each_kind_of_change_before_and_after_the_question() {
        use mako_model::{
          Condition, Destination, Edit, Instruction, ItemEdit, Outside, Rule, RuleHosts, Secret, Service,
        };
        for kind in ["rule", "destination", "outside", "settings"] {
          for after in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("from.json");
            write(&path, SAVED).unwrap();
            let monitor = open_with(&root, &Arc::default());
            let running = follow(&monitor, &root);
            let question = monitor.read_import(&path).unwrap();
            if after {
              monitor.ask_import(&question).unwrap();
            }
            let edit = match kind {
              "rule" => Some(Edit::Rule(ItemEdit::Add(Rule::new(
                "Test",
                Condition::Update,
                RuleHosts::Every,
                vec![],
                None,
              )))),
              "destination" => Some(Edit::Destination(ItemEdit::Add(Destination::new(
                "Test",
                Service::Webhook {
                  address: Some(Secret::new("https://example.org/zq-hook")),
                  header: None,
                },
              )))),
              "outside" => Some(Edit::Outside(ItemEdit::Add(Outside {
                address: Secret::new("https://example.org/zq-outside"),
              }))),
              _ => None,
            };
            if let Some(edit) = edit {
              let mut change = monitor.change_watcher(Instruction::Edit(edit));
              let news = monitor.runtime.block_on(change.next());
              assert!(matches!(news, Some(crate::ChangeNews::Saved(_))), "{kind}: {news:?}");
            } else {
              monitor.update_settings(|s| s.with_network_maximum(42)).unwrap();
            }
            if !after {
              assert!(matches!(monitor.ask_import(&question), Err(ImportError::Changed)));
            }
            monitor.runtime.block_on(running.stop());
            drop(monitor);
            let monitor = open_with(&root, &Arc::default());
            let result = monitor.import_result().unwrap();
            assert_eq!(result.is_some(), after);
            if let Some(result) = result {
              assert!(result.failure.unwrap().contains("changed"));
            }
            assert!(monitor.settings().hosts().is_empty());
          }
        }
      }

      #[test]
      fn it_imports_the_saved_format_and_then_its_own_copy() {
        const CHILD: &str = "MAKO_TEST_IMPORT";
        if let Some(path) = std::env::var_os("MAKO_TEST_WATCH_IMPORT") {
          let root = Path::new(&path);
          let file = File::new(Some(root.join("config.toml"))).unwrap();
          daemon::run_with(
            file,
            &root.join("watcher"),
            Arc::new(StandIn::default()),
            &root.join("history.db"),
            mako_watcher::call::Caller::new(),
          )
          .unwrap();
          return;
        }
        if let Some(path) = std::env::var_os(CHILD) {
          let root = Path::new(&path);
          let history = root.join("history.db");
          let file = File::new(Some(root.join("config.toml"))).unwrap();
          let _held = open(&history, file.path(), &StandIn::default()).unwrap();
          let Some(Note::Over(outcome)) = note(&root.join("import")).unwrap() else {
            panic!("no result")
          };
          assert_eq!(outcome.failure, None);
          let settings = file.load().unwrap();
          let watcher = read(&root.join("watcher/watcher.json"), true).unwrap().unwrap();
          let json: serde_json::Value = serde_json::from_slice(&watcher).unwrap();
          assert_eq!(settings.hosts()[0].name(), "box");
          assert_eq!(settings.waiting().destinations.len(), 4);
          assert_eq!(
            json["setup"]["rules"].as_array().unwrap().len(),
            Export::parse(SAVED).unwrap().rules.len()
          );
          return;
        }
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("from.json");
        write(&path, SAVED).unwrap();
        let monitor = open_with(&root, &Arc::default());
        monitor.update_settings(|s| s.with_network_maximum(77)).unwrap();
        let mut watcher = Command::new(std::env::current_exe().unwrap())
          .args(["--exact", std::thread::current().name().unwrap()])
          .env("MAKO_TEST_WATCH_IMPORT", root.path())
          .spawn()
          .unwrap();
        monitor.follow_watcher(root.path().join("watcher"), Box::new(|| Ok(())));
        let deadline = Instant::now() + WAIT;
        while monitor.current().is_err() {
          if Instant::now() > deadline {
            let _ = watcher.kill();
            panic!("watcher did not start");
          }
          std::thread::sleep(Duration::from_millis(10));
        }
        let question = monitor.read_import(&path).unwrap();
        let copy = monitor.ask_import(&question).unwrap();
        drop(monitor);
        let child = Command::new(std::env::current_exe().unwrap())
          .args(["--exact", std::thread::current().name().unwrap()])
          .env(CHILD, root.path())
          .output()
          .unwrap();
        if !child.status.success() {
          let _ = watcher.kill();
        }
        assert!(watcher.wait().unwrap().success(), "{child:?}");
        assert!(
          child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
          "{child:?}"
        );
        let monitor = open_with(&root, &Arc::default());
        assert_eq!(monitor.import_result().unwrap().unwrap().copy, copy);
        monitor.dismiss_import().unwrap();
        assert!(monitor.import_result().unwrap().is_none());
        let running = follow(&monitor, &root);
        let question = monitor.read_import(&copy).unwrap();
        monitor.ask_import(&question).unwrap();
        monitor.runtime.block_on(running.stop());
        drop(monitor);
        let monitor = open_with(&root, &Arc::default());
        assert!(monitor.settings().hosts().is_empty());
        assert_eq!(monitor.settings().network_maximum(), 77);
        assert!(monitor.settings().waiting().is_empty());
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
  mod write_error {
    use super::*;

    #[test]
    fn it_tells_what_to_do_when_the_disk_is_full() {
      let path = Path::new("import");
      let error = write_error(path, path, ErrorKind::StorageFull.into());
      assert!(error.to_string().contains("Make room"));
    }
  }
}
