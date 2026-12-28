//! Keeps the docs folder up to date, in a thread of its own, so that a slow share holds nothing else up.

use std::{
  collections::{BTreeMap, BTreeSet},
  path::{Path, PathBuf},
  sync::{
    Arc, Mutex,
    mpsc::{Receiver, RecvTimeoutError, Sender, channel},
  },
  time::Duration,
};

use mako_config::{Host, Settings, SourceType};
use mako_docs::{Change, Folder, Id, Noted, Notes, Page, Problem, Record, Saved, Spot, Stamp, notes};
use mako_model::{Entry, Look};
use mako_store::Store;
use tokio::sync::mpsc::UnboundedSender;

use crate::{looks, monitor::lock};

/// How often Mako looks whether a folder that was gone is back, and tries again what failed.
const AGAIN: Duration = Duration::from_secs(15);

/// Asks an agent for the entries of its log after the one with this name, or for all.
type Ask = UnboundedSender<Option<String>>;

/// What the screens show about the docs folder.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Docs {
  pub hosts: BTreeMap<String, HostDocs>,
  /// What concerns the whole folder. Then each host shows what it had before.
  pub problem: Option<Problem>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostDocs {
  /// The names of second copies that a sync tool made.
  pub copies: Vec<String>,
  /// The folder of this host, once there is one.
  pub folder: Option<PathBuf>,
  pub problem: Option<Problem>,
  /// The name of a folder with docs that this Mako did not put there. It writes nothing until the user says whether
  /// they are of this host.
  pub question: Option<String>,
}

/// Tells the thread that writes the docs what to do. The thread ends with the last of these.
#[derive(Clone)]
pub struct Keeper {
  docs: Arc<Mutex<Docs>>,
  files: Arc<Files>,
  orders: Sender<Order>,
}

impl Keeper {
  pub fn start(settings: Arc<Mutex<Settings>>, store: Arc<Store>) -> std::io::Result<Self> {
    let docs = Arc::default();
    let (orders, inbox) = channel();
    let files = Arc::new(Files {
      settings,
      store,
      turn: Mutex::new(()),
    });
    let writer = Writer {
      agents: BTreeMap::new(),
      docs: Arc::clone(&docs),
      files: Arc::clone(&files),
      swept: PathBuf::new(),
    };
    std::thread::Builder::new()
      .name("docs".into())
      .spawn(move || writer.run(&inbox))?;
    Ok(Self {
      docs,
      files,
      orders,
    })
  }

  pub fn docs(&self) -> Docs {
    lock(&self.docs).clone()
  }

  /// Reads the log of a host, unless it is as it was at `seen`.
  pub fn log(&self, host: &str, seen: Option<Stamp>) -> Result<Option<(Stamp, Page)>, Problem> {
    self.files.read(
      host,
      |folder, record| folder.log(record, seen),
      || Ok(Some(Default::default())),
    )
  }

  /// Puts the words of the user in the log of a host, unless somebody changed the same words meanwhile.
  pub fn note(&self, host: &str, change: &Change) -> Result<Noted, Problem> {
    self.write(host, |place, _| place.folder.change_log(place.record, change))
  }

  /// Notes the newest entry in the log of an agent, and how to ask for the entries after one.
  pub fn follow_agent(&self, host: &str, newest: String, ask: Ask) {
    let _ = self.orders.send(Order::Newest {
      ask,
      host: host.into(),
      newest,
    });
  }

  /// Looks at every host again, after a change to the settings.
  pub fn follow_settings(&self) {
    let _ = self.orders.send(Order::All);
  }

  /// Reads the notes of a host. This waits for the disk or the share.
  pub fn notes(&self, host: &str) -> Result<Notes, Problem> {
    let read = |folder: &Folder, record: &Record| notes::read(&folder.path(record));
    self.files.read(host, read, || Ok(Notes::default()))
  }

  /// Saves the notes of a host, unless they changed since `before`. This makes the first file of a host that Mako never
  /// reached.
  pub fn save_notes(&self, host: &str, before: &Notes, text: &str) -> Result<Saved, Problem> {
    self.write(host, |_, folder| notes::save(folder, before, text))
  }

  /// Keeps a text that the user did not choose in a file beside the one with this name.
  pub fn set_aside(&self, host: &str, name: &str, text: &str) -> Result<String, Problem> {
    self.write(host, |_, folder| {
      notes::set_aside(folder, name, text, mako_model::now())
    })
  }

  /// Writes entries that came from the log of an agent.
  pub fn take_changes(&self, host: &str, entries: Vec<Entry>) {
    let _ = self.orders.send(Order::Changes {
      entries,
      host: host.into(),
    });
  }

  /// Writes what a new look at this host found.
  pub fn take_look(&self, host: &str) {
    let _ = self.orders.send(Order::Look(host.into()));
  }

  /// Writes something of the user in the folder of a host.
  fn write<T>(&self, host: &str, write: impl FnOnce(&Place, &Path) -> Result<T, Problem>) -> Result<T, Problem> {
    let result = self.files.with(host, true, |place| {
      let folder = place.ready()?;
      place.folder.check(place.record)?;
      write(place, &folder)
    });
    // The other files of a new folder follow, and the screens learn where it is.
    let _ = self.orders.send(Order::Host(host.into()));
    result
  }
}

/// The log of an agent, as far as this Mako knows it.
struct AgentLog {
  ask: Ask,
  /// What came and is not in the docs yet.
  entries: Vec<Entry>,
  /// Whether this Mako asked for what it lacks since it heard of the newest entry.
  is_asked: bool,
  newest: String,
}

/// Finds the files of each host. One at a time, so that a save and the thread that writes agree where they are.
struct Files {
  settings: Arc<Mutex<Settings>>,
  store: Arc<Store>,
  turn: Mutex<()>,
}

impl Files {
  /// Reads something of a host, or takes what stands for no docs.
  fn read<T>(
    &self,
    name: &str,
    read: impl FnOnce(&Folder, &Record) -> Result<T, Problem>,
    none: impl FnOnce() -> Result<T, Problem>,
  ) -> Result<T, Problem> {
    self.with(name, false, |place| match place.spot.clone() {
      Ok(Spot::Ready(_)) => read(place.folder, place.record),
      Ok(Spot::Nothing) => none(),
      Ok(Spot::Question(_)) => Err(Problem::Unanswered),
      // A folder that cannot take its new name can still be read.
      Err(problem) if place.record.folder().is_some() => read(place.folder, place.record).map_err(|_| problem),
      Err(problem) => Err(problem),
    })
  }

  /// Does something with the docs of a host, after what waits for its folder. `makes` tells whether to make a folder.
  fn with<T>(&self, name: &str, makes: bool, act: impl FnOnce(&mut Place) -> Result<T, Problem>) -> Result<T, Problem> {
    let _turn = lock(&self.turn);
    let settings = lock(&self.settings).clone();
    let folder = Folder::open(settings.docs().as_deref().ok_or(Problem::Gone)?)?;
    let host = settings.hosts().iter().find(|host| host.name() == name);
    let host = host.ok_or_else(|| Problem::Other(format!("There is no host named {name}.")))?;
    let (saved, mut record) = self.record(host)?;
    let mut others = BTreeSet::new();
    for other in settings.hosts().iter().filter(|other| other.name() != name) {
      others.extend(self.record(other)?.1.folder().clone());
    }
    let before = record.clone();
    let spot = folder.find(&mut record, name, &others, makes);
    let result = act(&mut Place {
      folder: &folder,
      host,
      record: &mut record,
      spot,
    });
    // Also after a problem, since the folder can have a new name by then.
    if record != before {
      let text = serde_json::to_string(&record).map_err(|error| Problem::Other(error.to_string()))?;
      if !self.store.keep_files(name, &saved, &text).map_err(unread)? {
        // The user changed this host meanwhile, so what follows does the rest.
        log::debug!("{name}: its docs changed while Mako wrote them");
      }
    }
    result
  }

  fn record(&self, host: &Host) -> Result<(String, Record), Problem> {
    let text = self.store.files(host.name()).map_err(unread)?;
    let record = if text.is_empty() {
      Record::default()
    } else {
      serde_json::from_str(&text).map_err(|error| Problem::Other(error.to_string()))?
    };
    Ok((text, record))
  }
}

enum Order {
  All,
  Changes { entries: Vec<Entry>, host: String },
  Host(String),
  Look(String),
  Newest { ask: Ask, host: String, newest: String },
}

/// The docs of one host.
struct Place<'a> {
  folder: &'a Folder,
  host: &'a Host,
  record: &'a mut Record,
  spot: Result<Spot, Problem>,
}

impl Place<'_> {
  fn ready(&self) -> Result<PathBuf, Problem> {
    match self.spot.clone()? {
      Spot::Nothing => Err(Problem::Gone),
      Spot::Question(_) => Err(Problem::Unanswered),
      Spot::Ready(folder) => Ok(folder),
    }
  }
}

struct Writer {
  agents: BTreeMap<String, AgentLog>,
  docs: Arc<Mutex<Docs>>,
  files: Arc<Files>,
  /// The folder that has nothing left from a Mako that stopped in the middle.
  swept: PathBuf,
}

impl Writer {
  fn run(mut self, inbox: &Receiver<Order>) {
    self.follow(&BTreeMap::new(), true);
    loop {
      // The hosts with news, and whether that is a look.
      let (mut new, mut is_all) = (BTreeMap::new(), false);
      let mut order = match inbox.recv_timeout(AGAIN) {
        Err(RecvTimeoutError::Disconnected) => return,
        Err(RecvTimeoutError::Timeout) => None,
        Ok(order) => Some(order),
      };
      while let Some(next) = order {
        match next {
          Order::All => is_all = true,
          Order::Changes {
            entries,
            host,
          } => {
            if let Some(agent) = self.agents.get_mut(&host) {
              agent.entries.extend(entries);
            }
            new.entry(host).or_insert(false);
          }
          Order::Host(host) => {
            new.entry(host).or_insert(false);
          }
          Order::Look(host) => {
            new.insert(host, true);
          }
          Order::Newest {
            ask,
            host,
            newest,
          } => {
            let before = self.agents.remove(&host).map(|agent| agent.entries);
            self.agents.insert(
              host.clone(),
              AgentLog {
                ask,
                entries: before.unwrap_or_default(),
                is_asked: false,
                newest,
              },
            );
            new.entry(host).or_insert(false);
          }
        }
        order = inbox.try_recv().ok();
      }
      self.follow(&new, is_all);
    }
  }

  /// Writes what waits for these hosts with a new look, for every host that had a problem, or for all.
  fn follow(&mut self, new: &BTreeMap<String, bool>, is_all: bool) {
    let settings = lock(&self.files.settings).clone();
    let Some(root) = settings.docs() else {
      *lock(&self.docs) = Docs::default();
      return;
    };
    let opened = Folder::open(root).and_then(|folder| {
      if self.swept != *root {
        folder.sweep()?;
        self.swept.clone_from(root);
      }
      Ok(())
    });
    if let Err(problem) = opened {
      self.swept = PathBuf::new();
      let mut docs = lock(&self.docs);
      if docs.problem.as_ref() != Some(&problem) {
        log::warn!("{}: {problem}", root.display());
        docs.problem = Some(problem);
      }
      return;
    }
    let is_back = lock(&self.docs).problem.take().is_some();
    let names: BTreeSet<&str> = settings.hosts().iter().map(|host| host.name().as_str()).collect();
    lock(&self.docs).hosts.retain(|name, _| names.contains(name.as_str()));
    self.agents.retain(|name, _| names.contains(name.as_str()));
    for host in settings.hosts() {
      let before = lock(&self.docs).hosts.get(host.name()).cloned();
      let news = new.get(host.name()).copied();
      let has_problem = before.as_ref().is_none_or(|docs| docs.problem.is_some());
      if !(is_all || is_back || news.is_some() || has_problem) {
        continue;
      }
      let after = self.sync(host, news == Some(true)).unwrap_or_else(|problem| HostDocs {
        problem: Some(problem),
        ..before.clone().unwrap_or_default()
      });
      if let Some(problem) = &after.problem
        && before.is_none_or(|before| before.problem.as_ref() != Some(problem))
      {
        log::warn!("the docs of {}: {problem}", host.name());
      }
      lock(&self.docs).hosts.insert(host.name().clone(), after);
    }
  }

  /// Writes what waits for one host.
  fn sync(&mut self, host: &Host, is_new: bool) -> Result<HostDocs, Problem> {
    let files = Arc::clone(&self.files);
    looks::begin(&files.store, host, false).map_err(unread)?;
    let looked = looks::load(&files.store, host).map_err(unread)?;
    files.with(host.name(), looked.shown().is_some(), |place| {
      let mut docs = HostDocs::default();
      match place.spot.clone()? {
        Spot::Nothing => return Ok(docs),
        Spot::Question(found) => {
          docs.question = Some(found);
          return Ok(docs);
        }
        Spot::Ready(path) => docs.folder = Some(path),
      }
      docs.copies = place.folder.copies(place.record);
      let at = looked.look().as_ref().map_or(0, Look::at);
      let written = place.folder.check(place.record).and_then(|()| {
        let facts = place
          .folder
          .write_facts(place.record, looked.shown().as_ref(), at, is_new);
        // A problem with one file does not stop the other.
        let log = self.write_log(place, is_new);
        facts.and(log)
      });
      docs.problem = written.err();
      Ok(docs)
    })
  }

  /// Writes the changes that wait for one host, and asks its agent for those that the log lacks.
  fn write_log(&mut self, place: &mut Place, is_new: bool) -> Result<(), Problem> {
    let (folder, host, store) = (place.folder, place.host, &self.files.store);
    let record = &mut *place.record;
    let has = folder.logged(record)?;
    let number = |series: &str| has.get(series).copied().unwrap_or_default();
    let is_written = |entry: &Entry| Id::parse(entry.id()).is_none_or(|id| id.number <= number(id.series));
    let mut waiting = store.changes(host.name()).map_err(unread)?;
    if is_new {
      // An hour later the file still has them, so no sync tool put an older one in its place.
      let written = waiting.extract_if(.., |(_, entry)| is_written(entry));
      let written: Vec<i64> = written.map(|(change, _)| change).collect();
      store.drop_changes(&written).map_err(unread)?;
    }
    let looked = looks::load(store, host).map_err(unread)?;
    if waiting.is_empty() && looked.number() > 0 && number(looked.series()) == 0 {
      looks::begin(store, host, true).map_err(unread)?;
      waiting = store.changes(host.name()).map_err(unread)?;
    }
    let mut entries: Vec<Entry> = waiting.into_iter().map(|(_, entry)| entry).collect();
    let agent = self
      .agents
      .get_mut(host.name())
      .filter(|_| host.source() == SourceType::Agent);
    if let Some(agent) = &agent {
      entries.extend(agent.entries.iter().cloned());
    }
    folder.write_log(record, &entries)?;
    let Some(agent) = agent else {
      return Ok(());
    };
    let came = std::mem::take(&mut agent.entries);
    if let Some(newest) = Id::parse(&agent.newest).filter(|newest| newest.series.starts_with('a')) {
      let came = came.iter().filter_map(|entry| Id::parse(entry.id()));
      let came = came.filter(|id| id.series == newest.series).map(|id| id.number).max();
      let last = came.unwrap_or_default().max(number(newest.series));
      if newest.number > last && !agent.is_asked {
        agent.is_asked = true;
        // Nobody listens when the connection ended, and the next one tells the newest again.
        let _ = agent.ask.send((last > 0).then(|| format!("{}-{last}", newest.series)));
      }
    }
    Ok(())
  }
}

fn unread(error: mako_store::Error) -> Problem {
  Problem::Other(error.to_string())
}
