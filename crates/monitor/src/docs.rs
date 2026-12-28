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

use mako_config::{Host, Settings};
use mako_docs::{Folder, Problem, Record, Spot};
use mako_model::Look;
use mako_store::Store;

use crate::{looks, monitor::lock};

/// How often Mako looks whether a folder that was gone is back, and tries again what failed.
const AGAIN: Duration = Duration::from_secs(15);

/// What the screens show about the docs folder.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Docs {
  pub hosts: BTreeMap<String, HostDocs>,
  /// What concerns the whole folder. Then each host shows what it had before.
  pub problem: Option<Problem>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostDocs {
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

  /// Looks at every host again, after a change to the settings.
  pub fn follow_settings(&self) {
    let _ = self.orders.send(Order::All);
  }

  /// Writes what a new look at this host found.
  pub fn take_look(&self, host: &str) {
    let _ = self.orders.send(Order::Look(host.into()));
  }
}

enum Order {
  All,
  Look(String),
}

struct Writer {
  docs: Arc<Mutex<Docs>>,
  settings: Arc<Mutex<Settings>>,
  store: Arc<Store>,
  /// The folder that has nothing left from a Mako that stopped in the middle.
  swept: PathBuf,
}

impl Writer {
  fn run(mut self, inbox: &Receiver<Order>) {
    self.follow(&BTreeSet::new(), true);
    loop {
      let (mut new, mut is_all) = (BTreeSet::new(), false);
      let mut order = match inbox.recv_timeout(AGAIN) {
        Err(RecvTimeoutError::Disconnected) => return,
        Err(RecvTimeoutError::Timeout) => None,
        Ok(order) => Some(order),
      };
      while let Some(next) = order {
        match next {
          Order::All => is_all = true,
          Order::Look(host) => {
            new.insert(host);
          }
        }
        order = inbox.try_recv().ok();
      }
      self.follow(&new, is_all);
    }
  }

  /// Writes what waits for these hosts with a new look, for every host that had a problem, or for all.
  fn follow(&mut self, new: &BTreeSet<String>, is_all: bool) {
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
    for host in settings.hosts() {
      let before = lock(&self.docs).hosts.get(host.name()).cloned();
      let is_new = new.contains(host.name());
      let has_problem = before.as_ref().is_none_or(|docs| docs.problem.is_some());
      if !(is_all || is_back || is_new || has_problem) {
        continue;
      }
      let after = self
        .sync(&folder, settings.hosts(), host, is_new)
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
  fn sync(&self, folder: &Folder, hosts: &[Host], host: &Host, is_new: bool) -> Result<HostDocs, Problem> {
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
    let looked = looks::load(&self.store, host).map_err(unread)?;
    let before = record_now.clone();
    let spot = folder.find(&mut record_now, host.name(), &others, looked.shown().is_some());
    let written = match &spot {
      Ok(Spot::Ready(_)) => {
        let at = looked.look().as_ref().map_or(0, Look::at);
        folder.write_facts(&mut record_now, looked.shown().as_ref(), at, is_new)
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
      Spot::Ready(path) => docs.folder = Some(path),
    }
    docs.problem = written.err();
    Ok(docs)
  }
}
