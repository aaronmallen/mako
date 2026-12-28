//! Keeps the docs folder up to date, in a thread of its own, so that a slow share holds nothing else up.

use std::{
  collections::{BTreeMap, BTreeSet},
  path::PathBuf,
  sync::{
    Arc, Mutex,
    mpsc::{Receiver, RecvTimeoutError, Sender, channel},
  },
  time::Duration,
};

use mako_config::{Host, Settings, SourceType};
use mako_docs::{Folder, Id, Problem, Record, Spot};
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
  orders: Sender<Order>,
}

impl Keeper {
  pub fn start(settings: Arc<Mutex<Settings>>, store: Arc<Store>) -> std::io::Result<Self> {
    let docs = Arc::default();
    let (orders, inbox) = channel();
    let writer = Writer {
      agents: BTreeMap::new(),
      docs: Arc::clone(&docs),
      settings,
      store,
      swept: PathBuf::new(),
    };
    std::thread::Builder::new()
      .name("docs".into())
      .spawn(move || writer.run(&inbox))?;
    Ok(Self {
      docs,
      orders,
    })
  }

  pub fn docs(&self) -> Docs {
    lock(&self.docs).clone()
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

enum Order {
  All,
  Changes { entries: Vec<Entry>, host: String },
  Look(String),
  Newest { ask: Ask, host: String, newest: String },
}

struct Writer {
  agents: BTreeMap<String, AgentLog>,
  docs: Arc<Mutex<Docs>>,
  settings: Arc<Mutex<Settings>>,
  store: Arc<Store>,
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
    let settings = lock(&self.settings).clone();
    let Some(root) = settings.docs() else {
      *lock(&self.docs) = Docs::default();
      return;
    };
    let folder = match Folder::open(root).and_then(|folder| {
      if self.swept != *root {
        folder.sweep()?;
        self.swept.clone_from(root);
      }
      Ok(folder)
    }) {
      Ok(folder) => folder,
      Err(problem) => {
        self.swept = PathBuf::new();
        let mut docs = lock(&self.docs);
        if docs.problem.as_ref() != Some(&problem) {
          log::warn!("{}: {problem}", root.display());
          docs.problem = Some(problem);
        }
        return;
      }
    };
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
      let after = self
        .sync(&folder, settings.hosts(), host, news == Some(true))
        .unwrap_or_else(|problem| HostDocs {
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
  fn sync(&mut self, folder: &Folder, hosts: &[Host], host: &Host, is_new: bool) -> Result<HostDocs, Problem> {
    let unread = |error: mako_store::Error| Problem::Other(error.to_string());
    let record = |host: &Host| {
      let text = self.store.files(host.name())?;
      let record: Record = if text.is_empty() {
        Record::default()
      } else {
        serde_json::from_str(&text)?
      };
      Ok((text, record))
    };
    let (saved, mut record_now) = record(host).map_err(unread)?;
    let mut others = BTreeSet::new();
    for other in hosts.iter().filter(|other| other.name() != host.name()) {
      others.extend(record(other).map_err(unread)?.1.folder().clone());
    }
    looks::begin(&self.store, host, false).map_err(unread)?;
    let looked = looks::load(&self.store, host).map_err(unread)?;
    let before = record_now.clone();
    let spot = folder.find(&mut record_now, host.name(), &others, looked.shown().is_some());
    let written = match &spot {
      Ok(Spot::Ready(_)) => {
        let at = looked.look().as_ref().map_or(0, Look::at);
        let facts = folder.write_facts(&mut record_now, looked.shown().as_ref(), at, is_new);
        // A problem with one file does not stop the other.
        let log = self.write_log(folder, &mut record_now, host, is_new);
        facts.and(log)
      }
      _ => Ok(()),
    };
    // Also after a problem, since the folder can have a new name by then.
    if record_now != before {
      let text = serde_json::to_string(&record_now).map_err(|error| Problem::Other(error.to_string()))?;
      let is_kept = self.store.keep_files(host.name(), &saved, &text).map_err(unread)?;
      if !is_kept {
        // The user changed this host meanwhile, so what follows does the rest.
        log::debug!("{}: its docs changed while Mako wrote them", host.name());
      }
    }
    let mut docs = HostDocs::default();
    match spot? {
      Spot::Nothing => {}
      Spot::Question(found) => docs.question = Some(found),
      Spot::Ready(path) => {
        docs.copies = folder.copies(&record_now);
        docs.folder = Some(path);
      }
    }
    docs.problem = written.err();
    Ok(docs)
  }

  /// Writes the changes that wait for one host, and asks its agent for those that the log lacks.
  fn write_log(&mut self, folder: &Folder, record: &mut Record, host: &Host, is_new: bool) -> Result<(), Problem> {
    let unread = |error: mako_store::Error| Problem::Other(error.to_string());
    let has = folder.logged(record)?;
    let number = |series: &str| has.get(series).copied().unwrap_or_default();
    let is_written = |entry: &Entry| Id::parse(entry.id()).is_none_or(|id| id.number <= number(id.series));
    let mut waiting = self.store.changes(host.name()).map_err(unread)?;
    if is_new {
      // An hour later the file still has them, so no sync tool put an older one in its place.
      let written = waiting.extract_if(.., |(_, entry)| is_written(entry));
      let written: Vec<i64> = written.map(|(change, _)| change).collect();
      self.store.drop_changes(&written).map_err(unread)?;
    }
    let looked = looks::load(&self.store, host).map_err(unread)?;
    if waiting.is_empty() && looked.number() > 0 && number(looked.series()) == 0 {
      looks::begin(&self.store, host, true).map_err(unread)?;
      waiting = self.store.changes(host.name()).map_err(unread)?;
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
