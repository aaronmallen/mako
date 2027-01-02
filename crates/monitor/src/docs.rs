//! Keeps the docs folder up to date, in a thread of its own, so that a slow share holds nothing else up.

use std::{
  borrow::Cow,
  collections::{BTreeMap, BTreeSet},
  path::{Path, PathBuf},
  sync::{
    Arc, Mutex,
    mpsc::{Receiver, RecvTimeoutError, Sender, channel},
  },
  time::{Duration, Instant},
};

use mako_config::{Host, Settings, SourceType};
use mako_docs::{Change, Folder, Id, Noted, Notes, Page, Problem, Record, Saved, Spot, Stamp, notes};
use mako_model::{Entry, EntryKind, Line, Look};
use mako_store::Store;
use tokio::sync::mpsc::UnboundedSender;

use crate::{
  changes::{Guard, lock},
  looks,
};

/// How often Mako looks whether a folder that was gone is back, and tries again what failed.
const AGAIN: Duration = Duration::from_secs(15);

/// How long to wait before Mako asks an agent again that could not read its log.
const ASK_AGAIN: Duration = if cfg!(test) {
  Duration::from_millis(100)
} else {
  Duration::from_secs(300)
};

/// How many bytes of the log of one agent Mako holds in memory in each place: on their way to the thread that writes the
/// docs, as they wait for the folder, and as the log that has none.
pub(crate) const LOG_LIMIT: usize = if cfg!(test) { 64 * 1024 } else { 32 * 1024 * 1024 };

/// How long Mako goes without asking an agent for its whole log again. One that lies about its newest entry could make it
/// ask at each word.
const WHOLE_AGAIN: Duration = Duration::from_secs(3600);

/// The log of an agent, as far as this Mako knows it.
struct AgentLog {
  /// Where the agent answers, which tells it from the agent of another computer that takes the name of its host.
  address: String,
  /// When to ask again, after the agent could not read its log.
  again: Option<Instant>,
  ask: Ask,
  /// What came and is not in the docs yet.
  entries: Vec<Entry>,
  /// Why the agent could not read all of its log the last time.
  failure: Option<String>,
  fetched: Option<Fetched>,
  /// Whether it told of a newer entry while an answer was on its way.
  has_news: bool,
  /// Whether this Mako asked for what it lacks since it heard of the newest entry.
  is_asked: bool,
  /// Whether there was no room for more, so that what came after `entries` is lost and Mako has to ask for it again.
  is_full: bool,
  /// Whether the answer on its way is of no use, since the folder that has its first part is gone from the settings.
  is_late: bool,
  /// Whether an answer is on its way. The agent drops it for a new request, so there is one at a time.
  is_open: bool,
  /// Whether the answer on its way is to a request for the whole log since the docs have a number that is too high.
  is_whole: bool,
  /// The name of the newest entry, which is empty for an empty log.
  newest: String,
  /// How many bytes `entries` takes.
  size: usize,
  /// The request for the whole log, until what came is in the docs.
  whole: Option<Whole>,
  /// When the last answer to such a request ended.
  whole_at: Option<Instant>,
}

impl AgentLog {
  const fn new(address: String, ask: Ask) -> Self {
    Self {
      address,
      again: None,
      ask,
      entries: Vec::new(),
      failure: None,
      fetched: None,
      has_news: false,
      is_asked: false,
      is_full: false,
      is_late: false,
      is_open: false,
      is_whole: false,
      newest: String::new(),
      size: 0,
      whole: None,
      whole_at: None,
    }
  }

  /// Asks for the entries that come after those that Mako `has`, unless it did. It returns whether any are missing.
  ///
  /// A number that is higher than the newest one is false. Then it asks an agent that approved this Mako for all of them.
  fn ask_after(&mut self, has: &BTreeMap<String, u64>, is_approved: bool) -> bool {
    let newest = Id::parse(&self.newest).filter(|newest| newest.series.starts_with('a') && !newest.is_false());
    let last = newest.map_or(0, |newest| has.get(newest.series).copied().unwrap_or_default());
    if let Some(newest) = newest.filter(|newest| newest.number < last && is_approved)
      && !self.is_open
      && self.whole_at.is_none_or(|at| at.elapsed() >= WHOLE_AGAIN)
      && self.ask.send(None).is_ok()
    {
      self.whole = Some(Whole {
        had: last,
        newest: newest.to_string(),
      });
      (self.is_asked, self.is_full, self.is_open, self.is_whole) = (true, false, true, true);
      return true;
    }
    let Some(newest) = newest.filter(|newest| newest.number > last) else {
      self.failure = None;
      return false;
    };
    if self.is_full && !self.is_open {
      (self.is_asked, self.is_full) = (false, false);
    }
    if !self.is_asked && !self.is_open {
      // Nobody listens when the connection ended, and the next one tells the newest again.
      let after = (last > 0).then(|| format!("{}-{last}", newest.series));
      self.is_asked = self.ask.send(after).is_ok();
      self.is_open = self.is_asked;
    }
    true
  }

  /// Drops the part of the whole log that came, since the rest never will.
  fn drop_whole(&mut self) {
    if self.whole.take().is_some() {
      self.entries.clear();
      (self.is_full, self.size) = (false, 0);
    }
  }

  /// Starts the time in which Mako does not ask for the whole log again, if this was the answer to that.
  fn end_whole(&mut self) {
    if std::mem::take(&mut self.is_whole) {
      self.whole_at = Some(Instant::now());
    }
  }

  /// Takes a part of the answer.
  fn take(&mut self, entries: Vec<Entry>, failure: Option<String>, is_last: bool) {
    self.is_open &= !is_last;
    if self.is_late {
      self.is_late = !is_last;
      self.is_asked &= !is_last;
      return;
    }
    let fetched = self.fetched.get_or_insert_with(Fetched::default);
    for entry in entries {
      self.is_full |= !fits(self.size, &entry, LOG_LIMIT);
      if self.is_full {
        break;
      }
      fetched.from = if fetched.entries == 0 {
        entry.to()
      } else {
        fetched.from.min(entry.to())
      };
      fetched.to = fetched.to.max(entry.to());
      fetched.entries += 1;
      self.size += size(&entry);
      self.entries.push(entry);
    }
    fetched.is_done = is_last && !self.is_full;
    if is_last {
      self.end_whole();
      self.is_asked &= !std::mem::take(&mut self.has_news) || failure.is_some();
      self.again = failure.as_ref().map(|_| Instant::now() + ASK_AGAIN);
      self.failure = failure;
    }
  }
}

/// The log of an agent as far as it came, for a Mako with no docs folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentPage {
  pub came: Came,
  /// How many entries came so far.
  pub entries: usize,
  /// Tells this state of the log from others.
  pub mark: u64,
  /// What `log.md` would hold, or nothing when it is as it was at the mark that the caller knows.
  pub page: Option<Page>,
}

/// Asks an agent for the entries of its log after the one with this name, or for all.
type Ask = UnboundedSender<Option<String>>;

/// How much of the log of an agent is here.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Came {
  /// Up to the newest entry, also when the log is empty.
  All,
  /// The agent could not read on, for this reason. Mako asks again.
  Failed(String),
  /// Mako has no room in memory for more. A docs folder brings the rest.
  Full,
  /// Mako asked, and more is to come. When the connection ends, that is after the next one.
  #[default]
  Part,
  /// The agent said that this is all, but it has told of a newer entry.
  Short,
}

/// What the screens show about the docs folder.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Docs {
  pub hosts: BTreeMap<String, HostDocs>,
  pub lab: LabDocs,
  /// What concerns the whole folder. Then each host and the lab show what they had before.
  pub problem: Option<Problem>,
  /// What Mako did once the folder was back, for hosts that changed meanwhile. The user puts it away.
  pub returned: Option<Returned>,
}

/// How far Mako is with what it lacked of the log of an agent.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Fetched {
  pub entries: usize,
  /// The time of the oldest entry that came.
  pub from: i64,
  pub is_done: bool,
  /// The time of the newest entry that came.
  pub to: i64,
}

/// Finds the files of each host and of the lab. One at a time, so that a save and the thread that writes agree where
/// they are.
struct Files {
  /// Held by the one that gets the next turn, so that a round of reads cannot take turn after turn before a save.
  next: Mutex<()>,
  settings: Arc<Mutex<Settings>>,
  store: Arc<Store>,
  turn: Mutex<()>,
}

impl Files {
  /// Finds the docs folder.
  fn folder(&self) -> Result<Folder, Problem> {
    open(&lock(&self.settings).clone())
  }

  /// Reads a log, unless it is as it was at `seen`.
  fn log(&self, of: &LogOf, seen: Option<Stamp>, round: Option<&Round>) -> Result<Option<(Stamp, Page)>, Problem> {
    match of {
      LogOf::Host(host) => self.read(
        host,
        round,
        |folder, record| folder.log(record, seen),
        || Ok((seen != Some(Stamp::default())).then(Default::default)),
      ),
      LogOf::Lab => self.with_lab(|folder| folder.lab_log(seen)),
    }
  }

  /// Reads something of a host, or takes what stands for no docs.
  fn read<T>(
    &self,
    name: &str,
    round: Option<&Round>,
    read: impl FnOnce(&Folder, &Record) -> Result<T, Problem>,
    none: impl FnOnce() -> Result<T, Problem>,
  ) -> Result<T, Problem> {
    self.with(name, false, round, |place| match place.spot.clone() {
      Ok(Spot::Ready(_)) => read(place.folder, place.record),
      Ok(Spot::Nothing) => none(),
      Ok(Spot::Question(_)) => Err(Problem::Unanswered),
      // A folder that cannot take its new name can still be read.
      Err(problem) if place.record.folder().is_some() => read(place.folder, place.record).map_err(|_| problem),
      Err(problem) => Err(problem),
    })
  }

  fn record(&self, host: &Host) -> Result<(String, Record), Problem> {
    let text = self.store.files(host.name()).map_err(unread)?;
    let record = read_record(&text).map_err(|error| Problem::Other(error.to_string()))?;
    Ok((text, record))
  }

  /// Waits for a turn. Those that wait get it before the one that has it gets it again.
  fn turn(&self) -> Guard<'_, ()> {
    let _next = lock(&self.next);
    lock(&self.turn)
  }

  /// Does something with the docs of a host, after what waits for its folder. `makes` tells whether to make a folder.
  fn with<T>(
    &self,
    name: &str,
    makes: bool,
    round: Option<&Round>,
    act: impl FnOnce(&mut Place) -> Result<T, Problem>,
  ) -> Result<T, Problem> {
    let _turn = self.turn();
    let mut settings = round.map_or_else(
      || Cow::Owned(lock(&self.settings).clone()),
      |round| Cow::Borrowed(&round.settings),
    );
    let (host, (saved, mut record)) = loop {
      let host = settings.hosts().iter().find(|host| host.name() == name).cloned();
      let host = host.ok_or_else(|| Problem::Other(format!("There is no host named {name}.")))?;
      let record = self.record(&host)?;
      // When another computer took the name between the two reads, the record is of the other one.
      let now = lock(&self.settings);
      if *now == *settings {
        break (host, record);
      }
      settings = Cow::Owned(now.clone());
    };
    let mut folder = open(&settings)?;
    if let Some(round) = round {
      folder = folder.sharing(&round.folder);
    }
    let others = || {
      let mut others = BTreeSet::new();
      for other in settings.hosts().iter().filter(|other| other.name() != name) {
        others.extend(self.record(other)?.1.folder().clone());
      }
      Ok(others)
    };
    let before = record.clone();
    let spot = folder.find(&mut record, name, others, makes);
    let result = act(&mut Place {
      folder: &folder,
      host: &host,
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

  /// Does something with the log of the lab, which needs no host.
  fn with_lab<T>(&self, act: impl FnOnce(&Folder) -> Result<T, Problem>) -> Result<T, Problem> {
    let _turn = self.turn();
    act(&self.folder()?)
  }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostDocs {
  /// Why its agent could not read all of its own log, so that entries may be missing here.
  pub agent_failure: Option<String>,
  /// The names of second copies that a sync tool made.
  pub copies: Vec<String>,
  /// What came from its agent since Mako last asked.
  pub fetched: Option<Fetched>,
  /// The folder of this host, once there is one.
  pub folder: Option<PathBuf>,
  pub problem: Option<Problem>,
  /// Mako writes nothing until the user answers this.
  pub question: Option<Question>,
}

/// Tells the thread that writes the docs what to do. The thread ends with the last of these.
#[derive(Clone)]
pub struct Keeper {
  docs: Arc<Mutex<Docs>>,
  files: Arc<Files>,
  kept: Kept,
  orders: Sender<Order>,
  queued: Queued,
}

impl Keeper {
  pub fn start(settings: Arc<Mutex<Settings>>, store: Arc<Store>) -> std::io::Result<Self> {
    let (docs, kept, queued) = (Arc::default(), Kept::default(), Queued::default());
    let (orders, inbox) = channel();
    let files = Arc::new(Files {
      next: Mutex::new(()),
      settings,
      store,
      turn: Mutex::new(()),
    });
    let writer = Writer {
      agents: BTreeMap::new(),
      docs: Arc::clone(&docs),
      files: Arc::clone(&files),
      has_folder: false,
      is_wanted: false,
      kept: Arc::clone(&kept),
      known: None,
      mark: 0,
      queued: Arc::clone(&queued),
      swept: PathBuf::new(),
    };
    std::thread::Builder::new()
      .name("docs".into())
      .spawn(move || writer.run(&inbox))?;
    Ok(Self {
      docs,
      files,
      kept,
      orders,
      queued,
    })
  }

  /// The log of the agent of a host, as far as it came since `ask_agents`. There is none for another kind of host, for
  /// an agent that told of no log since Mako started, or with a docs folder.
  pub fn agent_log(&self, host: &str, seen: Option<u64>) -> Option<AgentPage> {
    let host = {
      let settings = lock(&self.files.settings);
      settings.hosts().iter().find(|known| known.name() == host)?.clone()
    };
    let (mut page, entries) = {
      let kept = lock(&self.kept);
      let log = kept.get(host.name()).filter(|log| log.address == *host.address())?;
      let page = AgentPage {
        came: log.came.clone(),
        entries: log.entries.len(),
        mark: log.mark,
        page: None,
      };
      (page, (seen != Some(log.mark)).then(|| log.entries.clone()))
    };
    page.page = entries.map(|entries| Page::of(&entries));
    (host.source() == SourceType::Agent).then_some(page)
  }

  /// Asks each agent for its log, now or once it connects, until there is a docs folder. A second call asks for nothing
  /// more.
  pub fn ask_agents(&self) {
    let _ = self.orders.send(Order::Ask);
  }

  pub fn docs(&self) -> Docs {
    lock(&self.docs).clone()
  }

  /// Notes the newest entry in the log of an agent, and how to ask for the entries after one.
  pub fn follow_agent(&self, host: &Host, newest: Option<String>, ask: Ask) {
    let _ = self.orders.send(Order::Newest {
      address: host.address().clone(),
      ask,
      host: host.name().clone(),
      newest: newest.unwrap_or_default(),
    });
  }

  /// Looks at every host again, after a change to the settings.
  pub fn follow_settings(&self) {
    let _ = self.orders.send(Order::All);
  }

  /// Drops what came from the agent of a host that had this name and is not in the docs yet, once the watch of that host
  /// ended.
  pub fn forget_agent(&self, host: &str) {
    let _ = self.orders.send(Order::Forget(host.into()));
  }

  /// Puts away what Mako did once the folder was back.
  pub fn forget_return(&self) {
    lock(&self.docs).returned = None;
  }

  /// Reads a log, unless it is as it was at `seen`.
  pub fn log(&self, of: &LogOf, seen: Option<Stamp>) -> Result<Option<(Stamp, Page)>, Problem> {
    let read = self.files.log(of, seen, None);
    self.tell_lab(of, &read);
    read
  }

  /// Reads the logs of all hosts and of the lab, except those that are as they were at `seen`. `take` gets each one as
  /// it is read, or nothing for one that did not change. A folder that is gone is one problem for all.
  pub fn logs(
    &self,
    seen: &BTreeMap<LogOf, Stamp>,
    mut take: impl FnMut(LogOf, Result<Option<(Stamp, Page)>, Problem>),
  ) -> Result<(), Problem> {
    let settings = lock(&self.files.settings).clone();
    let round = Round {
      folder: open(&settings)?.listed()?,
      settings,
    };
    let hosts = round
      .settings
      .hosts()
      .iter()
      .map(|host| LogOf::Host(host.name().clone()));
    for of in hosts.chain([LogOf::Lab]) {
      let stamp = seen.get(&of).copied();
      let mut read = self.files.log(&of, stamp, Some(&round));
      if read == Err(Problem::Gone) {
        // Somebody renamed the folder of this host since the list, or the whole docs folder is gone.
        self.files.folder()?;
        read = self.files.log(&of, stamp, None);
      }
      let is_there = |name: &String| {
        lock(&self.files.settings)
          .hosts()
          .iter()
          .any(|host| host.name() == name)
      };
      // The user can remove or rename a host during the round.
      if matches!(&of, LogOf::Host(name) if !is_there(name)) {
        continue;
      }
      self.tell_lab(&of, &read);
      take(of, read);
    }
    Ok(())
  }

  /// Keeps what came from the agent of a host that had this name, once its watch ended. It is the same computer still.
  pub fn move_agent(&self, name: &str, host: &Host) {
    let _ = self.orders.send(Order::Move {
      address: host.address().clone(),
      from: name.into(),
      to: host.name().clone(),
    });
  }

  /// Puts the words of the user in a log, unless somebody changed the same words meanwhile.
  pub fn note(&self, of: &LogOf, change: &Change) -> Result<Noted, Problem> {
    match of {
      LogOf::Host(host) => self.write(host, |place| place.folder.change_log(place.record, change)),
      LogOf::Lab => self.write_lab(|folder| folder.change_lab(change)),
    }
  }

  /// Reads the notes of a host. This waits for the disk or the share.
  pub fn notes(&self, host: &str) -> Result<Notes, Problem> {
    let read = |folder: &Folder, record: &Record| notes::read(&folder.path(record));
    self.files.read(host, None, read, || Ok(Notes::default()))
  }

  /// Saves the notes of a host, unless they changed since `before`. This makes the first file of a host that Mako never
  /// reached.
  pub fn save_notes(&self, host: &str, before: &Notes, text: &str) -> Result<Saved, Problem> {
    self.write(host, |place| place.folder.save_notes(place.record, before, text))
  }

  /// Keeps a text that the user did not choose in a file beside the one with this name. The lab has only its log.
  pub fn set_aside(&self, of: &LogOf, name: &str, text: &str) -> Result<String, Problem> {
    let now = mako_model::now();
    match of {
      LogOf::Host(host) => self.write(host, |place| place.folder.set_aside(place.record, name, text, now)),
      LogOf::Lab => self.write_lab(|folder| folder.set_lab_aside(text, now)),
    }
  }

  /// Writes entries that came from the log of an agent. `failure` says why the agent could not read on.
  pub fn take_changes(&self, host: &Host, mut entries: Vec<Entry>, failure: Option<String>, is_last: bool) {
    let mut size = entries.iter().map(size).sum();
    let is_cut = {
      let mut queued = lock(&self.queued);
      let queue = queued.entry(host.name().clone()).or_default();
      let is_cut = queue.size > 0 && queue.size.saturating_add(size) > LOG_LIMIT;
      if is_cut {
        // The thread knows already that it misses something.
        if std::mem::replace(&mut queue.is_cut, true) && !is_last {
          return;
        }
        (entries, size) = (Vec::new(), 0);
      }
      queue.size += size;
      is_cut
    };
    let _ = self.orders.send(Order::Changes {
      address: host.address().clone(),
      entries,
      failure,
      host: host.name().clone(),
      is_cut,
      is_last,
      size,
    });
  }

  /// Writes what a new look at this host found.
  pub fn take_look(&self, host: &str) {
    let _ = self.orders.send(Order::Look(host.into()));
  }

  /// Lets the thread look at the log of the lab after a read that failed. A screen reads again and again, so only news
  /// goes there.
  fn tell_lab<T>(&self, of: &LogOf, read: &Result<T, Problem>) {
    if let (LogOf::Lab, Err(problem)) = (of, read)
      && lock(&self.docs).lab.problem.as_ref() != Some(problem)
    {
      let _ = self.orders.send(Order::Lab);
    }
  }

  /// Writes something of the user in the folder of a host.
  fn write<T>(&self, host: &str, write: impl FnOnce(&Place) -> Result<T, Problem>) -> Result<T, Problem> {
    let result = self.files.with(host, true, None, |place| {
      place.check_ready()?;
      place.folder.check(place.record)?;
      write(place)
    });
    // The other files of a new folder follow, and the screens learn where it is.
    let _ = self.orders.send(Order::Host(host.into()));
    result
  }

  /// Writes something of the user for the lab.
  fn write_lab<T>(&self, write: impl FnOnce(&Folder) -> Result<T, Problem>) -> Result<T, Problem> {
    let result = self.files.with_lab(write);
    let _ = self.orders.send(Order::Lab);
    result
  }
}

/// The logs of agents by the names of their hosts, for as long as there is no docs folder.
type Kept = Arc<Mutex<BTreeMap<String, KeptLog>>>;

/// The log of an agent that goes in no file.
#[derive(Default)]
struct KeptLog {
  address: String,
  came: Came,
  /// The oldest first. A screen that reads them holds them for as long as it takes, and nothing waits for it.
  entries: Arc<Vec<Entry>>,
  /// The number of the newest entry of each series.
  has: BTreeMap<String, u64>,
  /// Whether there was no room for the entries that come next.
  is_full: bool,
  mark: u64,
  /// How many bytes `entries` takes.
  size: usize,
}

/// How the log of the lab does.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LabDocs {
  /// The names of second copies that a sync tool made.
  pub copies: Vec<String>,
  pub problem: Option<Problem>,
}

/// What led to a question about docs that were there before.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Lead {
  /// The user added the host.
  Added,
  /// The host is the computer that Mako runs on.
  Local,
  /// The user picked a folder that holds them.
  Picked,
  /// The user gave the host this name.
  Renamed,
}

/// Whose change log this is. A host can have any name, `lab` too, so no name stands for the lab.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum LogOf {
  Host(String),
  Lab,
}

enum Order {
  All,
  Ask,
  Changes {
    address: String,
    entries: Vec<Entry>,
    failure: Option<String>,
    host: String,
    /// Whether there was no room for these entries, so that they are lost.
    is_cut: bool,
    is_last: bool,
    /// How many bytes they take in the queue.
    size: usize,
  },
  Forget(String),
  Host(String),
  Lab,
  Look(String),
  Move {
    address: String,
    from: String,
    to: String,
  },
  Newest {
    address: String,
    ask: Ask,
    host: String,
    newest: String,
  },
}

/// The docs of one host.
struct Place<'a> {
  folder: &'a Folder,
  host: &'a Host,
  record: &'a mut Record,
  spot: Result<Spot, Problem>,
}

impl Place<'_> {
  fn check_ready(&self) -> Result<(), Problem> {
    match self.spot.clone()? {
      Spot::Nothing => Err(Problem::Gone),
      Spot::Question(_) => Err(Problem::Unanswered),
      Spot::Ready(_) => Ok(()),
    }
  }
}

/// Docs under the name of a host that this Mako did not put there. Only the user knows whether they are of this host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Question {
  pub folder: String,
  pub lead: Lead,
}

/// What is on its way from the agent of a host to the thread that writes the docs.
#[derive(Default)]
struct Queue {
  /// Whether something was left out that the thread has not heard of.
  is_cut: bool,
  /// How many bytes the entries take.
  size: usize,
}

/// By the names of the hosts.
type Queued = Arc<Mutex<BTreeMap<String, Queue>>>;

/// The hosts that changed while the docs folder was gone, by the names from before.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Returned {
  pub removed: Vec<String>,
  pub renamed: Vec<String>,
}

/// What the reads of one round share.
struct Round {
  /// The docs folder, which was listed at the start.
  folder: Folder,
  /// The settings from the start. They can be old by the time of a read, which looks at that.
  settings: Settings,
}

/// A request for the whole log of an agent, since the docs had a number that is too high.
#[derive(Clone)]
struct Whole {
  /// That number.
  had: u64,
  /// The name of the newest entry of the agent.
  newest: String,
}

impl Whole {
  /// The newest entry of the agent, if these are its log and the docs had a later one. Another Mako can have written an
  /// entry to the docs before this one heard of it.
  fn corrects(&self, entries: &[Entry], is_cut: bool) -> Option<Id<'_>> {
    let newest = Id::parse(&self.newest)?;
    let ids = entries.iter().filter_map(|entry| Id::parse(entry.id()));
    let last = ids.filter(|id| id.series == newest.series).map(|id| id.number).max();
    let last = last.unwrap_or_default();
    (self.had > last.max(newest.number) && (is_cut || last >= newest.number)).then_some(newest)
  }
}

struct Writer {
  agents: BTreeMap<String, AgentLog>,
  docs: Arc<Mutex<Docs>>,
  files: Arc<Files>,
  /// Whether the settings had a docs folder the last time, also one that is gone.
  has_folder: bool,
  /// Whether somebody wants the logs of the agents with no docs folder.
  is_wanted: bool,
  kept: Kept,
  /// The folder and the hosts of the last time that the folder was there.
  known: Option<(PathBuf, BTreeSet<String>)>,
  /// The last mark that a kept log got.
  mark: u64,
  queued: Queued,
  /// The folder that has nothing left from a Mako that stopped in the middle.
  swept: PathBuf,
}

impl Writer {
  /// Lets the entries that were in no file go into the new folder.
  fn enter_folder(&mut self) {
    for (name, log) in std::mem::take(&mut *lock(&self.kept)) {
      if let Some(agent) = self.agents.get_mut(&name).filter(|agent| agent.address == log.address) {
        agent.entries.splice(..0, Arc::unwrap_or_clone(log.entries));
        agent.size += log.size;
      }
    }
  }

  /// Writes what waits for these hosts with a new look, for every host that had a problem, or for all. Then it looks how
  /// the log of the lab does, when there is news of that or of a host.
  fn follow(&mut self, new: &BTreeMap<String, bool>, is_all: bool, is_lab: bool) {
    let settings = lock(&self.files.settings).clone();
    let Some(root) = settings.docs() else {
      self.known = None;
      *lock(&self.docs) = Docs::default();
      if std::mem::take(&mut self.has_folder) {
        self.leave_folder();
      }
      if self.is_wanted {
        self.keep_logs(&settings);
      }
      return;
    };
    self.is_wanted = false;
    if !std::mem::replace(&mut self.has_folder, true) {
      self.enter_folder();
    }
    let is_back = lock(&self.docs).problem.is_some();
    let names: BTreeSet<String> = settings.hosts().iter().map(|host| host.name().clone()).collect();
    let known = self.known.clone().filter(|(known, _)| known == root);
    if known.is_none() {
      // Another folder has numbers of its own.
      for agent in self.agents.values_mut() {
        (agent.is_whole, agent.whole_at) = (false, None);
      }
    }
    let known = known.map(|(_, names)| names);
    let opened = open(&settings).and_then(|folder| {
      if self.swept != *root {
        folder.sweep()?;
        self.swept.clone_from(root);
      }
      // Until this works, the names and the folders of before stay, so that the next try can tell the same.
      match &known {
        Some(known) if is_back => self.returned(&settings, known, &names),
        _ => Ok(Returned::default()),
      }
    });
    let returned = match opened {
      Err(problem) => {
        self.swept = PathBuf::new();
        let mut docs = lock(&self.docs);
        if docs.problem.as_ref() != Some(&problem) {
          log::warn!("{}: {problem}", root.display());
          docs.problem = Some(problem);
        }
        return;
      }
      Ok(returned) => returned,
    };
    self.known = Some((root.clone(), names.clone()));
    {
      let mut docs = lock(&self.docs);
      docs.problem = None;
      if returned != Returned::default() {
        docs.returned = Some(returned);
      }
    }
    lock(&self.docs).hosts.retain(|name, _| names.contains(name));
    for host in settings.hosts() {
      let before = lock(&self.docs).hosts.get(host.name()).cloned();
      let news = new.get(host.name()).copied();
      let has_problem = before.as_ref().is_none_or(|docs| docs.problem.is_some());
      if !(is_all || is_back || news.is_some() || has_problem) {
        continue;
      }
      let mut after = self.sync(host, news == Some(true)).unwrap_or_else(|problem| HostDocs {
        problem: Some(problem),
        ..before.clone().unwrap_or_default()
      });
      let agent = self
        .agents
        .get(host.name())
        .filter(|agent| agent.address == *host.address());
      after.agent_failure = agent.and_then(|agent| agent.failure.clone());
      after.fetched = agent.and_then(|agent| agent.fetched);
      if let Some(question) = &mut after.question {
        let asked = before.as_ref().and_then(|before| before.question.as_ref());
        // A host that had docs a moment ago is a new one now, when the user removed the old one and added it again.
        let had_docs = before.as_ref().is_some_and(|before| before.folder.is_some());
        let known = known.as_ref().map(|known| {
          let known = known.iter().filter(|name| !had_docs || *name != host.name());
          known.cloned().collect::<BTreeSet<_>>()
        });
        question.lead = asked.map_or_else(|| lead(host, known.as_ref(), &names), |asked| asked.lead);
      }
      if let Some(problem) = &after.problem
        && before.is_none_or(|before| before.problem.as_ref() != Some(problem))
      {
        log::warn!("the docs of {}: {problem}", host.name());
      }
      lock(&self.docs).hosts.insert(host.name().clone(), after);
    }
    let before = lock(&self.docs).lab.clone();
    if is_all || is_back || is_lab || !new.is_empty() || before.problem.is_some() {
      self.follow_lab(before);
    }
  }

  fn follow_lab(&self, before: LabDocs) {
    let after = self.files.with_lab(|folder| {
      Ok(LabDocs {
        copies: folder.lab_copies(),
        problem: folder.check_lab().and_then(|()| folder.lab_log(None)).err(),
      })
    });
    let old = before.problem.clone();
    let after = after.unwrap_or_else(|problem| LabDocs {
      problem: Some(problem),
      ..before
    });
    if let Some(problem) = &after.problem
      && old.as_ref() != Some(problem)
    {
      log::warn!("the docs of the lab: {problem}");
    }
    lock(&self.docs).lab = after;
  }

  /// Keeps what came from the agents, and asks for what is missing.
  fn keep_logs(&mut self, settings: &Settings) {
    let mut kept = lock(&self.kept);
    for (name, agent) in &mut self.agents {
      let mut log = kept
        .remove(name)
        .filter(|log| log.address == agent.address)
        .unwrap_or_default();
      let before = (log.entries.len(), log.came.clone());
      for entry in agent.entries.drain(..) {
        let Some(id) = Id::parse(entry.id()) else {
          continue;
        };
        if id.number <= log.has.get(id.series).copied().unwrap_or_default() {
          continue;
        }
        log.is_full |= !fits(log.size, &entry, LOG_LIMIT);
        if log.is_full {
          break;
        }
        log.has.insert(id.series.to_owned(), id.number);
        log.size += size(&entry);
        Arc::make_mut(&mut log.entries).push(entry);
      }
      agent.size = 0;
      // What comes after a gap is of no use, now or for a folder that the user chooses later.
      agent.is_full |= log.is_full;
      let mut hosts = settings.hosts().iter();
      let is_approved = hosts.any(|host| host.name() == name && host.approval().is_some());
      let is_missing = log.is_full || agent.ask_after(&log.has, is_approved);
      if let Some(whole) = agent.whole.take()
        && let Some(newest) = Id::parse(&whole.newest)
      {
        // Nobody wrote here, so all of that series can come anew.
        let is_other = |entry: &Entry| Id::parse(entry.id()).is_none_or(|id| id.series != newest.series);
        Arc::make_mut(&mut log.entries).retain(is_other);
        log.has.remove(newest.series);
        log.size = log.entries.iter().map(size).sum();
      }
      log.came = match &agent.failure {
        _ if log.is_full => Came::Full,
        _ if !is_missing => Came::All,
        Some(failure) => Came::Failed(failure.clone()),
        None if agent.is_asked && !agent.is_open => Came::Short,
        None => Came::Part,
      };
      if log.mark == 0 || before != (log.entries.len(), log.came.clone()) {
        self.mark += 1;
        log.mark = self.mark;
      }
      log.address.clone_from(&agent.address);
      kept.insert(name.clone(), log);
    }
  }

  /// Forgets what is in the files of the folder that the user stopped using, so that a new request gets all.
  fn leave_folder(&mut self) {
    for agent in self.agents.values_mut() {
      agent.again = None;
      agent.entries.clear();
      agent.failure = None;
      agent.fetched = None;
      agent.is_asked = false;
      agent.is_full = false;
      agent.is_late = agent.is_open;
      agent.size = 0;
      (agent.is_whole, agent.whole, agent.whole_at) = (false, None, None);
    }
  }

  /// Tells the hosts that were renamed from those that were removed while the folder was gone. A host that has the
  /// folder of an old name is that host.
  fn returned(
    &self,
    settings: &Settings,
    known: &BTreeSet<String>,
    names: &BTreeSet<String>,
  ) -> Result<Returned, Problem> {
    let mut folders = BTreeSet::new();
    for new in settings.hosts().iter().filter(|host| !known.contains(host.name())) {
      folders.extend(self.files.record(new)?.1.folder().clone());
    }
    let mut returned = Returned::default();
    for name in known.difference(names) {
      let docs = lock(&self.docs).hosts.get(name).and_then(|docs| docs.folder.clone());
      let folder = docs.as_deref().and_then(Path::file_name).and_then(|name| name.to_str());
      // A host that had no docs yet has none to rename or to leave.
      match folder {
        Some(folder) if folders.contains(folder) => returned.renamed.push(name.clone()),
        Some(_) => returned.removed.push(name.clone()),
        None => {}
      }
    }
    Ok(returned)
  }

  fn run(mut self, inbox: &Receiver<Order>) {
    self.follow(&BTreeMap::new(), true, false);
    loop {
      // The hosts with news, and whether that is a look.
      let (mut new, mut is_all, mut is_lab) = (BTreeMap::new(), false, false);
      let again = self.agents.values().filter_map(|agent| agent.again).min();
      let wait = again.map_or(AGAIN, |again| {
        AGAIN.min(again.saturating_duration_since(Instant::now()))
      });
      let mut order = match inbox.recv_timeout(wait) {
        Err(RecvTimeoutError::Disconnected) => return,
        Err(RecvTimeoutError::Timeout) => None,
        Ok(order) => Some(order),
      };
      while let Some(next) = order {
        match next {
          Order::All => is_all = true,
          Order::Ask => self.is_wanted = true,
          Order::Changes {
            address,
            entries,
            failure,
            host,
            is_cut,
            is_last,
            size,
          } => {
            if let Some(queue) = lock(&self.queued).get_mut(&host) {
              queue.size -= size;
              queue.is_cut &= !is_cut;
            }
            if let Some(agent) = self.agents.get_mut(&host).filter(|agent| agent.address == address) {
              agent.is_full |= is_cut;
              agent.take(entries, failure, is_last);
            }
            new.entry(host).or_insert(false);
          }
          Order::Forget(host) => {
            self.agents.remove(&host);
            lock(&self.kept).remove(&host);
          }
          Order::Host(host) => {
            new.entry(host).or_insert(false);
          }
          Order::Lab => is_lab = true,
          Order::Look(host) => {
            new.insert(host, true);
          }
          Order::Move {
            address,
            from,
            to,
          } => {
            let mut kept = lock(&self.kept);
            if let Some(mut log) = kept.remove(&from) {
              log.address.clone_from(&address);
              kept.insert(to.clone(), log);
            }
            if let Some(mut agent) = self.agents.remove(&from) {
              agent.address = address;
              self.agents.insert(to.clone(), agent);
            }
            new.entry(to).or_insert(false);
          }
          Order::Newest {
            address,
            ask,
            host,
            newest,
          } => {
            let before = self.agents.remove(&host).filter(|agent| agent.address == address);
            let mut agent = before.unwrap_or_else(|| AgentLog::new(address, ask.clone()));
            let is_same = agent.ask.same_channel(&ask);
            if agent.is_open && (agent.has_news || !is_same) {
              agent.drop_whole();
              if is_same {
                // Else an agent that never ends its answer could make Mako ask at each word.
                agent.end_whole();
              }
            }
            if !is_same {
              agent.is_whole = false;
              (agent.has_news, agent.is_late, agent.is_open) = (false, false, false);
            }
            // The first agents with a log say nothing when they cannot read it, so the second news ends the wait.
            if agent.is_open && !agent.has_news {
              agent.has_news = true;
            } else {
              (agent.has_news, agent.is_open) = (false, false);
              (agent.fetched, agent.is_asked) = (None, false);
            }
            (agent.again, agent.ask, agent.newest) = (None, ask, newest);
            self.agents.insert(host.clone(), agent);
            new.entry(host).or_insert(false);
          }
        }
        order = inbox.try_recv().ok();
      }
      let now = Instant::now();
      for (host, agent) in &mut self.agents {
        if agent.again.take_if(|again| *again <= now).is_some() {
          agent.is_asked = false;
          new.entry(host.clone()).or_insert(false);
        }
      }
      self.follow(&new, is_all, is_lab);
    }
  }

  /// Writes what waits for one host.
  fn sync(&mut self, host: &Host, is_new: bool) -> Result<HostDocs, Problem> {
    let files = Arc::clone(&self.files);
    looks::begin(&files.store, host, false).map_err(unread)?;
    let looked = looks::load(&files.store, host).map_err(unread)?;
    files.with(host.name(), looked.shown().is_some(), None, |place| {
      let mut docs = HostDocs::default();
      match place.spot.clone()? {
        Spot::Nothing => return Ok(docs),
        Spot::Question(found) => {
          docs.question = Some(Question {
            folder: found,
            lead: Lead::Picked,
          });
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
      .filter(|agent| host.source() == SourceType::Agent && agent.address == *host.address());
    // Only the whole log tells which entries are missing.
    let Some(agent) = agent.filter(|agent| agent.whole.is_none() || !agent.is_open) else {
      return folder.write_log(record, &entries);
    };
    let mut has = has;
    if let Some(whole) = agent.whole.clone() {
      let is_cut = agent.is_full || agent.failure.is_some();
      if let Some(newest) = whole.corrects(&agent.entries, is_cut) {
        entries.extend(agent.entries.iter().cloned());
        folder.write_whole_log(record, &entries, newest)?;
        log::info!("{}: its log had entries that its agent does not have", host.name());
      } else {
        folder.write_log(record, &entries)?;
      }
      let is_full = agent.is_full;
      agent.drop_whole();
      agent.is_full = is_full;
      has = folder.logged(record)?;
    } else {
      entries.extend(agent.entries.iter().cloned());
      folder.write_log(record, &entries)?;
    }
    agent.size = 0;
    for entry in std::mem::take(&mut agent.entries) {
      if let Some(id) = Id::parse(entry.id()) {
        let last = has.entry(id.series.to_owned()).or_default();
        *last = id.number.max(*last);
      }
    }
    agent.ask_after(&has, host.approval().is_some());
    Ok(())
  }
}

/// Reads what Mako remembers about the docs of a host. With no text there are none yet.
pub fn read_record(text: &str) -> Result<Record, serde_json::Error> {
  if text.is_empty() {
    Ok(Record::default())
  } else {
    serde_json::from_str(text)
  }
}

/// Whether an entry still has room beside those that take `used` bytes. The first one always does.
fn fits(used: usize, entry: &Entry, limit: usize) -> bool {
  used == 0 || used.saturating_add(size(entry)) <= limit
}

/// What led to docs under the name of this host. `known` holds the hosts of before, when the folder is still the same.
fn lead(host: &Host, known: Option<&BTreeSet<String>>, names: &BTreeSet<String>) -> Lead {
  match known {
    _ if host.source() == SourceType::Local => Lead::Local,
    Some(known) if known.contains(host.name()) => Lead::Picked,
    Some(known) if known.is_subset(names) => Lead::Added,
    Some(_) => Lead::Renamed,
    None => Lead::Picked,
  }
}

/// Finds the docs folder, and where links in it may lead.
fn open(settings: &Settings) -> Result<Folder, Problem> {
  let folder = Folder::open(settings.docs().as_deref().ok_or(Problem::Gone)?)?;
  Ok(folder.with_links(settings.docs_links()))
}

/// How many bytes an entry takes, or nearly so.
fn size(entry: &Entry) -> usize {
  let lines = entry.lines().iter().chain(entry.others());
  let lines: usize = lines.map(|line| size_of::<Line>() + line.text().len()).sum();
  let parts = match entry.kind() {
    EntryKind::Known(parts) => parts.iter().map(|part| size_of::<String>() + part.len()).sum(),
    EntryKind::Changes | EntryKind::Off | EntryKind::Started => 0,
  };
  size_of::<Entry>() + entry.id().len() + lines + parts
}

fn unread(error: mako_store::Error) -> Problem {
  Problem::Other(error.to_string())
}

#[cfg(test)]
mod tests {
  use super::*;

  mod agent_log {
    use super::*;

    mod ask_after {
      use pretty_assertions::assert_eq;
      use tokio::sync::mpsc::unbounded_channel;

      use super::*;

      #[test]
      fn it_asks_for_the_whole_log_once_while_a_number_is_too_high() {
        let (ask, mut requests) = unbounded_channel();
        let mut log = AgentLog::new("127.0.0.1:1".into(), ask);
        let has = [("a1".to_owned(), 9)].into();
        log.newest = "a1-3".into();
        assert!(!log.ask_after(&has, false));
        assert!(requests.try_recv().is_err());
        assert!(log.ask_after(&has, true));
        assert_eq!(requests.try_recv(), Ok(None));
        // An agent can tell of a low number again and again, whatever it sends.
        for newest in ["a1-2", "a1-1", "a1-3"] {
          log.take(Vec::new(), None, true);
          log.drop_whole();
          log.newest = newest.into();
          assert!(!log.ask_after(&has, true));
        }
        // A new series is a new log.
        log.is_asked = false;
        log.newest = "a2-1".into();
        assert!(log.ask_after(&has, true));
        assert_eq!(requests.try_recv(), Ok(None));
        assert!(requests.try_recv().is_err());
      }
    }

    mod take {
      use mako_model::Sign;
      use pretty_assertions::assert_eq;
      use tokio::sync::mpsc::unbounded_channel;

      use super::*;

      #[test]
      fn it_is_done_only_once_it_had_room_for_all() {
        // Six of these fit, and not seven.
        let text = "x".repeat(LOG_LIMIT * 3 / 20);
        let entry = |number: i64| {
          Entry::new(EntryKind::Changes, number, number)
            .with_id(format!("a1-{number}"))
            .with_lines(vec![Line::new(Sign::Came, text.clone())])
        };
        let (ask, mut requests) = unbounded_channel();
        let mut log = AgentLog::new("127.0.0.1:1".into(), ask);
        log.newest = "a1-8".into();
        assert!(log.ask_after(&BTreeMap::new(), false));
        assert_eq!(requests.try_recv(), Ok(None));
        log.take((1..=8).map(entry).collect(), None, true);
        let part = Fetched {
          entries: 6,
          from: 1,
          is_done: false,
          to: 6,
        };
        assert_eq!(log.fetched, Some(part));

        // The docs have them now.
        log.entries.clear();
        log.size = 0;
        assert!(log.ask_after(&[("a1".to_owned(), 6)].into(), false));
        assert_eq!(requests.try_recv(), Ok(Some("a1-6".into())));
        log.take((7..=8).map(entry).collect(), None, true);
        let all = Fetched {
          entries: 8,
          is_done: true,
          to: 8,
          ..part
        };
        assert_eq!(log.fetched, Some(all));
      }
    }
  }

  mod files {
    use super::*;

    mod turn {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_goes_to_the_one_that_waits_first() {
        let folder = tempfile::tempdir().unwrap();
        let files = Files {
          next: Mutex::new(()),
          settings: Arc::default(),
          store: Arc::new(Store::open(&folder.path().join("mako.db")).unwrap()),
          turn: Mutex::new(()),
        };
        let order = Mutex::new(Vec::new());
        let (tell, told) = channel();
        std::thread::scope(|scope| {
          let turn = files.turn();
          scope.spawn(|| {
            // This is what `turn` does, and the test has to know when it is halfway.
            let next = lock(&files.next);
            tell.send(()).unwrap();
            let _turn = lock(&files.turn);
            lock(&order).push("save");
            drop(next);
          });
          told.recv().unwrap();
          drop(turn);
          let _turn = files.turn();
          lock(&order).push("round");
        });
        assert_eq!(*lock(&order), ["save", "round"]);
      }
    }
  }
}
