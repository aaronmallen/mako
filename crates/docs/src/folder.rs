use std::{
  collections::{BTreeMap, BTreeSet},
  fs,
  hash::{DefaultHasher, Hash, Hasher},
  io::{BufReader, ErrorKind},
  path::{Path, PathBuf},
  sync::Arc,
  time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use jiff::Timestamp;
use mako_model::{Entry, Inventory};

use crate::{
  Answer, Change, Noted, Notes, Page, Problem, Record, Saved,
  bounds::Bounds,
  facts::{self, Facts},
  file::{self, Lock},
  log::{self, Id, Log},
  name::{LAB, folder_name, is_same, plain_name},
  notes, page,
  record::Retired,
};

/// The files that make a folder the docs of a host.
const FILES: [&str; 3] = [facts::NAME, log::NAME, notes::NAME];
/// How long a log counts as the same because its size and its time are. An edit can keep both.
const FRESH: Duration = Duration::from_secs(30);

/// The folder that the user picked.
#[derive(Clone, Debug)]
pub struct Folder {
  /// Where links may lead outside.
  approved: Vec<PathBuf>,
  /// The folders at the top as they were a moment ago, for one round of reads.
  known: Option<Arc<[String]>>,
  root: PathBuf,
}

impl Folder {
  /// Finds the folder. Mako never makes it, since a drive that is unplugged looks the same.
  pub fn open(root: &Path) -> Result<Self, Problem> {
    if !root.is_absolute() || !fs::metadata(root).is_ok_and(|data| data.is_dir()) {
      return Err(Problem::Gone);
    }
    Ok(Self {
      approved: Vec::new(),
      known: None,
      root: root.into(),
    })
  }

  /// Puts the words of a person in the log of the lab, unless somebody changed the same words meanwhile. The first ones
  /// make the file.
  pub fn change_lab(&self, change: &Change) -> Result<Noted, Problem> {
    self.clear_lab()?;
    self.change_in(&self.root, LAB, "the lab", change).map_err(of_lab)
  }

  /// Puts the words of a person in the log of a host, unless somebody changed the same words meanwhile.
  pub fn change_log(&self, record: &Record, change: &Change) -> Result<Noted, Problem> {
    self.change_in(&self.path(record), log::NAME, &record.name, change)
  }

  /// Refuses to write among files that a newer Mako wrote.
  pub fn check(&self, record: &Record) -> Result<(), Problem> {
    let folder = self.path(record);
    let open = |name| Ok(BufReader::new(fs::File::open(folder.join(name))?));
    let facts = open(facts::NAME).and_then(facts::check);
    let log = open(log::NAME).and_then(log::check);
    if [facts, log].contains(&Err(Problem::Newer)) {
      return Err(Problem::Newer);
    }
    Ok(())
  }

  /// Tells of a folder in the way of the lab's file. One with an ID is of a host, and `clear_lab` moves it before a
  /// write.
  pub fn check_lab(&self) -> Result<(), Problem> {
    if self.root.join(LAB).is_dir() && self.id(LAB)?.is_none() {
      return Err(Problem::InTheWay(LAB.into()));
    }
    Ok(())
  }

  /// Gives the lab's file its name back from the folder of a host, which an older Mako can have put there. Every Mako
  /// finds that folder again by its ID. A folder with no ID stays, since Mako did not make it.
  pub fn clear_lab(&self) -> Result<(), Problem> {
    let folders = self.folders()?.into_iter();
    for name in folders.filter(|folder| is_same(folder, LAB)) {
      if self.id(&name)?.is_none() {
        continue;
      }
      let path = self.root.join(&name);
      let moved = self.lock(&path).and_then(|mut lock| {
        let new = self.free(&folder_name(&name))?;
        lock.move_to(&self.root.join(new))
      });
      // Another Mako may have moved it meanwhile.
      if path.is_dir() {
        moved?;
      }
    }
    if self.root.join(LAB).is_dir() {
      return Err(Problem::InTheWay(LAB.into()));
    }
    Ok(())
  }

  /// The names of second copies that a sync tool made when two computers changed one file. Mako leaves them alone.
  pub fn copies(&self, record: &Record) -> Vec<String> {
    copies_in(&self.path(record), &[log::NAME, notes::NAME])
  }

  /// Finds the docs of a host, and first does what waits for them: a new name, or an end. `others` gives the folders of
  /// the other hosts of this Mako, and is asked only when this host has no folder yet. Without docs, `makes` tells
  /// whether to make a folder.
  pub fn find(
    &self,
    record: &mut Record,
    host: &str,
    others: impl FnOnce() -> Result<BTreeSet<String>, Problem>,
    makes: bool,
  ) -> Result<Spot, Problem> {
    // In another root, a folder of the same name can be of another host.
    let is_same_root = record.root == self.root;
    while let Some(retired) = record.retired.last() {
      self.retire(retired, is_same_root)?;
      record.retired.pop();
    }
    if !is_same_root {
      let found = match &record.folder {
        Some(folder) => self.locate(folder, &record.id, false)?,
        None => None,
      };
      // Not before the search, since the name of a folder counts once this is the root.
      record.root.clone_from(&self.root);
      if found.is_none() {
        record.answer = None;
        record.folder = None;
        record.written.clear();
      }
    }
    if let Some(folder) = &record.folder {
      if let Some(found) = self.locate(folder, &record.id, is_same_root)? {
        record.folder = Some(found);
        self.follow_name(record, host)?;
        return Ok(Spot::Ready(self.path(record)));
      }
      record.folder = None;
      record.written.clear();
    }
    let name = folder_name(host);
    let others = others()?;
    let is_free = |folder: &String| !others.iter().any(|other| is_same(other, folder));
    let existing = self.of_name(host)?.into_iter().find(is_free);
    let folder = match existing {
      Some(existing) if self.has_docs(&existing) => {
        let id = self.id(&existing)?;
        let is_known = id.as_ref().is_some_and(|id| *id == record.id);
        match record.answer {
          Some(Answer::KeepApart) if !is_known => makes.then(|| self.free(&name)).transpose()?,
          None if !is_known => return Ok(Spot::Question(existing)),
          _ => {
            record.id = id.unwrap_or_default();
            Some(existing)
          }
        }
      }
      Some(existing) => makes.then_some(existing),
      None => makes.then(|| self.free(&name)).transpose()?,
    };
    let Some(folder) = folder else {
      return Ok(Spot::Nothing);
    };
    match fs::create_dir(self.root.join(&folder)) {
      Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error.into()),
      _ => {}
    }
    if record.id.is_empty() {
      record.id = mako_model::random_digits()?;
    }
    record.answer = None;
    record.folder = Some(folder);
    host.clone_into(&mut record.name);
    record.written.clear();
    Ok(Spot::Ready(self.path(record)))
  }

  /// The names of second copies of the lab's log, as `copies` gives those of a host.
  pub fn lab_copies(&self) -> Vec<String> {
    copies_in(&self.root, &[LAB])
  }

  /// Reads the log of the lab, as `log` does that of a host. It is empty while a folder has its name.
  pub fn lab_log(&self, seen: Option<Stamp>) -> Result<Option<(Stamp, Page)>, Problem> {
    if self.root.join(LAB).is_dir() {
      return Ok((seen != Some(Stamp::default())).then(Default::default));
    }
    read_log(&self.root, LAB, "", seen, Instant::now()).map_err(of_lab)
  }

  /// Lists the folder now, so that the reads of one round do not each do it.
  pub fn listed(self) -> Result<Self, Problem> {
    Ok(Self {
      known: Some(self.folders()?.into()),
      ..self
    })
  }

  /// Reads the log of a host, unless it looks as it was at `seen` and that is not long ago.
  pub fn log(&self, record: &Record, seen: Option<Stamp>) -> Result<Option<(Stamp, Page)>, Problem> {
    self.log_at(record, seen, Instant::now())
  }

  /// The number of the newest entry of each series that the log of a host has had.
  pub fn logged(&self, record: &Record) -> Result<BTreeMap<String, u64>, Problem> {
    let text = file::read(&self.path(record), log::NAME)?;
    text.map_or_else(|| Ok(BTreeMap::new()), |text| Ok(Log::parse(&text)?.has()))
  }

  /// The folder of a host that has one.
  pub fn path(&self, record: &Record) -> PathBuf {
    self.root.join(record.folder.as_deref().unwrap_or_default())
  }

  /// Saves the notes of a host, unless they changed since `before`.
  pub fn save_notes(&self, record: &Record, before: &Notes, text: &str) -> Result<Saved, Problem> {
    notes::save(&self.lock(&self.path(record))?, before, text)
  }

  /// Keeps a text of a host that the user did not choose in a file beside `source`, and returns the name of that file.
  pub fn set_aside(&self, record: &Record, source: &str, text: &str, at: i64) -> Result<String, Problem> {
    notes::set_aside(&self.lock(&self.path(record))?, source, text, at)
  }

  /// Keeps a text for the lab's log that the user did not choose in a file beside it, and returns the name of that file.
  pub fn set_lab_aside(&self, text: &str, at: i64) -> Result<String, Problem> {
    notes::set_aside(&self.lock(&self.root)?, LAB, text, at)
  }

  /// Takes the list of another one, if that is of the same folder.
  pub fn sharing(mut self, listed: &Self) -> Self {
    if self.root == listed.root {
      self.known.clone_from(&listed.known);
    }
    self
  }

  /// Removes what a Mako that stopped in the middle left behind. It follows no link out of the root.
  pub fn sweep(&self) -> Result<(), Problem> {
    file::sweep(self.bounds(), &self.root)?;
    for folder in self.folders()? {
      let folder = self.root.join(folder);
      if !folder.is_symlink() {
        file::sweep(self.bounds(), &folder)?;
      }
    }
    Ok(())
  }

  /// Lets links lead to these files and folders outside. Mako writes to no other place there.
  pub fn with_links(mut self, approved: &[PathBuf]) -> Self {
    self.approved = approved.to_vec();
    self
  }

  /// Writes each part of the facts that is new to this Mako, and each that is missing. `at` is the time of the look,
  /// and `is_new` tells that it just came. An older one gives way to a file that is newer.
  pub fn write_facts(
    &self,
    record: &mut Record,
    inventory: Option<&Inventory>,
    at: i64,
    is_new: bool,
  ) -> Result<(), Problem> {
    let folder = self.path(record);
    let parts = facts::parts(inventory);
    // The new text, if there is one, and the parts that are then written.
    let make = |old: Option<&str>| {
      let modified = fs::metadata(folder.join(facts::NAME)).and_then(|data| data.modified());
      let modified = modified.map_or(0, |time| {
        time
          .duration_since(UNIX_EPOCH)
          .map_or(0, |time| time.as_millis() as i64)
      });
      let is_newest = is_new || at >= modified;
      let mut is_changed = old.is_none();
      let mut facts = match old {
        Some(text) => Facts::parse(text)?,
        None => Facts {
          id: record.id.clone(),
          parts: Vec::new(),
          title: record.name.clone(),
        },
      };
      if record.renamed.contains(facts::NAME) && facts.title != record.name {
        facts.title.clone_from(&record.name);
        is_changed = true;
      }
      let mut written = record.written.clone();
      for (name, text) in &parts {
        let sum = text.as_ref().map(|text| facts::sum(text));
        let is_known = sum.as_ref() == record.written.get(*name);
        if facts.part(name).is_none() {
          is_changed |= facts.set_part(name, text.clone().unwrap_or_else(facts::unread));
        } else if let Some(text) = text
          && !is_known
          && is_newest
        {
          is_changed |= facts.set_part(name, text.clone());
        } else {
          continue;
        }
        written.extend(sum.map(|sum| ((*name).to_owned(), sum)));
      }
      Ok((is_changed.then(|| facts.text()), written))
    };
    let (new, mut written) = make(file::read(&folder, facts::NAME)?.as_deref())?;
    if new.is_some() {
      // Another Mako may write it at this moment, so look at the file again.
      written = self.lock(&folder)?.edit(facts::NAME, make)?;
    }
    record.renamed.remove(facts::NAME);
    record.written = written;
    Ok(())
  }

  /// Adds entries to the log of a host. It passes over those that the log has had. Without an entry or a new name for the
  /// log, it does not read the file.
  pub fn write_log(&self, record: &mut Record, entries: &[Entry]) -> Result<(), Problem> {
    self.add_to_log(record, entries, None)
  }

  /// Adds what the log of a host lacks of the whole log of its agent, whose newest entry is this. A later entry of that
  /// series is false. It stays, with what people wrote on it, under a name that counts for nothing. So does one that has
  /// the number of another entry.
  pub fn write_whole_log(&self, record: &mut Record, entries: &[Entry], newest: Id) -> Result<(), Problem> {
    self.add_to_log(record, entries, Some(newest))
  }

  fn add_to_log(&self, record: &mut Record, entries: &[Entry], newest: Option<Id>) -> Result<(), Problem> {
    if entries.is_empty() && newest.is_none() && !record.renamed.contains(log::NAME) {
      return Ok(());
    }
    let folder = self.path(record);
    // The new text, if there is one.
    let make = |old: Option<&str>| {
      if old.is_none() && entries.is_empty() {
        return Ok((None, ()));
      }
      let text = old.map_or_else(|| log::empty(&record.name), Into::into);
      let mut text = log::added(&text, entries, newest)?;
      if record.renamed.contains(log::NAME) {
        text = log::renamed(&text, &record.name);
      }
      Ok((Some(text).filter(|text| old != Some(text)), ()))
    };
    if make(file::read(&folder, log::NAME)?.as_deref())?.0.is_some() {
      // Another Mako may write it at this moment, so look at the file again.
      self.lock(&folder)?.edit(log::NAME, make)?;
    }
    record.renamed.remove(log::NAME);
    Ok(())
  }

  fn bounds(&self) -> Bounds {
    Bounds {
      approved: self.approved.clone(),
      root: self.root.clone(),
    }
  }

  /// Puts the words of a person in this log. `title` is what a new one is about.
  fn change_in(&self, folder: &Path, name: &str, title: &str, change: &Change) -> Result<Noted, Problem> {
    self.lock(folder)?.edit(name, |old| {
      let text = old.map_or_else(|| log::empty(title), Into::into);
      let (new, noted) = page::change(&text, change)?;
      Ok(((new != text).then_some(new), noted))
    })
  }

  /// The names of all that is at the top of the folder.
  fn entries(&self) -> Result<Vec<String>, Problem> {
    #[cfg(any(test, feature = "stand-in"))]
    crate::tally::add(|tally| tally.lists += 1);
    let mut names = Vec::new();
    for entry in fs::read_dir(&self.root)? {
      names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    Ok(names)
  }

  /// The folder with this name, or with one that macOS and Windows take for the same.
  fn existing(&self, name: &str) -> Result<Option<String>, Problem> {
    let folders = match &self.known {
      Some(known) => Arc::clone(known),
      None => self.folders()?.into(),
    };
    let exact = folders.iter().find(|folder| *folder == name);
    let found = exact.or_else(|| folders.iter().find(|folder| is_same(folder, name)));
    Ok(found.cloned())
  }

  /// The names of the folders at the top. This always looks anew.
  fn folders(&self) -> Result<Vec<String>, Problem> {
    #[cfg(any(test, feature = "stand-in"))]
    crate::tally::add(|tally| tally.lists += 1);
    let mut folders = Vec::new();
    for entry in fs::read_dir(&self.root)? {
      let entry = entry?;
      let kind = entry.file_type()?;
      // A link to nothing is no folder.
      let is_folder = kind.is_dir() || (kind.is_symlink() && entry.path().is_dir());
      if is_folder && let Ok(name) = entry.file_name().into_string() {
        folders.push(name);
      }
    }
    folders.sort();
    Ok(folders)
  }

  /// Gives the folder the name that its host has now.
  fn follow_name(&self, record: &mut Record, host: &str) -> Result<(), Problem> {
    if record.name == host {
      return Ok(());
    }
    let (Some(old), name) = (&record.folder, folder_name(host)) else {
      return Ok(());
    };
    if *old != name {
      // A file counts too, since some systems would put the folder in its place.
      let is_free = !self
        .entries()?
        .iter()
        .any(|entry| entry != old && is_same(entry, &name));
      let new = if is_free { name } else { self.free(&name)? };
      self.lock(&self.root.join(old))?.move_to(&self.root.join(&new))?;
      record.folder = Some(new);
    }
    record.renamed = [facts::NAME, log::NAME].map(Into::into).into();
    host.clone_into(&mut record.name);
    Ok(())
  }

  /// The first name with a number that nothing has.
  fn free(&self, name: &str) -> Result<String, Problem> {
    let taken = self.entries()?;
    // The name that keeps off the lab's file has a number already.
    let stem = name.strip_suffix(" (2)").filter(|stem| is_same(stem, LAB));
    let (stem, first) = stem.map_or((name, 2), |stem| (stem, 3));
    let names = std::iter::once(name.to_owned()).chain((first..).map(|number| format!("{stem} ({number})")));
    let is_free = |name: &String| !taken.iter().any(|taken| is_same(taken, name));
    Ok(names.into_iter().find(is_free).unwrap_or_default())
  }

  fn has_docs(&self, folder: &str) -> bool {
    FILES.iter().any(|file| self.root.join(folder).join(file).exists())
  }

  /// The ID of the docs in this folder, if it has one that Mako can read.
  fn id(&self, folder: &str) -> Result<Option<String>, Problem> {
    #[cfg(any(test, feature = "stand-in"))]
    crate::tally::add(|tally| tally.ids += 1);
    match fs::File::open(self.root.join(folder).join(facts::NAME)) {
      Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
      file => facts::id(BufReader::new(file?)),
    }
  }

  /// Finds the docs with this ID: in the folder where they were, or in the one that somebody renamed it to. `by_name`
  /// tells whether the folder where they were also counts when it has no ID.
  fn locate(&self, folder: &str, id: &str, by_name: bool) -> Result<Option<String>, Problem> {
    let known = self.existing(folder)?;
    if let Some(known) = known
      && self.id(&known)?.map_or(by_name, |other| other == id)
    {
      return Ok(Some(known));
    }
    // One folder that cannot be read may be the one, so nobody knows without it that there is none.
    let mut problem = None;
    for folder in self.folders()? {
      match self.id(&folder) {
        Ok(Some(other)) if other == id => return Ok(Some(folder)),
        // The top of a drive can have folders of the system, which nobody may enter.
        Ok(_) | Err(Problem::ReadOnly) => {}
        Err(unread) => problem = Some(unread),
      }
    }
    problem.map_or(Ok(None), Err)
  }

  fn lock(&self, folder: &Path) -> Result<Lock, Problem> {
    Lock::take(self.bounds(), folder)
  }

  /// The same as `log`, at this time.
  fn log_at(&self, record: &Record, seen: Option<Stamp>, now: Instant) -> Result<Option<(Stamp, Page)>, Problem> {
    read_log(&self.path(record), log::NAME, &record.id, seen, now)
  }

  /// The folders here that can be of a host with this name, those with docs first. One can be of an older Mako that did
  /// not keep off the lab's file.
  fn of_name(&self, host: &str) -> Result<Vec<String>, Problem> {
    let old = match Some(plain_name(host)).filter(|name| is_same(name, LAB)) {
      Some(name) => self.existing(&name)?.filter(|name| self.has_docs(name)),
      None => None,
    };
    let mut found: Vec<String> = self.existing(&folder_name(host))?.into_iter().chain(old).collect();
    found.sort_by_key(|name| !self.has_docs(name));
    Ok(found)
  }

  /// Names a folder after the day on which its host turned into another computer.
  fn retire(&self, retired: &Retired, by_name: bool) -> Result<(), Problem> {
    let Some(folder) = self.locate(&retired.folder, &retired.id, by_name)? else {
      return Ok(());
    };
    let day = Timestamp::from_millisecond(retired.at).unwrap_or_default();
    let name = format!("{} (until {})", plain_name(&retired.name), day.strftime("%-d %b %Y"));
    let name = self.free(&name)?;
    self.lock(&self.root.join(folder))?.move_to(&self.root.join(name))
  }
}

/// What is in a folder that the user may pick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Holds {
  /// Docs for this many of the hosts.
  Docs(usize),
  /// A lab log and docs for this many hosts.
  Lab(usize),
  Nothing,
  Other,
}

/// Where the docs of a host are.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Spot {
  /// There are none, and nothing asks for any yet.
  Nothing,
  /// A folder with this name has docs that this Mako did not put there, and the user has to say what to do.
  Question(String),
  Ready(PathBuf),
}

/// How a file was when Mako read it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Stamp {
  /// Which file it was, by its folder and the ID of the docs. Two hosts can swap their names.
  place: u64,
  read: Option<Instant>,
  /// Its size and the time of its last change.
  state: (u64, Option<SystemTime>),
}

/// Why the user cannot pick a folder.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Unfit {
  #[error("That is a file, not a folder.")]
  File,
  #[error("That folder does not exist. Make it first, then try again.")]
  Missing,
  #[error("Mako may not read that folder.")]
  NoAccess,
}

/// Looks what a folder holds, before the user picks it.
pub fn look_into(root: &Path, hosts: &[&str]) -> Result<Holds, Unfit> {
  let data = fs::metadata(root).map_err(|error| match error.kind() {
    ErrorKind::PermissionDenied => Unfit::NoAccess,
    _ => Unfit::Missing,
  })?;
  if !data.is_dir() {
    return Err(Unfit::File);
  }
  if !root.is_absolute() {
    return Err(Unfit::Missing);
  }
  let mut entries = fs::read_dir(root).map_err(|_| Unfit::NoAccess)?;
  if entries.next().is_none() {
    return Ok(Holds::Nothing);
  }
  let folder = Folder {
    approved: Vec::new(),
    known: None,
    root: root.into(),
  };
  let folder = folder.listed().map_err(|_| Unfit::NoAccess)?;
  let mut count = 0;
  for host in hosts {
    let found = folder.of_name(host).map_err(|_| Unfit::NoAccess)?;
    count += usize::from(found.iter().any(|found| folder.has_docs(found)));
  }
  Ok(match count {
    hosts if root.join(LAB).is_file() => Holds::Lab(hosts),
    0 => Holds::Other,
    hosts => Holds::Docs(hosts),
  })
}

/// The second copies here of the files with these names.
fn copies_in(folder: &Path, files: &[&str]) -> Vec<String> {
  let entries = fs::read_dir(folder).into_iter().flatten().flatten();
  let mut copies: Vec<String> = entries
    .filter_map(|entry| entry.file_name().into_string().ok())
    .filter(|name| files.iter().any(|file| is_copy(name, file)) && !folder.join(name).is_dir())
    .collect();
  copies.sort();
  copies
}

/// Whether a name is what Syncthing, Dropbox, Nextcloud, iCloud and others give a second copy of this file.
fn is_copy(name: &str, file: &str) -> bool {
  let name = name.to_lowercase();
  let Some(stem) = name.strip_suffix(".md") else {
    return false;
  };
  let Some(rest) = stem.strip_prefix(file.trim_end_matches(".md")) else {
    return false;
  };
  let is_number = |text: &str| !text.is_empty() && text.chars().all(|character| character.is_ascii_digit());
  let in_brackets = rest.strip_prefix(" (").and_then(|rest| rest.strip_suffix(')'));
  rest.starts_with(".sync-conflict-")
    || rest.strip_prefix(' ').is_some_and(is_number)
    || in_brackets.is_some_and(|words| is_number(words) || words.contains("conflict"))
}

/// The problem with the name of the lab's file, since a log does not know its own.
fn of_lab(problem: Problem) -> Problem {
  match problem {
    Problem::Broken(_) => Problem::Broken(LAB.into()),
    problem => problem,
  }
}

/// Reads this log, unless it looks as it was at `seen` and that is not long before `now`. `id` is that of its docs.
fn read_log(
  folder: &Path,
  name: &str,
  id: &str,
  seen: Option<Stamp>,
  now: Instant,
) -> Result<Option<(Stamp, Page)>, Problem> {
  // Before the read, so that a change during it counts as new the next time.
  let state = match fs::metadata(folder.join(name)) {
    // Without its folder, nobody knows what the log holds.
    Err(error) if error.kind() == ErrorKind::NotFound && folder.is_dir() => (0, None),
    data => {
      let data = data?;
      (data.len(), data.modified().ok())
    }
  };
  let mut hasher = DefaultHasher::new();
  (folder, id).hash(&mut hasher);
  let stamp = Stamp {
    place: hasher.finish(),
    read: Some(now),
    state,
  };
  let seen = seen
    .filter(|seen| (seen.place, seen.state) == (stamp.place, state))
    .and_then(|seen| seen.read);
  if seen.is_some_and(|read| now.duration_since(read) < FRESH) {
    return Ok(None);
  }
  let text = file::read(folder, name)?;
  let page = text.map_or_else(|| Ok(Page::default()), |text| Page::parse(&text))?;
  Ok(Some((stamp, page)))
}

#[cfg(test)]
mod tests {
  use mako_model::{Facts as Hardware, Part};

  use super::*;
  use crate::{facts::tests::sample, file::tests::save_meanwhile};

  /// One Mako with some hosts and the folder that it shares.
  struct Mako<'a> {
    folder: &'a Path,
    records: Vec<(String, Record)>,
  }

  impl<'a> Mako<'a> {
    fn new(folder: &'a Path) -> Self {
      Self {
        folder,
        records: Vec::new(),
      }
    }

    /// Uses the docs that another Mako wrote for this host.
    fn join(&mut self, host: &str, kernel: &str, at: i64) {
      assert!(matches!(self.sync(host, kernel, at, true), Ok(Spot::Question(_))));
      self.record(host).answer(Answer::Use);
      assert!(matches!(self.sync(host, kernel, at, true), Ok(Spot::Ready(_))));
    }

    fn record(&mut self, host: &str) -> &mut Record {
      if !self.records.iter().any(|(name, _)| name == host) {
        self.records.push((host.into(), Record::default()));
      }
      let mut records = self.records.iter_mut();
      &mut records.find(|(name, _)| name == host).unwrap().1
    }

    fn rename(&mut self, from: &str, to: &str) {
      self.record(from);
      let mut records = self.records.iter_mut();
      records.find(|(name, _)| name == from).unwrap().0 = to.into();
    }

    /// Writes the docs after a look at a host with this kernel, and returns the name of its folder.
    fn sync(&mut self, host: &str, kernel: &str, at: i64, is_new: bool) -> Result<Spot, Problem> {
      self.record(host);
      let others = self.records.iter().filter(|(name, _)| name != host);
      let others: BTreeSet<String> = others.filter_map(|(_, record)| record.folder().clone()).collect();
      let folder = Folder::open(self.folder)?;
      let record = self.record(host);
      let spot = folder.find(record, host, || Ok(others), true)?;
      if matches!(spot, Spot::Ready(_)) {
        folder.write_facts(record, Some(&with_kernel(kernel)), at, is_new)?;
      }
      Ok(match spot {
        Spot::Ready(path) => Spot::Ready(path.strip_prefix(self.folder).unwrap().into()),
        spot => spot,
      })
    }
  }

  fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
      .unwrap()
      .map(|entry| entry.unwrap().file_name().into_string().unwrap())
      .collect();
    names.sort();
    names
  }

  fn read(folder: &Path, host: &str) -> String {
    fs::read_to_string(folder.join(host).join("facts.md")).unwrap()
  }

  fn ready(name: &str) -> Result<Spot, Problem> {
    Ok(Spot::Ready(name.into()))
  }

  /// Gives a file an age, as if nobody wrote it since.
  fn set_time(folder: &Path, host: &str, at: i64) {
    let file = fs::OpenOptions::new()
      .write(true)
      .open(folder.join(host).join("facts.md"))
      .unwrap();
    let time = UNIX_EPOCH + std::time::Duration::from_millis(at as u64);
    file.set_modified(time).unwrap();
  }

  fn with_kernel(kernel: &str) -> Inventory {
    let host = sample();
    let facts: Hardware = host.facts().clone().with_kernel(Part::Read(kernel.into()));
    host.with_facts(facts)
  }

  mod folder {
    use super::*;

    mod change_lab {
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{Place, Theirs};

      const START: &str = "# Change log of the lab\n\n<!-- mako log 1 -->\n\nAll times are in UTC.\n";

      fn change(from: &str, to: &str, id: &str, before: Option<&str>, text: Option<&str>) -> Change {
        Change {
          before: before.map(Into::into),
          place: Place::Yours {
            day: to.parse().unwrap(),
            from: from.parse().ok(),
            id: id.into(),
          },
          text: text.map(Into::into),
        }
      }

      fn done(noted: Result<Noted, Problem>) -> String {
        match noted {
          Ok(Noted::Done(id)) => id,
          other => panic!("{other:?}"),
        }
      }

      fn new(text: &str) -> Change {
        change("", "2026-12-27", "", None, Some(text))
      }

      #[test]
      fn it_gives_the_same_text_as_in_the_log_of_a_host() {
        let start = format!(
          "{START}\nBought it used\n\n## 2026-12-27\n\n### You wrote\n\nBy hand\n\nTyped  \n\n## 2026-12-20\n\n* More\n"
        );
        for start in [start.clone(), start.replace('\n', "\r\n")] {
          let shared = tempfile::tempdir().unwrap();
          let mut mako = Mako::new(shared.path());
          mako.sync("pi", "6.1", 1, true).unwrap();
          let record = mako.record("pi").clone();
          let folder = Folder::open(shared.path()).unwrap();
          let files = ["lab-log.md", "pi/log.md"].map(|name| shared.path().join(name));
          for file in &files {
            fs::write(file, &start).unwrap();
          }
          // What each file holds, with one name for the entry that each gave its own.
          let same = |ids: &[String; 2]| {
            let texts = [0, 1].map(|at| fs::read_to_string(&files[at]).unwrap().replace(&ids[at], "you-1"));
            assert_eq!(texts[0], texts[1]);
            texts[0].clone()
          };
          let both = |ids: &[String; 2], from: &str, to: &str, before: Option<&str>, text: Option<&str>| {
            let [lab, host] = ids.each_ref().map(|id| change(from, to, id, before, text));
            [done(folder.change_lab(&lab)), done(folder.change_log(&record, &host))]
          };
          let (day, other) = ("2026-12-27", "2026-12-24");
          let none = [String::new(), String::new()];
          let ids = both(&none, "", day, None, Some("Switch\n\n# new"));
          let added = same(&ids);
          both(&ids, day, day, Some("Switch\n\n# new"), Some("Rack"));
          assert_ne!(same(&ids), added);
          both(&ids, day, other, Some("Rack"), Some("Rack"));
          let moved = same(&ids);
          assert!(moved.contains("## 2026-12-24"), "{moved}");
          both(&ids, other, other, Some("Rack"), None);
          assert_eq!(fs::read_to_string(&files[0]).unwrap(), start);
          both(&ids, other, other, None, Some("Rack"));
          assert_eq!(same(&ids), moved);
          both(&ids, other, other, Some("Rack"), None);
          let by_hand = "By hand\n\nTyped";
          let ids = both(&none, day, day, Some(by_hand), Some("Mine"));
          same(&ids);
        }
      }

      #[cfg(unix)]
      #[test]
      fn it_keeps_a_link_and_the_rights_of_the_file() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let (shared, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let target = elsewhere.path().join("ours.md");
        fs::write(&target, START).unwrap();
        let set = |mode| fs::set_permissions(&target, fs::Permissions::from_mode(mode)).unwrap();
        set(0o640);
        let link = shared.path().join("lab-log.md");
        symlink(&target, &link).unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        assert!(folder.change_lab(&new("Switch")).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), START);
        let folder = folder.with_links(std::slice::from_ref(&target));
        done(folder.change_lab(&new("Switch")));
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o640);
        let text = fs::read_to_string(&target).unwrap();
        assert!(text.contains("Switch"), "{text}");
        set(0o440);
        assert_eq!(folder.change_lab(&new("Rack")), Err(Problem::ReadOnly));
        assert_eq!(fs::read_to_string(&target).unwrap(), text);
      }

      #[test]
      fn it_keeps_what_another_program_saves_at_the_last_moment() {
        let shared = tempfile::tempdir().unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        let path = shared.path().join("lab-log.md");
        save_meanwhile(&path, &format!("{START}\nTheirs\n"));
        done(folder.change_lab(&new("Mine")));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\nTheirs\n") && text.contains("\nMine\n"), "{text}");
      }

      #[test]
      fn it_keeps_what_two_makos_write_at_the_same_moment() {
        let shared = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
          for own in ["a", "b"] {
            let folder = Folder::open(shared.path()).unwrap();
            scope.spawn(move || {
              for number in 1..=20 {
                done(folder.change_lab(&new(&format!("Entry {own}{number}."))));
              }
            });
          }
        });
        let folder = Folder::open(shared.path()).unwrap();
        let text = fs::read_to_string(shared.path().join("lab-log.md")).unwrap();
        for own in ["a", "b"] {
          for number in 1..=20 {
            assert_eq!(text.matches(&format!("Entry {own}{number}.\n")).count(), 1, "{text}");
          }
        }
        let day = "2026-12-27";
        let id = done(folder.change_lab(&new("Switch")));
        done(folder.change_lab(&change(day, day, &id, Some("Switch"), Some("Theirs"))));
        let theirs = Theirs {
          day: day.parse().ok(),
          text: "Theirs".into(),
        };
        assert_eq!(
          folder.change_lab(&change(day, day, &id, Some("Switch"), Some("Mine"))),
          Ok(Noted::Changed(Some(theirs)))
        );
      }

      #[test]
      fn it_leaves_what_it_cannot_read() {
        let newer = START.replace("log 1", "log 2");
        let broken = || Problem::Broken("lab-log.md".into());
        for (bytes, problem) in [
          (&b"\xff\xfe\0"[..], broken()),
          (b"# My lab\n\nMine\n", broken()),
          (newer.as_bytes(), Problem::Newer),
        ] {
          let shared = tempfile::tempdir().unwrap();
          let path = shared.path().join("lab-log.md");
          fs::write(&path, bytes).unwrap();
          let folder = Folder::open(shared.path()).unwrap();
          assert_eq!(folder.lab_log(None), Err(problem.clone()));
          assert_eq!(folder.change_lab(&new("Mine")), Err(problem));
          assert_eq!(fs::read(&path).unwrap(), bytes);
          assert_eq!(names(shared.path()), ["lab-log.md"]);
        }
        let shared = tempfile::tempdir().unwrap();
        let root = shared.path().join("docs");
        fs::create_dir(&root).unwrap();
        let folder = Folder::open(&root).unwrap();
        fs::remove_dir(&root).unwrap();
        assert_eq!(folder.change_lab(&new("Mine")), Err(Problem::Gone));
        assert!(!root.exists());
      }

      #[test]
      fn it_makes_the_file_with_the_first_entry() {
        let shared = tempfile::tempdir().unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        let day = "2026-12-27";
        // Nothing is there to delete.
        done(folder.change_lab(&change(day, day, "you-8c1f03", None, None)));
        assert!(names(shared.path()).is_empty());
        let id = done(folder.change_lab(&new("New switch in the rack.")));
        assert_eq!(names(shared.path()), ["lab-log.md"]);
        assert_eq!(
          fs::read_to_string(shared.path().join("lab-log.md")).unwrap(),
          format!("{START}\n## {day}\n\n### You wrote\n\n<!-- mako {id} -->\n\nNew switch in the rack.\n")
        );
      }

      #[test]
      fn it_moves_the_folder_of_a_host_out_of_the_way() {
        let shared = tempfile::tempdir().unwrap();
        let mut old = Mako::new(shared.path());
        old.sync("old", "6.1", 1, true).unwrap();
        fs::rename(shared.path().join("old"), shared.path().join("lab-log.md")).unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        let (stamp, page) = folder.lab_log(None).unwrap().unwrap();
        assert_eq!(page, Page::default());
        assert_eq!(folder.lab_log(Some(stamp)), Ok(None));
        done(folder.change_lab(&new("Switch")));
        assert_eq!(names(shared.path()), ["lab-log.md", "lab-log.md (2)"]);
        let (_, page) = folder.lab_log(Some(stamp)).unwrap().unwrap();
        assert_eq!(page.items.len(), 1);
      }

      #[test]
      fn it_writes_a_file_that_the_work_on_hosts_leaves_alone() {
        let shared = tempfile::tempdir().unwrap();
        done(Folder::open(shared.path()).unwrap().change_lab(&new("Switch")));
        let read = || fs::read(shared.path().join("lab-log.md")).unwrap();
        let before = read();
        assert_eq!(look_into(shared.path(), &[]), Ok(Holds::Lab(0)));
        // An older Mako looks only at the folders here too.
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        mako.sync("lab", "6.1", 1, true).unwrap();
        mako.rename("pi", "berry");
        mako.sync("berry", "6.2", 2, true).unwrap();
        mako.record("berry").start_anew(1_798_362_000_000);
        mako.sync("berry", "7.0", 3, true).unwrap();
        Folder::open(shared.path()).unwrap().sweep().unwrap();
        assert_eq!(look_into(shared.path(), &["berry", "lab-log.md"]), Ok(Holds::Lab(1)));
        assert_eq!(read(), before);
        assert_eq!(
          names(shared.path()),
          ["berry", "berry (until 27 Dec 2026)", "lab", "lab-log.md"]
        );
      }
    }

    mod change_log {
      use mako_model::EntryKind;
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::Place;

      #[test]
      fn it_keeps_what_another_program_saves_at_the_last_moment() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        let found = Entry::new(EntryKind::Started, 0, 0).with_id("a1-1".into());
        folder
          .write_log(mako.record("pi"), std::slice::from_ref(&found))
          .unwrap();
        let record = mako.record("pi").clone();
        let path = shared.path().join("pi/log.md");
        let now = || fs::read_to_string(&path).unwrap();
        let mut count = 0;
        // Another program adds a line at the end, right before Mako replaces the file.
        let mut change = |place: Place, before: Option<&str>, text: Option<&str>| {
          count += 1;
          let line = format!("Theirs {count}");
          save_meanwhile(&path, &format!("{}\n{line}\n", now()));
          let change = Change {
            before: before.map(Into::into),
            place,
            text: text.map(Into::into),
          };
          let Noted::Done(id) = folder.change_log(&record, &change).unwrap() else {
            panic!("{}", now());
          };
          for number in 1..=count {
            assert!(now().contains(&format!("Theirs {number}\n")), "{}", now());
          }
          assert_eq!(text.is_some_and(|text| now().contains(text)), text.is_some());
          id
        };
        let day = "1970-01-01".parse().unwrap();
        let yours = |id: &str| Place::Yours {
          day,
          from: Some(day),
          id: id.into(),
        };
        let id = change(yours(""), None, Some("My entry"));
        change(Place::Comment(found.clone()), None, Some("My comment"));
        change(yours(&id), Some("My entry"), None);
        assert!(!now().contains("My entry"));
        // This is what an undo does.
        change(yours(&id), None, Some("My entry"));
        assert!(now().contains("My comment"));
      }
    }

    mod check {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_no_file_whole() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        // What follows the comment of a log can be anything.
        let log = [crate::log::empty("pi").as_bytes(), &[0xff]].concat();
        fs::write(shared.path().join("pi/log.md"), log).unwrap();
        crate::tally::take();
        let folder = Folder::open(shared.path()).unwrap();
        assert_eq!(folder.check(mako.record("pi")), Ok(()));
        assert_eq!(crate::tally::take(), crate::tally::Tally::default());
      }

      #[test]
      fn it_refuses_the_docs_of_a_newer_mako() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        assert_eq!(folder.check(mako.record("pi")), Ok(()));
        fs::write(shared.path().join("pi/log.md"), "Mine").unwrap();
        assert_eq!(folder.check(mako.record("pi")), Ok(()));
        fs::write(
          shared.path().join("pi/log.md"),
          crate::log::empty("pi").replace("log 1", "log 2"),
        )
        .unwrap();
        assert_eq!(folder.check(mako.record("pi")), Err(Problem::Newer));
      }
    }

    mod check_lab {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_tells_of_a_folder_that_is_not_of_a_host() {
        let shared = tempfile::tempdir().unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        let path = shared.path().join("lab-log.md");
        assert_eq!(folder.check_lab(), Ok(()));
        fs::create_dir(&path).unwrap();
        assert_eq!(folder.check_lab(), Err(Problem::InTheWay("lab-log.md".into())));
        fs::remove_dir(&path).unwrap();
        Mako::new(shared.path()).sync("old", "6.1", 1, true).unwrap();
        fs::rename(shared.path().join("old"), &path).unwrap();
        assert_eq!(folder.check_lab(), Ok(()));
      }
    }

    mod clear_lab {
      use pretty_assertions::assert_eq;

      use super::*;

      /// Puts the docs of a host where the lab's file goes, as an older Mako does.
      fn old_docs(shared: &Path) -> String {
        let mut old = Mako::new(shared);
        old.sync("old", "6.1", 1, true).unwrap();
        fs::write(shared.join("old/notes.md"), "Mine").unwrap();
        fs::rename(shared.join("old"), shared.join("lab-log.md")).unwrap();
        read(shared, "lab-log.md")
      }

      #[test]
      fn it_leaves_one_folder_when_two_makos_do_it_at_once() {
        for _ in 0..10 {
          let shared = tempfile::tempdir().unwrap();
          let text = old_docs(shared.path());
          let folder = Folder::open(shared.path()).unwrap();
          std::thread::scope(|scope| {
            for _ in 0..2 {
              scope.spawn(|| assert_eq!(folder.clear_lab(), Ok(())));
            }
          });
          assert_eq!(names(shared.path()), ["lab-log.md (2)"]);
          assert_eq!(names(&shared.path().join("lab-log.md (2)")), ["facts.md", "notes.md"]);
          assert_eq!(read(shared.path(), "lab-log.md (2)"), text);
        }
      }

      #[test]
      fn it_leaves_what_is_not_of_mako() {
        let shared = tempfile::tempdir().unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        assert_eq!(folder.clear_lab(), Ok(()));
        fs::write(shared.path().join("lab-log.md"), "Mine").unwrap();
        assert_eq!(folder.clear_lab(), Ok(()));
        assert_eq!(names(shared.path()), ["lab-log.md"]);
        fs::remove_file(shared.path().join("lab-log.md")).unwrap();
        fs::create_dir(shared.path().join("lab-log.md")).unwrap();
        fs::write(shared.path().join("lab-log.md/map.png"), "Mine").unwrap();
        assert_eq!(folder.clear_lab(), Err(Problem::InTheWay("lab-log.md".into())));
        assert_eq!(names(&shared.path().join("lab-log.md")), ["map.png"]);
      }

      #[test]
      fn it_moves_the_docs_of_a_host_that_finds_them_again() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        // An older Mako renamed the host.
        fs::rename(shared.path().join("pi"), shared.path().join("lab-log.md")).unwrap();
        assert_eq!(mako.sync("pi", "6.1", 1, false), ready("lab-log.md"));
        Folder::open(shared.path()).unwrap().clear_lab().unwrap();
        assert_eq!(mako.sync("pi", "6.1", 1, false), ready("lab-log.md (2)"));
        assert_eq!(names(shared.path()), ["lab-log.md (2)"]);
      }
    }

    mod copies {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_names_the_second_copies_of_sync_tools_alone() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let copies = [
          "log (1).md",
          "log (Sam's conflicted copy 2026-12-27).md",
          "log 2.md",
          "log.sync-conflict-20261227-101500-ABCDEFG.md",
          "notes (conflicted copy 2026-12-27 101500).md",
        ];
        let others = [
          "log.md",
          "log (not kept, 27 Dec 22-43).md",
          "log 2.txt",
          "logbook.md",
          "notes of mine.md",
          "notes (not kept, 27 Dec 22-43).md",
        ];
        for name in copies.iter().chain(&others) {
          fs::write(shared.path().join("pi").join(name), "").unwrap();
        }
        let folder = Folder::open(shared.path()).unwrap();
        assert_eq!(folder.copies(mako.record("pi")), copies);
      }
    }

    mod find {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_asks_before_it_uses_a_folder_of_the_same_name_elsewhere() {
        let shared = tempfile::tempdir().unwrap();
        let (old, new) = (shared.path().join("old"), shared.path().join("new"));
        fs::create_dir(&old).unwrap();
        fs::create_dir_all(new.join("pi")).unwrap();
        fs::write(new.join("pi/log.md"), crate::log::empty("pi")).unwrap();
        fs::write(new.join("pi/notes.md"), "Theirs").unwrap();
        for is_retired in [false, true] {
          let mut mako = Mako::new(&old);
          assert!(matches!(mako.sync("pi", "6.1", 1, true), Ok(Spot::Ready(_))));
          if is_retired {
            mako.record("pi").start_anew(1_798_362_000_000);
          }
          mako.folder = &new;
          assert_eq!(mako.sync("pi", "6.1", 1, false), Ok(Spot::Question("pi".into())));
          assert_eq!(mako.sync("pi", "6.1", 1, false), Ok(Spot::Question("pi".into())));
          assert_eq!(names(&new), ["pi"]);
          assert_eq!(names(&new.join("pi")), ["log.md", "notes.md"]);
          fs::remove_dir_all(old.join("pi")).unwrap();
        }
      }

      #[test]
      fn it_asks_before_it_uses_docs_that_it_did_not_write() {
        let shared = tempfile::tempdir().unwrap();
        let (mut first, mut second) = (Mako::new(shared.path()), Mako::new(shared.path()));
        assert_eq!(first.sync("pi", "6.1", 1, true), ready("pi"));
        assert_eq!(second.sync("Pi", "9.9", 2, true), Ok(Spot::Question("pi".into())));
        assert!(read(shared.path(), "pi").contains("6.1"));
        second.record("Pi").answer(Answer::KeepApart);
        assert_eq!(second.sync("Pi", "9.9", 3, true), ready("Pi (2)"));
        assert_eq!(second.sync("Pi", "9.9", 4, true), ready("Pi (2)"));
        assert_eq!(names(shared.path()), ["Pi (2)", "pi"]);
        let mut third = Mako::new(shared.path());
        assert_eq!(third.sync("pi", "6.1", 5, true), Ok(Spot::Question("pi".into())));
        third.record("pi").answer(Answer::Use);
        let before = read(shared.path(), "pi");
        assert_eq!(third.sync("pi", "6.1", 5, true), ready("pi"));
        assert_eq!(read(shared.path(), "pi"), before);
      }

      #[test]
      fn it_asks_for_the_other_folders_only_to_name_a_new_one() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        let spot = folder.find(mako.record("pi"), "pi", || panic!("the folder is known"), false);
        assert_eq!(spot, Ok(Spot::Ready(shared.path().join("pi"))));
        // A name that may be taken never looks free.
        let locked = Problem::Other("the database is locked".into());
        let spot = folder.find(mako.record("nas"), "nas", || Err(locked.clone()), true);
        assert_eq!(spot, Err(locked));
        assert_eq!(names(shared.path()), ["pi"]);
      }

      #[test]
      fn it_finds_the_docs_that_stand_where_the_file_of_the_lab_goes() {
        for folder in ["lab-log.md", "lab-log.md (2)"] {
          let shared = tempfile::tempdir().unwrap();
          let mut old = Mako::new(shared.path());
          old.sync("old", "6.1", 1, true).unwrap();
          fs::rename(shared.path().join("old"), shared.path().join(folder)).unwrap();
          assert_eq!(look_into(shared.path(), &["Lab-log.md"]), Ok(Holds::Docs(1)));
          let mut mako = Mako::new(shared.path());
          let question = Ok(Spot::Question(folder.into()));
          assert_eq!(mako.sync("lab-log.md", "6.1", 1, true), question);
          mako.record("lab-log.md").answer(Answer::Use);
          assert_eq!(mako.sync("lab-log.md", "6.1", 1, true), ready(folder));
          assert_eq!(names(shared.path()), [folder]);
        }
      }

      #[test]
      fn it_finishes_a_rename_once_the_folder_is_back() {
        let shared = tempfile::tempdir().unwrap();
        let (docs, away) = (shared.path().join("docs"), shared.path().join("away"));
        fs::create_dir(&docs).unwrap();
        let mut mako = Mako::new(&docs);
        mako.sync("pi", "6.1", 1, true).unwrap();
        fs::write(docs.join("pi/notes.md"), "Mine").unwrap();
        fs::rename(&docs, &away).unwrap();
        mako.rename("pi", "berry");
        assert_eq!(mako.sync("berry", "6.2", 2, true), Err(Problem::Gone));
        assert!(!docs.exists());
        fs::rename(&away, &docs).unwrap();
        assert_eq!(mako.sync("berry", "6.2", 2, true), ready("berry"));
        assert_eq!(names(&docs), ["berry"]);
        assert_eq!(names(&docs.join("berry")), ["facts.md", "notes.md"]);
        let text = read(&docs, "berry");
        assert!(text.starts_with("# berry\n") && text.contains("Kernel: 6.2"), "{text}");
      }

      #[test]
      fn it_follows_a_rename_of_another_mako() {
        let shared = tempfile::tempdir().unwrap();
        let (mut first, mut second) = (Mako::new(shared.path()), Mako::new(shared.path()));
        first.sync("pi", "6.1", 1, true).unwrap();
        second.join("pi", "6.1", 1);
        first.rename("pi", "berry");
        assert_eq!(first.sync("berry", "6.1", 2, false), ready("berry"));
        assert_eq!(second.sync("pi", "6.2", 3, true), ready("berry"));
        assert_eq!(second.sync("pi", "6.2", 3, false), ready("berry"));
        assert_eq!(names(shared.path()), ["berry"]);
        assert!(read(shared.path(), "berry").starts_with("# berry\n"));
      }

      #[test]
      fn it_goes_on_in_another_folder_with_what_that_holds() {
        let shared = tempfile::tempdir().unwrap();
        let (old, new) = (shared.path().join("old"), shared.path().join("new"));
        fs::create_dir(&old).unwrap();
        fs::create_dir(&new).unwrap();
        let mut mako = Mako::new(&old);
        mako.sync("pi", "6.1", 1, true).unwrap();
        mako.sync("nas", "6.1", 1, true).unwrap();
        // The user took one of them along, and gave it another name.
        fs::create_dir(new.join("berry")).unwrap();
        fs::copy(old.join("pi/facts.md"), new.join("berry/facts.md")).unwrap();
        mako.folder = &new;
        assert_eq!(mako.sync("pi", "6.1", 1, false), ready("berry"));
        assert_eq!(mako.sync("nas", "6.1", 1, false), ready("nas"));
        assert_eq!(names(&new), ["berry", "nas"]);
        mako.folder = &old;
        assert_eq!(mako.sync("pi", "6.2", 2, true), ready("pi"));
        assert_eq!(names(&old), ["nas", "pi"]);
      }

      #[test]
      fn it_keeps_each_host_off_the_file_of_the_lab() {
        for has_file in [false, true] {
          let shared = tempfile::tempdir().unwrap();
          let file = shared.path().join("lab-log.md");
          if has_file {
            fs::write(&file, "Ours").unwrap();
          }
          let mut mako = Mako::new(shared.path());
          mako.sync("pi", "6.1", 1, true).unwrap();
          assert_eq!(mako.sync("lab-log.md", "6.1", 1, true), ready("lab-log.md (2)"));
          assert_eq!(mako.sync("Lab-Log.md", "6.1", 1, true), ready("Lab-Log.md (3)"));
          assert_eq!(mako.sync("lab-log.md (2)", "6.1", 1, true), ready("lab-log.md (4)"));
          mako.rename("pi", "LAB-LOG.MD");
          assert_eq!(mako.sync("LAB-LOG.MD", "6.1", 1, true), ready("LAB-LOG.MD (5)"));
          assert_eq!(file.exists(), has_file);
          assert_eq!(names(shared.path()).len(), if has_file { 5 } else { 4 });
        }
      }

      #[cfg(unix)]
      #[test]
      fn it_keeps_what_waits_when_it_cannot_search_the_whole_folder() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        // Somebody renamed the folder, and its facts cannot be read for a while.
        let moved = shared.path().join("moved");
        fs::rename(shared.path().join("pi"), &moved).unwrap();
        fs::rename(moved.join("facts.md"), moved.join("kept")).unwrap();
        std::os::unix::fs::symlink("facts.md", moved.join("facts.md")).unwrap();
        mako.record("pi").start_anew(1_798_362_000_000);
        for _ in 0..2 {
          assert!(matches!(mako.sync("pi", "7.0", 2, true), Err(Problem::Other(_))));
          assert_eq!(names(shared.path()), ["moved"]);
        }
        fs::rename(moved.join("kept"), moved.join("facts.md")).unwrap();
        assert_eq!(mako.sync("pi", "7.0", 2, true), ready("pi"));
        assert_eq!(names(shared.path()), ["pi", "pi (until 27 Dec 2026)"]);
      }

      #[cfg(unix)]
      #[test]
      fn it_leaves_out_a_folder_that_it_may_not_enter() {
        use std::os::unix::fs::PermissionsExt;

        let shared = tempfile::tempdir().unwrap();
        let system = shared.path().join("lost+found");
        fs::create_dir(&system).unwrap();
        fs::set_permissions(&system, fs::Permissions::from_mode(0o000)).unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        fs::remove_dir_all(shared.path().join("pi")).unwrap();
        assert_eq!(mako.sync("pi", "6.1", 1, true), ready("pi"));
      }

      #[test]
      fn it_leaves_the_docs_of_another_computer_with_the_day_they_end() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let old = read(shared.path(), "pi");
        for _ in 0..2 {
          mako.record("pi").start_anew(1_798_362_000_000);
          assert_eq!(mako.sync("pi", "7.0", 2, true), ready("pi"));
        }
        assert_eq!(
          names(shared.path()),
          ["pi", "pi (until 27 Dec 2026)", "pi (until 27 Dec 2026) (2)"]
        );
        assert_eq!(read(shared.path(), "pi (until 27 Dec 2026)"), old);
        assert_ne!(
          facts::id(read(shared.path(), "pi").as_bytes()).unwrap(),
          facts::id(old.as_bytes()).unwrap()
        );
      }

      #[test]
      fn it_makes_a_folder_again_that_somebody_deleted() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let text = read(shared.path(), "pi");
        fs::remove_file(shared.path().join("pi/facts.md")).unwrap();
        mako.sync("pi", "6.1", 1, false).unwrap();
        assert_eq!(read(shared.path(), "pi"), text);
        fs::remove_dir_all(shared.path().join("pi")).unwrap();
        mako.sync("pi", "6.1", 1, false).unwrap();
        assert_eq!(read(shared.path(), "pi"), text);
      }

      #[test]
      fn it_moves_no_folder_onto_a_file() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        fs::write(shared.path().join("Berry"), "Mine").unwrap();
        mako.rename("pi", "berry");
        assert_eq!(mako.sync("berry", "6.1", 1, false), ready("berry (2)"));
        assert_eq!(fs::read_to_string(shared.path().join("Berry")).unwrap(), "Mine");
      }

      #[test]
      fn it_numbers_a_new_name_that_is_taken() {
        let shared = tempfile::tempdir().unwrap();
        fs::create_dir(shared.path().join("berry")).unwrap();
        fs::write(shared.path().join("berry/notes.md"), "Mine").unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        mako.rename("pi", "berry");
        assert_eq!(mako.sync("berry", "6.1", 1, false), ready("berry (2)"));
        mako.rename("berry", "Berry (2)");
        assert_eq!(mako.sync("Berry (2)", "6.1", 1, false), ready("Berry (2)"));
        // Two hosts whose names give one folder.
        assert_eq!(mako.sync("a/b", "6.1", 1, true), ready("a-b"));
        assert_eq!(mako.sync("a:b", "6.1", 1, true), ready("a-b (2)"));
        assert_eq!(names(&shared.path().join("berry")), ["notes.md"]);
      }

      #[test]
      fn it_uses_a_folder_with_other_files_and_leaves_those() {
        let shared = tempfile::tempdir().unwrap();
        fs::create_dir(shared.path().join("pi")).unwrap();
        fs::write(shared.path().join("pi/map.png"), "Mine").unwrap();
        fs::write(shared.path().join("nas"), "A file").unwrap();
        let mut mako = Mako::new(shared.path());
        let folder = Folder::open(shared.path()).unwrap();
        let spot = folder.find(mako.record("pi"), "pi", || Ok(BTreeSet::new()), false);
        assert_eq!(spot, Ok(Spot::Nothing));
        assert_eq!(mako.sync("pi", "6.1", 1, true), ready("pi"));
        assert_eq!(names(&shared.path().join("pi")), ["facts.md", "map.png"]);
        assert_eq!(mako.sync("nas", "6.1", 1, true), ready("nas (2)"));
      }
    }

    mod lab_copies {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_names_the_copies_of_the_file_of_the_lab_alone() {
        let shared = tempfile::tempdir().unwrap();
        let copies = [
          "lab-log (1).md",
          "lab-log (conflicted copy 2026-12-27 101500).md",
          "lab-log.sync-conflict-20261227-101500-ABCDEFG.md",
        ];
        for name in copies
          .iter()
          .chain(&["lab-log.md", "lab-logs.md", "log 2.md", "notes 2.md"])
        {
          fs::write(shared.path().join(name), "").unwrap();
        }
        // A host can have such a name.
        fs::create_dir(shared.path().join("lab-log 2.md")).unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        folder.set_lab_aside("Mine", 0).unwrap();
        assert_eq!(folder.lab_copies(), copies);
      }
    }

    mod lab_log {
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::ItemKind;

      #[test]
      fn it_reads_the_sample_of_the_page() {
        let page = include_str!("../../../docs/docs-folder.md");
        let sample = page.split("### `lab-log.md`\n\n```markdown\n").nth(1).unwrap();
        let sample = sample.split("```").next().unwrap();
        let shared = tempfile::tempdir().unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        let (stamp, page) = folder.lab_log(None).unwrap().unwrap();
        assert_eq!(page, Page::default());
        assert_eq!(folder.lab_log(Some(stamp)), Ok(None));
        assert!(names(shared.path()).is_empty());
        fs::write(shared.path().join("lab-log.md"), sample).unwrap();
        let (stamp, page) = folder.lab_log(Some(stamp)).unwrap().unwrap();
        let days: Vec<String> = page.items.iter().map(|item| item.day.unwrap().to_string()).collect();
        assert_eq!(days, ["2026-12-27", "2026-12-20"]);
        assert!(
          page
            .items
            .iter()
            .all(|item| matches!(item.kind, ItemKind::Yours { .. }))
        );
        assert_eq!(folder.lab_log(Some(stamp)), Ok(None));
      }
    }

    mod log {
      use mako_model::EntryKind;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_finds_an_edit_that_keeps_the_size_and_the_time_within_a_minute() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let record = mako.record("pi").clone();
        let folder = Folder::open(shared.path()).unwrap();
        let entry = Entry::new(EntryKind::Started, 0, 0).with_id("a1-1".into());
        folder.write_log(&mut record.clone(), &[entry]).unwrap();
        let path = shared.path().join("pi/log.md");
        let text = fs::read_to_string(&path).unwrap() + "\nMine\n";
        fs::write(&path, &text).unwrap();
        let start = Instant::now();
        let (stamp, before) = folder.log_at(&record, None, start).unwrap().unwrap();
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        let edited = text.replace("Mine", "Nine");
        fs::write(&path, &edited).unwrap();
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_modified(time).unwrap();
        // It does not read the file at each look.
        let soon = start + Duration::from_secs(2);
        assert_eq!(folder.log_at(&record, Some(stamp), soon), Ok(None));
        let later = start + Duration::from_secs(30);
        let (stamp, after) = folder.log_at(&record, Some(stamp), later).unwrap().unwrap();
        assert_ne!(before, after);
        assert_eq!(after, Page::parse(&edited).unwrap());
        assert_eq!(folder.log_at(&record, Some(stamp), later), Ok(None));
      }

      #[test]
      fn it_reads_the_log_of_another_host_that_looks_the_same() {
        let shared = tempfile::tempdir().unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        for (name, words) in [("pi", "Mine"), ("nas", "Nine")] {
          fs::create_dir(shared.path().join(name)).unwrap();
          let path = shared.path().join(name).join("log.md");
          fs::write(&path, format!("{}\n{words}\n", crate::log::empty("pi"))).unwrap();
          let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
          file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000)).unwrap();
        }
        let record = Record {
          folder: Some("pi".into()),
          id: "1".into(),
          ..Record::default()
        };
        let now = Instant::now();
        let (stamp, page) = folder.log_at(&record, None, now).unwrap().unwrap();
        let other_id = Record {
          id: "2".into(),
          ..record.clone()
        };
        let other_folder = Record {
          folder: Some("nas".into()),
          ..record.clone()
        };
        let read = |record: &Record| folder.log_at(record, Some(stamp), now).unwrap().map(|(_, page)| page);
        assert_eq!(read(&record), None);
        assert_eq!(read(&other_id).as_ref(), Some(&page));
        let other = read(&other_folder).unwrap();
        assert_ne!(other, page);
        let text = fs::read_to_string(shared.path().join("nas/log.md")).unwrap();
        assert_eq!(other, Page::parse(&text).unwrap());
      }
    }

    mod open {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_makes_no_folder() {
        let shared = tempfile::tempdir().unwrap();
        fs::write(shared.path().join("file"), "").unwrap();
        for name in ["gone", "file"] {
          assert_eq!(Folder::open(&shared.path().join(name)).err(), Some(Problem::Gone));
        }
        assert_eq!(Folder::open(Path::new("docs")).err(), Some(Problem::Gone));
        assert_eq!(names(shared.path()), ["file"]);
      }
    }

    mod set_lab_aside {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_text_beside_the_file_of_the_lab() {
        let shared = tempfile::tempdir().unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        let name = folder.set_lab_aside("Mine", 1_798_411_380_000).unwrap();
        assert_eq!(name, "lab-log (not kept, 27 Dec 22-43).md");
        assert_eq!(fs::read_to_string(shared.path().join(name)).unwrap(), "Mine");
        assert_eq!(names(shared.path()).len(), 1);
      }
    }

    mod sweep {
      use pretty_assertions::assert_eq;

      use super::*;

      #[cfg(unix)]
      #[test]
      fn it_cleans_the_folders_here_and_follows_no_link() {
        let (shared, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fs::create_dir(shared.path().join("pi")).unwrap();
        for folder in [elsewhere.path(), &shared.path().join("pi")] {
          fs::write(folder.join(".mako-x.tmp"), "half").unwrap();
        }
        std::os::unix::fs::symlink(elsewhere.path(), shared.path().join("nas")).unwrap();
        Folder::open(shared.path()).unwrap().sweep().unwrap();
        assert!(names(&shared.path().join("pi")).is_empty());
        assert_eq!(names(elsewhere.path()), [".mako-x.tmp"]);
      }

      #[test]
      fn it_removes_only_what_mako_left_at_the_top() {
        let shared = tempfile::tempdir().unwrap();
        let kept = [".git", ".mako-mine", "lab-log.md", "map.tmp"];
        for name in kept.iter().chain(&[".mako-x.tmp"]) {
          fs::write(shared.path().join(name), "Mine").unwrap();
        }
        Folder::open(shared.path()).unwrap().sweep().unwrap();
        assert_eq!(names(shared.path()), kept);
      }
    }

    mod write_facts {
      use pretty_assertions::assert_eq;

      use super::*;

      fn sum(text: &str) -> &str {
        text.split("sum=").nth(1).unwrap().split(' ').next().unwrap()
      }

      #[test]
      fn it_keeps_what_another_program_saves_at_the_last_moment() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let mut theirs = Facts::parse(&read(shared.path(), "pi")).unwrap();
        theirs.set_part("Software", "- theirs".into());
        save_meanwhile(&shared.path().join("pi/facts.md"), &theirs.text());
        mako.sync("pi", "6.2", 2, true).unwrap();
        let text = read(shared.path(), "pi");
        assert!(text.contains("- theirs") && text.contains("Kernel: 6.2"), "{text}");
      }

      #[test]
      fn it_leaves_newer_facts_of_another_mako_alone() {
        let shared = tempfile::tempdir().unwrap();
        let week = 7 * 24 * 3_600_000;
        let (mut first, mut second) = (Mako::new(shared.path()), Mako::new(shared.path()));
        first.sync("pi", "6.1", 1, true).unwrap();
        second.join("pi", "6.1", 1);
        first.sync("pi", "6.2", week, true).unwrap();
        set_time(shared.path(), "pi", week);
        let text = read(shared.path(), "pi");
        // The second one was closed for a week, and starts with what it saw before.
        second.sync("pi", "6.1", 1, false).unwrap();
        // It also has no idea what it wrote, as after a pick of this folder.
        second.record("pi").written.clear();
        second.sync("pi", "6.1", 1, false).unwrap();
        assert_eq!(read(shared.path(), "pi"), text);
        second.sync("pi", "6.2", week + 1, true).unwrap();
        assert_eq!(read(shared.path(), "pi"), text);
      }

      #[test]
      fn it_stops_at_what_it_does_not_understand() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let text = read(shared.path(), "pi");
        for (changed, problem) in [
          (text.replace("NUC", "Nuc"), Problem::Broken("facts.md".into())),
          (text.replace("mako facts 1", "mako facts 7"), Problem::Newer),
        ] {
          fs::write(shared.path().join("pi/facts.md"), &changed).unwrap();
          assert_eq!(mako.sync("pi", "6.2", 2, true), Err(problem));
          assert_eq!(read(shared.path(), "pi"), changed);
        }
        fs::remove_file(shared.path().join("pi/facts.md")).unwrap();
        mako.sync("pi", "6.2", 2, false).unwrap();
        assert_eq!(
          read(shared.path(), "pi"),
          text
            .replace("6.1", "6.2")
            .replace(sum(&text), sum(&read(shared.path(), "pi")))
        );
      }

      #[test]
      fn it_writes_a_version_of_which_only_the_dots_moved() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "1.2.34", 1, true).unwrap();
        mako.sync("pi", "1.23.4", 2, true).unwrap();
        let text = read(shared.path(), "pi");
        assert!(text.contains("Kernel: 1.23.4\n"), "{text}");
      }

      #[test]
      fn it_writes_only_what_changed() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        set_time(shared.path(), "pi", 5000);
        let text = read(shared.path(), "pi");
        let modified = || {
          let data = fs::metadata(shared.path().join("pi/facts.md")).unwrap();
          data.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_millis()
        };
        for (at, is_new) in [(9000, true), (9000, false)] {
          mako.sync("pi", "6.1", at, is_new).unwrap();
          assert_eq!((read(shared.path(), "pi"), modified()), (text.clone(), 5000));
        }
        // Another Mako knows more of the software, and the kernel is the news here.
        let mut other = Facts::parse(&text).unwrap();
        other.set_part("Software", "- more".into());
        fs::write(shared.path().join("pi/facts.md"), other.text()).unwrap();
        mako.sync("pi", "6.2", 10_000, true).unwrap();
        let text = read(shared.path(), "pi");
        assert!(text.contains("- more") && text.contains("Kernel: 6.2"), "{text}");
      }
    }

    mod write_log {
      use mako_model::{EntryKind, Line, Sign};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{Item, ItemKind, Place};

      const HOUR: i64 = 3_600_000;

      fn change(id: String, hour: i64) -> Entry {
        let line = Line::new(Sign::Came, format!("Installed {id}"));
        Entry::new(EntryKind::Changes, (hour - 1) * HOUR, hour * HOUR)
          .with_id(id)
          .with_lines(vec![line])
      }

      #[test]
      fn it_keeps_what_a_person_writes_at_the_same_moment() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let record = mako.record("pi").clone();
        let folder = Folder::open(shared.path()).unwrap();
        std::thread::scope(|scope| {
          let mut found = record.clone();
          let folder = &folder;
          scope.spawn(move || {
            for number in 1..=20 {
              folder
                .write_log(&mut found, &[change(format!("a1-{number}"), number)])
                .unwrap();
            }
          });
          for number in 1..=20 {
            let change = Change {
              before: None,
              place: Place::Yours {
                day: "1970-01-01".parse().unwrap(),
                from: None,
                id: String::new(),
              },
              text: Some(format!("Mine {number}")),
            };
            assert!(matches!(folder.change_log(&record, &change), Ok(Noted::Done(_))));
          }
        });
        let (stamp, page) = folder.log(&record, None).unwrap().unwrap();
        let (mut found, mut mine) = (Vec::new(), Vec::new());
        for item in &page.items {
          match &item.kind {
            ItemKind::Found {
              entry, ..
            } => found.push(entry.id().clone()),
            ItemKind::Yours {
              text, ..
            } => mine.push(text.clone()),
            other => panic!("nobody wrote {other:?}"),
          }
        }
        let sent = |words: &str| {
          let mut sent: Vec<String> = (1..=20).map(|number| format!("{words}{number}")).collect();
          sent.sort();
          sent
        };
        found.sort();
        mine.sort();
        assert_eq!((found, mine), (sent("a1-"), sent("Mine ")));
        assert_eq!(folder.log(&record, Some(stamp)), Ok(None));
        let path = shared.path().join("pi/log.md");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("Mine 7\n", "Theirs\n")).unwrap();
        // Two quick writes can share a timestamp on Windows. Give this edit a distinct time.
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file
          .set_modified(stamp.state.1.unwrap() + Duration::from_secs(4))
          .unwrap();
        drop(file);
        let (_, page) = folder.log(&record, Some(stamp)).unwrap().unwrap();
        let is_theirs = |item: &Item| matches!(&item.kind, ItemKind::Yours { text, .. } if text == "Theirs");
        assert!(page.items.iter().any(is_theirs));
      }

      #[test]
      fn it_keeps_what_another_program_saves_at_the_last_moment() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        folder
          .write_log(mako.record("pi"), &[change("a1-1".into(), 1)])
          .unwrap();
        let path = shared.path().join("pi/log.md");
        let text = fs::read_to_string(&path).unwrap();
        save_meanwhile(&path, &(text + "\nTheirs\n"));
        folder
          .write_log(mako.record("pi"), &[change("a1-2".into(), 2)])
          .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("Theirs\n") && text.contains("Installed a1-2"), "{text}");
      }

      #[test]
      fn it_keeps_what_two_makos_write_at_the_same_moment() {
        let shared = tempfile::tempdir().unwrap();
        let mut first = Mako::new(shared.path());
        first.sync("pi", "6.1", 1, true).unwrap();
        let record = first.record("pi").clone();
        let folder = Folder::open(shared.path()).unwrap();
        std::thread::scope(|scope| {
          for own in ["m1", "m2"] {
            let (folder, mut record) = (&folder, record.clone());
            scope.spawn(move || {
              for number in 1..=20 {
                let both = change(format!("a1-{number}"), number);
                let mine = change(format!("{own}-{number}"), number);
                folder.write_log(&mut record, &[both, mine]).unwrap();
              }
            });
          }
        });
        let text = fs::read_to_string(shared.path().join("pi/log.md")).unwrap();
        for series in ["a1", "m1", "m2"] {
          for number in 1..=20 {
            let line = format!("Installed {series}-{number}\n");
            assert_eq!(text.matches(&line).count(), 1, "{line}");
          }
        }
        assert_eq!(names(&shared.path().join("pi")), ["facts.md", "log.md"]);
      }

      #[test]
      fn it_reads_no_log_when_it_has_nothing_to_write() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        fs::write(shared.path().join("pi/log.md"), "No log").unwrap();
        assert_eq!(folder.write_log(mako.record("pi"), &[]), Ok(()));
        let broken = Err(Problem::Broken("log.md".into()));
        assert_eq!(folder.write_log(mako.record("pi"), &[change("a1-1".into(), 5)]), broken);
      }

      #[test]
      fn it_renames_the_log_with_its_host() {
        let shared = tempfile::tempdir().unwrap();
        let mut mako = Mako::new(shared.path());
        mako.sync("pi", "6.1", 1, true).unwrap();
        let folder = Folder::open(shared.path()).unwrap();
        folder.write_log(mako.record("pi"), &[]).unwrap();
        assert_eq!(names(&shared.path().join("pi")), ["facts.md"]);
        folder
          .write_log(mako.record("pi"), &[change("a1-1".into(), 5)])
          .unwrap();
        mako.rename("pi", "berry");
        mako.sync("berry", "6.1", 1, false).unwrap();
        folder.write_log(mako.record("berry"), &[]).unwrap();
        let text = fs::read_to_string(shared.path().join("berry/log.md")).unwrap();
        assert!(text.starts_with("# Change log of berry\n") && text.contains("Installed a1-1"));
        let has = folder.logged(mako.record("berry")).unwrap();
        assert_eq!(has, [("a1".to_owned(), 1)].into());
      }
    }
  }

  mod look_into {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_lists_the_folder_once_for_all_hosts() {
      let shared = tempfile::tempdir().unwrap();
      for folder in ["pi", "lab-log.md", "other"] {
        fs::create_dir(shared.path().join(folder)).unwrap();
      }
      for folder in ["pi", "lab-log.md"] {
        fs::write(shared.path().join(folder).join("notes.md"), "Mine").unwrap();
      }
      crate::tally::take();
      let hosts = ["Pi", "nas", "Lab-log.md", "other"];
      assert_eq!(look_into(shared.path(), &hosts), Ok(Holds::Docs(2)));
      assert_eq!(crate::tally::take().lists, 1);
    }
  }
}
