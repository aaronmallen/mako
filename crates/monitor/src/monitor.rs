use std::{
  collections::BTreeMap,
  path::PathBuf,
  sync::{
    Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError,
    atomic::{AtomicBool, Ordering},
  },
  time::{Duration, Instant},
};

use mako_config::{
  DocsTab, File, Gem, Host, KeyError, Keyring, Layout, LeftApproval, LeftReason, Panel, Remembering, Settings,
  SourceType, SystemKeyring, Themes,
};
use mako_docs::{Answer, Noted, Notes, Page, Problem, Saved, Stamp};
use mako_model::{Averager, Cause, Key, KnownAgent, Look, Reading};
use mako_sources::{Approval as Heard, AskKey, Event, KeyMissing, Looks, MOST_EVENTS, Source, Stop};
use mako_store::{Change, Store};
use tokio::{
  runtime::Runtime,
  sync::{mpsc, watch},
  task::JoinHandle,
};
use zeroize::Zeroizing;

use crate::{
  AgentPage, Approval, Docs, HostState, LIVE_WINDOW_MS, LogOf, NoOrder, Offering, SeenApproval, Status, Watcher,
  Windows,
  changes::{Guard, lock},
  docs::{Keeper, read_record},
  give_up::{PATIENCE, Telling, left_behind},
  looks,
  petition::Petitions,
  watcher::{self, Start},
};

/// How long Mako uses the key of this Mako that it read, before it reads it again.
const KEY_TIME: Duration = Duration::from_secs(10 * 60);
const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);

/// Which computer a host is after its address or its source changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Computer {
  /// Another one, which starts new docs.
  New,
  /// The one that it was, so its docs go on.
  Same,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("Another Mako is open. Close every other Mako, also one with other settings, then try again.")]
  AnotherWindow,
  #[error("The approval of {0} is not as it was a moment ago.")]
  ApprovalChanged(String),
  #[error("{0} has no lost approval.")]
  ApprovalNotLost(String),
  #[error("{0} shows another certificate now. Look at it again.")]
  CertificateMoved(String),
  #[error(transparent)]
  Configuration(#[from] mako_config::Error),
  #[error("{0}")]
  Import(String),
  #[error("Another Mako imports a setup right now. Wait a moment, then open Mako again.")]
  Importing,
  #[error("{0}")]
  Io(#[from] std::io::Error),
  #[error("{cause} Mako also could not put the old settings back, so look at this host after a restart: {lost}")]
  SettingsLost {
    cause: Box<Error>,
    lost: mako_config::Error,
  },
  #[error(transparent)]
  Store(#[from] mako_store::Error),
  #[error("{0}")]
  Token(String),
  #[error("{cause} Mako also lost the old token, so edit this host and paste it again: {lost}")]
  TokenLost {
    cause: Box<Error>,
    lost: mako_config::Error,
  },
}

/// A key that Mako made in TrueNAS and does not use.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct LeftKey {
  pub address: String,
  pub name: String,
}

impl LeftKey {
  /// The key that a host uses, if Mako made it.
  pub fn of(host: &Host) -> Option<Self> {
    host.key_name().clone().map(|name| Self {
      address: host.address().clone(),
      name,
    })
  }
}

/// Watches the hosts in the settings until it is dropped.
///
/// Its methods read and write files, the database and the keyring, so a window calls all but `hosts`, `settings` and
/// `show` from a background thread.
pub struct Monitor {
  /// Held while a host is added, edited, removed or trusted, so that those run one at a time.
  changes: Mutex<()>,
  collecting: AtomicBool,
  /// Held around `changes` by an edit that changes only how a host is shown. `follow_collecting` waits for that edit,
  /// since such an edit, which a window makes on its own thread, starts and stops no watch.
  displays: Mutex<()>,
  pub(crate) file: File,
  pub(crate) history: PathBuf,
  keeper: Keeper,
  pub(crate) keyring: Arc<dyn Keyring>,
  /// How long an agent may take to say how an approval stands, which a test can change.
  pub(crate) patience: Duration,
  pub(crate) petitions: Petitions,
  pub(crate) runtime: Runtime,
  pub(crate) settings: Arc<Mutex<Settings>>,
  pub(crate) store: Arc<Store>,
  /// The removals that tell an agent about an approval now.
  pub(crate) telling: Telling,
  pub(crate) watcher: Arc<Mutex<Watcher>>,
  /// The folder of the watcher, once Mako follows it.
  pub(crate) watcher_folder: OnceLock<PathBuf>,
  pub(crate) watches: Arc<Mutex<Vec<Watch>>>,
  pub(crate) windows: Windows,
}

impl Monitor {
  /// Whether `MAKO_DOCS` sets the docs folder, so that nobody can change it here.
  pub fn has_docs_from_outside() -> bool {
    File::is_set_outside("docs")
  }

  pub fn open(config: Option<PathBuf>, history: Option<PathBuf>) -> Result<Self, Error> {
    Self::open_with(config, history, Arc::new(Remembering::new(SystemKeyring, KEY_TIME)))
  }

  pub fn open_with(
    config: Option<PathBuf>,
    history: Option<PathBuf>,
    keyring: Arc<dyn Keyring>,
  ) -> Result<Self, Error> {
    let history = match history {
      Some(path) => path,
      None => history_path()?,
    };
    let file = File::new(config)?;
    let windows = crate::import::open(&history, file.path(), &*keyring)?;
    let settings = file.load()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
      .enable_all()
      .worker_threads(2)
      .build()?;
    let store = Arc::new(Store::open(&history)?);
    let shared = Arc::new(Mutex::new(settings.clone()));
    let monitor = Self {
      changes: Mutex::new(()),
      collecting: AtomicBool::new(true),
      displays: Mutex::new(()),
      file,
      history,
      keeper: Keeper::start(shared.clone(), store.clone())?,
      keyring,
      patience: PATIENCE,
      petitions: Petitions::default(),
      runtime,
      settings: shared,
      store,
      telling: Telling::default(),
      watcher: Arc::default(),
      watcher_folder: OnceLock::new(),
      watches: Arc::default(),
      windows,
    };
    for host in settings.hosts() {
      let watch = monitor.watch(host.clone());
      monitor.watches().push(watch);
    }
    monitor.follow_collecting();
    monitor.start_pruning();
    Ok(monitor)
  }

  pub(crate) fn add(&self, host: Host, token: &str, certificate: Option<&str>) -> Result<(), Error> {
    self.settings().with_host(host.clone())?;
    let token = if host.source().needs_token() { token.trim() } else { "" };
    check_token(&host, token)?;
    let name = host.name().clone();
    let settings = self.commit_with_token(
      &host,
      token,
      |settings| settings.with_host(host.clone()),
      |store| {
        store.forget(&name)?;
        certificate.map_or(Ok(()), |certificate| store.trust(&name, certificate))
      },
    )?;
    if let Some(host) = settings.hosts().iter().find(|host| *host.name() == name) {
      let watch = self.watch(host.clone());
      self.watches().push(watch);
    }
    Ok(())
  }

  pub fn add_host(&self, host: Host, token: &str) -> Result<(), Error> {
    self.change(|| self.add(host, token, None))
  }

  /// The change log of an agent, as far as it came since `ask_agents`, with its page unless that is as it was at the mark
  /// `seen`. There is none for a host of another kind, for an agent that told of no log since Mako started, and with a
  /// docs folder.
  pub fn agent_log(&self, host: &str, seen: Option<u64>) -> Option<AgentPage> {
    self.keeper.agent_log(host, seen)
  }

  /// Says what to do with docs that were there before, under the name of each of these hosts.
  pub fn answer_docs(&self, hosts: &[String], answer: Answer) -> Result<(), Error> {
    for host in hosts {
      loop {
        let files = self.store.files(host)?;
        let mut record = read_record(&files).map_err(mako_store::Error::from)?;
        record.answer(answer);
        let record = serde_json::to_string(&record).map_err(mako_store::Error::from)?;
        if self.store.keep_files(host, &files, &record)? {
          break;
        }
      }
    }
    self.keeper.follow_settings();
    Ok(())
  }

  /// Asks each agent for its change log when there is no docs folder, now or once it connects. More calls ask for nothing
  /// more.
  pub fn ask_agents(&self) {
    self.keeper.ask_agents();
  }

  /// Asks every watch to stop or to start again, for a window that should not collect while it is hidden. This waits for
  /// nothing. `follow_collecting` does what the last call asked.
  pub fn ask_collecting(&self, collecting: bool) {
    self.collecting.store(collecting, Ordering::SeqCst);
  }

  /// Runs one change to the hosts at a time. It ends with a task for every watch that should have one, which also
  /// starts the old watch again when an edit failed.
  pub(crate) fn change<T>(&self, change: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    let result = {
      let _guard = lock(&self.changes);
      change()
    };
    self.follow_collecting();
    self.keeper.follow_settings();
    result
  }

  /// Apply a move to the current layout, or clear it when the change gives none.
  pub fn change_layout(
    &self,
    name: &str,
    shown: &[Panel],
    change: impl FnOnce(&Layout<Panel>) -> Option<Layout<Panel>>,
  ) -> Result<(), Error> {
    let _display = lock(&self.displays);
    let _guard = lock(&self.changes);
    let settings = self.commit(|settings| {
      let host = settings
        .hosts()
        .iter()
        .find(|host| host.name() == name)
        .ok_or_else(|| mako_config::Error::Invalid(format!("There is no host named {name}.")))?;
      let first;
      let layout = match host.layout() {
        Some(layout) => layout,
        None => {
          first = Layout::first(&settings.arranged(&Panel::ALL), shown);
          &first
        }
      };
      let next = change(layout);
      Ok(settings.with_changed_host_by(name, |host| host.with_layout(next)))
    })?;
    self.show_changes(settings.hosts());
    Ok(())
  }

  /// How the docs folder does.
  pub fn docs(&self) -> Docs {
    self.keeper.docs()
  }

  /// What a folder holds that the user may pick for the docs. A share can hold this up, so call it away from the screen.
  pub fn docs_in(&self, folder: &std::path::Path) -> Result<mako_docs::Holds, mako_docs::Unfit> {
    let settings = self.settings();
    let hosts: Vec<&str> = settings.hosts().iter().map(|host| host.name().as_str()).collect();
    mako_docs::look_into(folder, &hosts)
  }

  pub(crate) fn edit(
    &self,
    name: &str,
    host: Host,
    token: &str,
    certificate: Option<&str>,
    computer: Computer,
  ) -> Result<Option<LeftKey>, Error> {
    let before = self.settings();
    let state = self.state(name);
    // Such an agent is past 26.12.1 and never asks for a token, so its host can move without a keyring.
    let offers_approval = state
      .as_ref()
      .is_some_and(|state| state.offering() == Offering::Offered);
    // The form asks which computer it is only while there are docs. Nobody said it is a new one otherwise, and an address
    // can change for the same one.
    let is_new = computer == Computer::New && before.docs().is_some() && {
      let mut hosts = before.hosts().iter();
      hosts.any(|old| old.name() == name && old.address() != host.address())
    };
    let note = state
      .filter(|_| is_new || host.source() != SourceType::Agent)
      .and_then(|state| left_behind(&before, &state, LeftReason::OtherSource));
    // Reads the settings anew each time it runs, because the old watch may save who owns the key until it stops.
    let has_new_key = !token.trim().is_empty();
    let shown = self
      .watches()
      .iter()
      .map(|watch| lock(&watch.state).host().clone())
      .find(|shown| shown.name() == name);
    let change = |settings: Settings| {
      let settings = if has_new_key {
        settings.without_key_owner(name)
      } else {
        settings.with_changed_host_by(name, |saved| with_learned_owner(saved, shown.as_ref()))
      };
      // Another computer would count as one that took the place of the approved agent.
      let settings = if is_new {
        settings.without_approval(name)
      } else {
        settings
      };
      let settings = settings.with_changed_host(name, host.clone())?;
      Ok(note.clone().into_iter().fold(settings, Settings::with_left_approval))
    };
    let after = change(before.clone())?;
    let find = |settings: &Settings, name: &str| settings.hosts().iter().find(|host| host.name() == name).cloned();
    let (Some(old), Some(new)) = (find(&before, name), find(&after, host.name())) else {
      return Ok(None);
    };
    let token = if new.source().needs_token() { token.trim() } else { "" };
    let connects_alike = old.source() == new.source() && old.address() == new.address();
    let has_new_owner = old.key_owner() != new.key_owner();
    if connects_alike && old.name() == new.name() && token.is_empty() && !has_new_owner {
      let settings = self.commit(change)?;
      self.show_changes(settings.hosts());
      return Ok(None);
    }
    self.stop_watch(name);
    let kept = if token.is_empty() && old.source() == new.source() && !offers_approval {
      read_token(&*self.keyring, &old, before.waiting().keys.contains(&old.id()))?
    } else {
      None
    };
    // The saved key goes to a new address only behind the certificate that it went to before.
    let pinned = if kept.is_some() && new.source() == SourceType::TrueNas && old.address() != new.address() {
      let pinned = self.store.certificate(old.name())?;
      Some(pinned.ok_or_else(|| {
        Error::Token(
          "Mako has not seen the certificate of this host yet, so it cannot tell whether the new address leads to the \
           same TrueNAS. Sign in to TrueNAS or paste the key again."
            .into(),
        )
      })?)
    } else {
      None
    };
    let certificate = certificate.or(pinned.as_deref());
    let token = kept.as_ref().map_or(token, |kept| kept.as_str());
    if !before.waiting().keys.contains(&old.id()) {
      check_token(&new, token)?;
    }
    let settings = self.commit_with_token(&new, token, change, |store| {
      if old.name() != new.name() {
        store.rename(old.name(), new.name())?;
      }
      if !connects_alike {
        store.distrust(new.name())?;
        looks::move_to(store, &new, computer)?;
      }
      certificate.map_or(Ok(()), |certificate| store.trust(new.name(), certificate))
    })?;
    let has_new_entry = old.name() != new.name() || old.address() != new.address();
    if has_new_entry || token.is_empty() {
      self.forget_token(&old);
    }
    if !connects_alike || old.name() != new.name() {
      let is_same = connects_alike || computer == Computer::Same;
      if is_same && [&old, &new].iter().all(|host| host.source() == SourceType::Agent) {
        self.keeper.move_agent(name, &new);
      } else {
        self.keeper.forget_agent(name);
      }
      self.petitions.host_changed(name);
    }
    self.replace_watch(name, find(&settings, new.name()).unwrap_or(new));
    let is_replaced = has_new_key || old.source() != host.source();
    Ok(LeftKey::of(&old).filter(|_| is_replaced))
  }

  /// Changes a host in place. An empty token keeps the saved one, and a new name keeps the history. This returns the key
  /// that Mako made for the host and no longer uses.
  pub fn edit_host(&self, name: &str, host: Host, token: &str) -> Result<Option<LeftKey>, Error> {
    self.edit_host_as(name, host, token, Computer::New)
  }

  /// Changes a host as `edit_host` does. When its address or its source changes, the user says which computer it is.
  pub fn edit_host_as(
    &self,
    name: &str,
    host: Host,
    token: &str,
    computer: Computer,
  ) -> Result<Option<LeftKey>, Error> {
    self.change(|| self.edit(name, host, token, None, computer))
  }

  /// Brings what `hosts` returned earlier up to date with how the agents do and what the last looks saw, and leaves the readings as they are. It
  /// returns whether that changed anything.
  pub fn follow_agents(&self, hosts: &mut [HostState]) -> bool {
    let now = Instant::now();
    let mut has_changed = false;
    for (index, watch) in self.watches().iter().enumerate() {
      let state = watch.settled(now);
      let is_it = |shown: &HostState| shown.host().name() == state.host().name();
      // The two lists are nearly always the same.
      let place = if hosts.get(index).is_some_and(is_it) {
        Some(index)
      } else {
        hosts.iter().position(is_it)
      };
      if let Some(shown) = place.map(|place| &mut hosts[place]) {
        has_changed |= shown.follow_agent(&state) | shown.follow_approval(&state) | shown.follow_look(&state);
      }
    }
    has_changed
  }

  /// Starts or stops the watches as the last call to `ask_collecting` asked. A watch that writes ends its write first,
  /// so call this away from the screen. While a host is being changed, or while another thread is in here, this returns
  /// at once: whoever holds the lock asks again after letting it go, so no request is lost.
  pub fn follow_collecting(&self) {
    loop {
      let display = lock(&self.displays);
      // Whoever holds the lock now does what was asked once it is done.
      let guard = match self.changes.try_lock() {
        Err(TryLockError::WouldBlock) => return,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Ok(guard) => guard,
      };
      drop(display);
      let collecting = self.collecting.load(Ordering::SeqCst);
      if collecting {
        self.start_watches();
      } else {
        self.stop_watches();
      }
      drop(guard);
      if self.collecting.load(Ordering::SeqCst) == collecting {
        return;
      }
    }
  }

  /// Keeps the watcher in this folder running, and follows it from now on. `start` starts it when none runs.
  pub fn follow_watcher(&self, folder: PathBuf, start: Start) {
    let watcher = self.watcher.clone();
    let _ = self.watcher_folder.set(folder.clone());
    let file = self.file.clone();
    let settings = self.settings.clone();
    self
      .runtime
      .spawn(watcher::follow(folder, start, watcher, move |setup| {
        if let Err(error) = crate::waiting::finished(&file, &settings, setup) {
          log::warn!("cannot save what still waits after an import: {error}");
        }
      }));
  }

  /// Forgets an approval that is lost, or that the agent did not answer for. The agent hears nothing, and the host then
  /// reads as never approved. When the agent did not answer, a note stays, since the host may still list this Mako.
  pub fn forget_approval(&self, name: &str) -> Result<(), Error> {
    self.change(|| {
      let state = self
        .state(name)
        .filter(|state| state.gave_no_answer() || matches!(state.approval(), Some(Approval::Lost(_))))
        .ok_or_else(|| Error::ApprovalNotLost(name.to_owned()))?;
      // The words for a lost approval said already whether the host may still list it.
      let note = Some(state)
        .filter(HostState::gave_no_answer)
        .and_then(|state| left_behind(&self.settings(), &state, LeftReason::Forgotten));
      let settings = self.commit(|settings| {
        let settings = settings.without_approval(name);
        Ok(note.clone().into_iter().fold(settings, Settings::with_left_approval))
      })?;
      // The next connection has no key to show, so it does not tell the agent which Mako this is.
      self.stop_watch(name);
      self.show_changes(settings.hosts());
      Ok(())
    })
  }

  /// Puts away what `docs` says about the return of the folder.
  pub fn forget_docs_return(&self) {
    self.keeper.forget_return();
  }

  pub fn history(&self, host: &str, from: i64, to: i64, points: i64) -> Result<Vec<Reading>, Error> {
    Ok(self.store.history(host, from, to, points)?)
  }

  pub fn hosts(&self) -> Vec<HostState> {
    let now = Instant::now();
    let watches = self.watches();
    watches.iter().map(|watch| watch.settled(now).clone()).collect()
  }

  /// Keeps a text that the user did not choose in a file beside `file`, and returns the name of the new one. For the lab
  /// that is always its log.
  pub fn keep_aside(&self, of: &LogOf, file: &str, text: &str) -> Result<String, Problem> {
    self.keeper.set_aside(of, file, text)
  }

  /// Reads the change log of a host or of the lab, unless it is as it was at `seen`. Call it as `notes` is called.
  pub fn log(&self, of: &LogOf, seen: Option<Stamp>) -> Result<Option<(Stamp, Page)>, Problem> {
    self.keeper.log(of, seen)
  }

  /// Reads the change logs of all hosts and of the lab in one round, except those that are as they were at `seen`.
  /// `take` gets each one as it is read, or nothing for one that did not change. Call it as `notes` is called.
  pub fn logs(
    &self,
    seen: &BTreeMap<LogOf, Stamp>,
    take: impl FnMut(LogOf, Result<Option<(Stamp, Page)>, Problem>),
  ) -> Result<(), Problem> {
    self.keeper.logs(seen, take)
  }

  /// Moves a host up or down the list that every screen follows.
  pub fn move_host(&self, name: &str, by: isize) -> Result<(), Error> {
    let settings = self.commit(|settings| Ok(settings.with_moved_host(name, by)))?;
    self.watches().sort_by_key(|watch| {
      let state = lock(&watch.state);
      settings
        .hosts()
        .iter()
        .position(|host| host.name() == state.host().name())
    });
    Ok(())
  }

  /// Writes, changes or deletes an entry or a comment of the user in the change log of a host or of the lab.
  pub fn note(&self, of: &LogOf, change: &mako_docs::Change) -> Result<Noted, Problem> {
    self.keeper.note(of, change)
  }

  /// Reads the notes of a host from the docs folder. A share can hold this up, so call it away from the screen. While
  /// notes are open, call it again now and then: that sees every change from outside, which a share does not announce.
  pub fn notes(&self, host: &str) -> Result<Notes, Problem> {
    self.keeper.notes(host)
  }

  /// Removes a host, and gives up its approval or leaves it as the user chose. The user saw the approval stand like
  /// this. When that has changed, nothing happens. Mako tells the agent only after the settings are without the host,
  /// and without holding up anything.
  pub fn remove_approved_host(&self, name: &str, seen: &SeenApproval, gives_up: bool) -> Result<Removal, Error> {
    self.change(|| {
      let state = self.state(name);
      if state.is_none_or(|state| SeenApproval::of(&state) != *seen) {
        return Err(Error::ApprovalChanged(name.to_owned()));
      }
      self.remove(name, gives_up)
    })
  }

  /// Removes a host. Once the settings are without it, nothing that goes wrong brings it back. An approval stays on the
  /// agent, and a note says so.
  pub fn remove_host(&self, name: &str) -> Result<Removal, Error> {
    self.change(|| self.remove(name, false))
  }

  /// Saves the notes of a host, unless somebody changed them since `before`.
  pub fn save_notes(&self, host: &str, before: &Notes, text: &str) -> Result<Saved, Problem> {
    self.keeper.save_notes(host, before, text)
  }

  pub fn set_color(&self, name: &str, color: Gem) -> Result<(), Error> {
    self.change_host(name, |host| host.with_color(color))
  }

  /// Remembers whether the page of a host shows its docs, and which part of them.
  pub fn set_docs_tab(&self, name: &str, shows_docs: bool, tab: DocsTab) -> Result<(), Error> {
    self.change_host(name, |host| host.with_docs_tab(Some(tab)).with_shows_docs(shows_docs))
  }

  /// Remembers which network interface the view of a host shows.
  pub fn set_interface(&self, name: &str, interface: String) -> Result<(), Error> {
    self.change_host(name, |host| host.with_interface(Some(interface)))
  }

  /// Remembers which panels the view of a host opens with.
  pub fn set_panels(&self, name: &str, panels: Vec<Panel>) -> Result<(), Error> {
    self.change_host(name, |host| host.with_panels(Some(panels)))
  }

  pub fn settings(&self) -> Settings {
    lock(&self.settings).clone()
  }

  /// Says which hosts show and how often Mako draws them. Each of them is read that often, as far as it can be. The rest
  /// go back to the pace of a host that nobody looks at.
  pub fn show(&self, names: &[&str], redraw: Duration) {
    for watch in self.watches().iter() {
      let is_shown = names.contains(&lock(&watch.state).host().name().as_str());
      let pace = is_shown.then_some(redraw);
      watch
        .pace
        .send_if_modified(|before| std::mem::replace(before, pace) != pace);
    }
  }

  /// Hands hosts whose color or description changed to their watches, which keep their connections.
  pub(crate) fn show_changes(&self, hosts: &[Host]) {
    for watch in self.watches().iter() {
      let mut state = lock(&watch.state);
      if let Some(host) = hosts.iter().find(|host| host.name() == state.host().name()) {
        state.host = with_learned_owner(host.clone(), Some(state.host()));
      }
    }
  }

  /// What Mako knows about one host now.
  pub(crate) fn state(&self, name: &str) -> Option<HostState> {
    let watches = self.watches();
    let mut states = watches.iter().map(|watch| lock(&watch.state));
    states
      .find(|state| state.host().name() == name)
      .map(|state| state.clone())
  }

  pub(crate) fn stop_watch(&self, name: &str) {
    let watch = self
      .watches()
      .iter_mut()
      .find(|watch| lock(&watch.state).host().name() == name)
      .map(|watch| (watch.task.take(), watch.state.clone()));
    if let Some((task, state)) = watch {
      self.stop(task, &state);
    }
  }

  /// The folder with the themes of the user.
  pub fn themes(&self) -> Themes {
    self.file.themes()
  }

  /// Trusts the certificate that the user saw, if the host still shows it, and connects again.
  pub fn trust_certificate(&self, name: &str, fingerprint: &str) -> Result<(), Error> {
    self.change(|| self.trust(name, fingerprint))
  }

  /// Tells the agent of a host to update, or says why it did not. Every order goes through here, for one host or for
  /// many, and none goes to an agent that guards the host and has not approved this Mako. `hosts` shows how it goes.
  pub fn update_agent(&self, name: &str) -> Result<(), NoOrder> {
    let watches = self.watches();
    let mut states = watches.iter().map(|watch| lock(&watch.state));
    let state = states.find(|state| state.host().name() == name);
    state.ok_or(NoOrder::NotConnected)?.order_update(Instant::now())
  }

  pub fn update_settings(&self, change: impl FnOnce(Settings) -> Settings) -> Result<Settings, Error> {
    let settings = self.commit(|settings| Ok(change(settings)))?;
    self.keeper.follow_settings();
    Ok(settings)
  }

  /// How the watcher does now.
  pub fn watcher(&self) -> Watcher {
    lock(&self.watcher).clone()
  }

  pub(crate) fn watches(&self) -> Guard<'_, Vec<Watch>> {
    lock(&self.watches)
  }

  /// Changes how a host is shown, without a new connection.
  fn change_host(&self, name: &str, change: impl FnOnce(Host) -> Host) -> Result<(), Error> {
    let _display = lock(&self.displays);
    let _guard = lock(&self.changes);
    let settings = self.commit(|settings| {
      let host = settings.hosts().iter().find(|host| host.name() == name).cloned();
      match host {
        Some(host) => settings.with_changed_host(name, change(host)),
        None => Ok(settings),
      }
    })?;
    self.show_changes(settings.hosts());
    Ok(())
  }

  /// Saves one change to the settings, with no other change between reading and writing them.
  fn commit(&self, change: impl FnOnce(Settings) -> Result<Settings, mako_config::Error>) -> Result<Settings, Error> {
    Ok(commit(&self.file, &self.settings, change)?)
  }

  /// Saves a change to the settings together with what the database keeps for its host, or neither of them.
  fn commit_with_store(
    &self,
    change: impl FnOnce(Settings) -> Result<Settings, mako_config::Error>,
    change_store: impl FnOnce(&Change) -> Result<(), mako_store::Error>,
  ) -> Result<Settings, Error> {
    let store = self.store.begin()?;
    change_store(&store)?;
    let mut settings = lock(&self.settings);
    let after = change(settings.clone())?;
    self.file.save(&settings, &after)?;
    if let Err(error) = store.commit() {
      return Err(match self.file.save(&after, &settings) {
        Ok(()) => error.into(),
        Err(lost) => Error::SettingsLost {
          cause: Box::new(error.into()),
          lost,
        },
      });
    }
    *settings = after.clone();
    Ok(after)
  }

  /// Saves a change to the settings and the database, with the token of its host if it has one. If that fails, the
  /// keyring goes back to what it held, because two sources at one name and address share an entry.
  fn commit_with_token(
    &self,
    host: &Host,
    token: &str,
    change: impl FnOnce(Settings) -> Result<Settings, mako_config::Error>,
    change_store: impl FnOnce(&Change) -> Result<(), mako_store::Error>,
  ) -> Result<Settings, Error> {
    if token.is_empty() {
      return self.commit_with_store(change, change_store);
    }
    let marked = self.settings().waiting().keys.contains(&host.id());
    let before = if marked { None } else { self.keyring.load(host)? };
    self.keyring.save(host, token)?;
    let clear = |settings| {
      let settings = change(settings)?;
      let mut waiting = settings.waiting().clone();
      waiting.keys.retain(|id| *id != host.id());
      Ok(settings.with_waiting(waiting))
    };
    self.commit_with_store(clear, change_store).map_err(|error| {
      let Some(before) = before else {
        self.forget_token(host);
        return error;
      };
      match self.keyring.save(host, &before) {
        Ok(()) => error,
        Err(lost) => Error::TokenLost {
          cause: Box::new(error),
          lost,
        },
      }
    })
  }

  fn forget_token(&self, host: &Host) {
    if host.source().uses_keyring()
      && let Err(error) = self.keyring.delete(host)
    {
      log::warn!("{}: the token is still in the keyring: {error}", host.name());
    }
  }

  fn remove(&self, name: &str, gives_up: bool) -> Result<Removal, Error> {
    let state = self.state(name);
    let is_approved = state.as_ref().and_then(HostState::approval) == Some(Approval::Approved);
    let why = match (is_approved, gives_up) {
      (true, true) => LeftReason::Telling,
      (true, false) => LeftReason::Removed,
      (false, _) => LeftReason::NotTold,
    };
    let settings = self.settings();
    let note = state.and_then(|state| left_behind(&settings, &state, why));
    self.stop_watch(name);
    let host = settings.hosts().iter().find(|host| host.name() == name);
    let noted = note.clone();
    self.commit_with_store(
      |settings| {
        let settings = settings.without_host(name);
        Ok(noted.into_iter().fold(settings, Settings::with_left_approval))
      },
      |store| store.forget(name),
    )?;
    if let Some(note) = note.filter(|note| note.why == LeftReason::Telling)
      && let Some(host) = host
      && let Some(known) = host.approval()
    {
      let known = KnownAgent {
        id: note.id,
        ..known.clone()
      };
      self.tell_agent(host, known);
    }
    self.keeper.forget_agent(name);
    self.petitions.host_changed(name);
    self.watches().retain(|watch| lock(&watch.state).host().name() != name);
    Ok(Removal {
      keyring: host
        .filter(|host| host.source().uses_keyring())
        .and_then(|host| self.keyring.delete(host).err()),
      left: host.and_then(LeftKey::of),
    })
  }

  /// Watches a host in the place of the one that had this name.
  fn replace_watch(&self, name: &str, host: Host) {
    let mut watch = self.watch(host);
    let mut watches = self.watches();
    if let Some(old) = watches
      .iter_mut()
      .find(|watch| lock(&watch.state).host().name() == name)
    {
      // A host that shows still does.
      watch.pace = old.pace.clone();
      *old = watch;
    }
  }

  /// The host as the settings have it now, which may know more than the copy that a watch shows.
  fn saved_host(&self, host: Host) -> Host {
    let settings = lock(&self.settings);
    let saved = settings.hosts().iter().find(|saved| saved.name() == host.name());
    match saved {
      Some(saved) => with_learned_owner(saved.clone(), Some(&host)),
      None => host,
    }
  }

  fn spawn(&self, host: Host, state: Arc<Mutex<HostState>>, pace: watch::Receiver<Option<Duration>>) -> JoinHandle<()> {
    let (keyring, store) = (self.keyring.clone(), self.store.clone());
    let own_key = self.keyring.clone();
    let marked = lock(&self.settings).waiting().keys.contains(&host.id());
    let (file, keeper, settings) = (self.file.clone(), self.keeper.clone(), self.settings.clone());
    self.runtime.spawn(async move {
      let name = host.name().clone();
      let credentials = host.clone();
      let saved = store.clone();
      let loaded = tokio::task::spawn_blocking(move || {
        let token = saved_token(&*keyring, &credentials, marked)?;
        let certificate = saved.certificate(credentials.name())?;
        let latest = saved.latest(credentials.name())?;
        let last_look = looks::load(&saved, &credentials).map_or_else(
          |error| {
            log::error!("{}: cannot read its last look: {error}", credentials.name());
            None
          },
          |looked| looked.look().as_ref().map(Look::at),
        );
        Ok::<_, Error>((token, certificate, latest, last_look))
      })
      .await;
      let (token, certificate, latest, last_look) = match loaded {
        Ok(Ok(loaded)) => loaded,
        Ok(Err(error)) => {
          log::error!("{name}: {error}");
          lock(&state).apply(&Event::Disconnected {
            cause: Cause::CannotRead,
            reason: error.to_string(),
            stop: Some(Stop::Other),
          });
          return;
        }
        Err(error) => {
          log::error!("{name}: {error}");
          return;
        }
      };
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let mut known = host.approval().cloned();
      let source = Source::new(host.target())
        .with_approval(known.clone())
        .with_key(AskKey::new(move || ask_key(&*own_key)))
        .with_certificate(certificate)
        .with_latest(latest)
        .with_looks(Looks::after(last_look))
        .with_pace(pace)
        .with_token(token);
      let mut ask = None;
      let mut has_saved_id = false;
      let mut averager = Averager::default();
      let mut is_all_saved = true;
      let ingest = async {
        while let Some(event) = receiver.recv().await {
          if !matches!(event, Event::Snapshot(_)) {
            lock(&state).apply(&event);
          }
          if let Event::Agent {
            changes, ..
          } = &event
          {
            ask = Some(changes.clone());
            has_saved_id = false;
          }
          let has_readings = matches!(
            event,
            Event::CertificateChanged { .. }
              | Event::Disconnected { .. }
              | Event::History(_)
              | Event::Slow
              | Event::Snapshot(_)
          );
          let saved = match event {
            Event::AskingKeyOwner(is_saved) => {
              match tokio::task::block_in_place(|| save_owner(&file, &settings, &name, String::new())) {
                Ok(()) => drop(is_saved.send(())),
                Err(error) => log::error!("{name}: cannot save that Mako asks who owns the key: {error}"),
              }
              Ok(())
            }
            Event::AskingSaved(answer) => {
              if std::mem::replace(&mut is_all_saved, true) {
                tokio::task::block_in_place(|| store.latest(&name)).map(|latest| {
                  let _ = answer.send(latest);
                })
              } else {
                Ok(())
              }
            }
            Event::KeyOwner(owner) => {
              if let Err(error) = tokio::task::block_in_place(|| save_owner(&file, &settings, &name, owner)) {
                log::warn!("{name}: cannot save who owns the key: {error}");
              }
              Ok(())
            }
            // Two hosts in the list can be one agent, which gave the newer approval through the other one. Mako saves one
            // for each connection, so that no agent makes it write all the time. The state has the newest.
            Event::Approval(Heard::Approved(id)) => {
              if let Some(known) = &mut known {
                let new = KnownAgent {
                  id,
                  ..known.clone()
                };
                let is_new = known.id != id && !has_saved_id;
                let is_settled = |left: &LeftApproval| left.is_settled(host.address(), &new);
                if is_new || lock(&settings).left_approvals().iter().any(is_settled) {
                  has_saved_id |= is_new;
                  match tokio::task::block_in_place(|| save_approval(&file, &settings, &host, &new, is_new)) {
                    Ok(()) if is_new => *known = new,
                    Ok(()) => {}
                    Err(error) => log::warn!("{name}: cannot save how its approval stands: {error}"),
                  }
                }
              }
              Ok(())
            }
            Event::Agent {
              looks: Some(false), ..
            } => tokio::task::block_in_place(|| looks::forget(&store, &host)),
            Event::Agent {
              ..
            }
            | Event::Approval(_)
            | Event::Connected(_)
            | Event::OrderDropped
            | Event::Update(_) => Ok(()),
            Event::CertificateChanged {
              ..
            }
            | Event::Disconnected {
              ..
            }
            | Event::Slow => record(&store, &name, averager.flush().as_slice()),
            Event::History(readings) => {
              let keep = kept_for(&settings);
              tokio::task::block_in_place(|| store.import(&name, &readings, mako_model::now(), keep))
            }
            Event::Snapshot(snapshot) => {
              let reading = snapshot.reading();
              lock(&state).record(*snapshot);
              record(&store, &name, averager.push(reading).as_slice())
            }
            Event::Look(Ok(look)) => tokio::task::block_in_place(|| {
              let has_log = lock(&settings).docs().is_some();
              looks::keep(&store, &host, *look, has_log)?;
              keeper.take_look(&name);
              Ok(())
            }),
            Event::Look(Err(reason)) => {
              log::warn!("{name}: the look at what it is failed: {reason}");
              Ok(())
            }
            Event::Looked(at) => tokio::task::block_in_place(|| {
              looks::keep_time(&store, &host, at)?;
              keeper.take_look(&name);
              Ok(())
            }),
            Event::Changes {
              entries,
              failure,
              is_last,
            } => {
              keeper.take_changes(&host, entries, failure, is_last);
              Ok(())
            }
            Event::Newest(newest) => {
              if let Some(ask) = &ask {
                keeper.follow_agent(&host, newest, ask.clone());
              }
              Ok(())
            }
            Event::Trusted(certificate) => tokio::task::block_in_place(|| store.trust(&name, &certificate)),
          };
          if let Err(error) = saved {
            log::error!("{name}: {error}");
            is_all_saved &= !has_readings;
          }
        }
      };
      tokio::join!(source.run(sender), ingest);
    })
  }

  fn start_pruning(&self) {
    let (settings, store) = (self.settings.clone(), self.store.clone());
    self.runtime.spawn(async move {
      let mut timer = tokio::time::interval(PRUNE_EVERY);
      loop {
        timer.tick().await;
        let keep = kept_for(&settings);
        if let Err(error) = tokio::task::block_in_place(|| store.prune(mako_model::now(), keep)) {
          log::error!("cannot drop old history: {error}");
        }
      }
    });
  }

  /// Starts each watch that has no task.
  fn start_watches(&self) {
    for watch in self.watches().iter_mut().filter(|watch| watch.task.is_none()) {
      let host = {
        let mut state = lock(&watch.state);
        state.look_again(Instant::now());
        state.host().clone()
      };
      watch.task = Some(self.spawn(self.saved_host(host), watch.state.clone(), watch.pace.subscribe()));
    }
  }

  fn stop(&self, task: Option<JoinHandle<()>>, state: &Mutex<HostState>) {
    if let Some(task) = task {
      task.abort();
      let _ = self.runtime.block_on(task);
      lock(state).hang_up();
    }
  }

  /// Stops every watch. The lock on the list is free while this waits, so that the screens can read the hosts.
  fn stop_watches(&self) {
    let stopped: Vec<_> = (self.watches().iter_mut())
      .map(|watch| (watch.task.take(), watch.state.clone()))
      .collect();
    for (task, state) in stopped {
      self.stop(task, &state);
    }
  }

  fn trust(&self, name: &str, fingerprint: &str) -> Result<(), Error> {
    let host = self.watches().iter().find_map(|watch| {
      let state = lock(&watch.state);
      match state.status() {
        Status::CertificateChanged {
          presented, ..
        } if state.host().name() == name => Some((state.host().clone(), presented.clone())),
        _ => None,
      }
    });
    let Some((host, presented)) = host else {
      return Ok(());
    };
    if presented != fingerprint {
      return Err(Error::CertificateMoved(name.to_owned()));
    }
    self.stop_watch(name);
    self.store.trust(name, fingerprint)?;
    self.replace_watch(name, self.saved_host(host));
    Ok(())
  }

  /// Makes the watch of a host. `follow_collecting` starts it. A host with history that cannot be read is still watched.
  fn watch(&self, host: Host) -> Watch {
    let now = mako_model::now();
    let recent = self.store.history(host.name(), now - LIVE_WINDOW_MS, now, 12);
    let kept = recent.and_then(|recent| Ok((recent, self.store.latest(host.name())?)));
    let (recent, last_seen) = kept.unwrap_or_else(|error| {
      log::error!("{}: cannot read its history: {error}", host.name());
      (Vec::new(), None)
    });
    let look = match looks::load(&self.store, &host) {
      Ok(looked) => looked.look().clone(),
      Err(error) => {
        log::error!("{}: cannot read its last look: {error}", host.name());
        None
      }
    };
    let mut state = HostState::new(host, last_seen, recent);
    state.look = look.map(Arc::new);
    Watch {
      pace: watch::Sender::new(None),
      state: Arc::new(Mutex::new(state)),
      task: None,
    }
  }
}

/// What a host that was removed left behind.
#[derive(Debug)]
pub struct Removal {
  /// Why its token is still in the keyring of this computer, if it is.
  pub keyring: Option<mako_config::Error>,
  pub left: Option<LeftKey>,
}

pub(crate) struct Watch {
  /// How often Mako draws the host, or nothing while it does not show.
  pace: watch::Sender<Option<Duration>>,
  pub(crate) state: Arc<Mutex<HostState>>,
  task: Option<JoinHandle<()>>,
}

impl Watch {
  /// The state after Mako gave up on what took too long. Time does that, so this tells no test of a change: one that
  /// looks here after each change would wake itself for ever.
  fn settled(&self, now: Instant) -> MutexGuard<'_, HostState> {
    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
    state.settle(now);
    state
  }
}

/// Reads the key of this Mako for an agent that approved it.
pub(crate) fn ask_key(keyring: &dyn Keyring) -> Result<Key, KeyMissing> {
  match mako_config::load_key(keyring) {
    Err(KeyError::Damaged) => Err(KeyMissing::Damaged),
    Err(KeyError::NoAnswer(reason) | KeyError::NotSaved(reason)) => Err(KeyMissing::Locked(reason)),
    Ok(key) => key.ok_or(KeyMissing::None),
  }
}

pub(crate) fn commit(
  file: &File,
  settings: &Mutex<Settings>,
  change: impl FnOnce(Settings) -> Result<Settings, mako_config::Error>,
) -> Result<Settings, mako_config::Error> {
  let mut settings = lock(settings);
  let after = change(settings.clone())?;
  file.save(&settings, &after)?;
  *settings = after.clone();
  Ok(after)
}

/// Where the history of all hosts is kept, whatever the settings file.
pub(crate) fn history_path() -> Result<PathBuf, Error> {
  let folder = dir_spec::data_home().ok_or(mako_config::Error::XdgDirNotFound("data"))?;
  Ok(folder.join("mako/history.db"))
}

/// Reads the token of a host to connect with. An agent does without one, so there a keyring that does not answer is no
/// error.
pub(crate) fn saved_token(
  keyring: &dyn Keyring,
  host: &Host,
  marked: bool,
) -> Result<Option<Zeroizing<String>>, Error> {
  match read_token(keyring, host, marked) {
    Err(error) if !host.source().needs_token() => {
      log::warn!("{}: no old agent token: {error}", host.name());
      Ok(None)
    }
    token => token,
  }
}

fn check_token(host: &Host, token: &str) -> Result<(), Error> {
  if host.source().needs_token() && token.is_empty() {
    return Err(Error::Token(
      "Mako has no key for this host. Sign in to TrueNAS or paste a key.".into(),
    ));
  }
  Ok(())
}

/// How long the user wants to keep the history.
fn kept_for(settings: &Mutex<Settings>) -> Duration {
  Duration::from_secs(lock(settings).history().days() as u64 * 24 * 60 * 60)
}

/// Reads the token of a host from the keyring. An agent that approved this Mako is past 26.12.1 and never asks for its
/// token, so the keyring is not read for it.
fn read_token(keyring: &dyn Keyring, host: &Host, marked: bool) -> Result<Option<Zeroizing<String>>, Error> {
  let is_approved_agent = host.source() == SourceType::Agent && host.approval().is_some();
  if !host.source().uses_keyring() || is_approved_agent || marked {
    return Ok(None);
  }
  Ok(keyring.load(host)?)
}

fn record(store: &Store, host: &str, readings: &[Reading]) -> Result<(), mako_store::Error> {
  if readings.is_empty() {
    return Ok(());
  }
  tokio::task::block_in_place(|| store.record(host, readings))
}

/// Saves what the agent of a host says about its approval, if the host still has that approval: it settles the notices
/// about older ones, and the ID can be a new one. It takes the same one lock as `save_owner`.
fn save_approval(
  file: &File,
  settings: &Mutex<Settings>,
  host: &Host,
  known: &KnownAgent,
  is_new: bool,
) -> Result<(), mako_config::Error> {
  commit(file, settings, |settings| {
    let saved = settings.hosts().iter().find(|saved| saved.name() == host.name());
    let is_same = saved.is_some_and(|saved| {
      let approval = saved.approval();
      saved.address() == host.address()
        && approval.is_some_and(|saved| saved.certificate == known.certificate && saved.key == known.key)
    });
    if !is_same {
      return Ok(settings);
    }
    let settings = settings.without_settled_approvals(host.address(), known);
    Ok(if is_new {
      settings.with_changed_host_by(host.name(), |host| host.with_approval(Some(known.clone())))
    } else {
      settings
    })
  })?;
  Ok(())
}

/// Saves whose key a host has. A watch calls this, so it takes no lock but the one on the settings: whoever stops that
/// watch may hold the others.
fn save_owner(file: &File, settings: &Mutex<Settings>, name: &str, owner: String) -> Result<(), mako_config::Error> {
  commit(file, settings, |settings| {
    let host = settings.hosts().iter().find(|host| host.name() == name).cloned();
    match host {
      Some(host) => settings.with_changed_host(name, host.with_key_owner(Some(owner))),
      None => Err(mako_config::Error::Invalid(format!("There is no host named {name}."))),
    }
  })?;
  Ok(())
}

/// Fills in who owns the key of a host when Mako learned that and could not save it.
fn with_learned_owner(saved: Host, shown: Option<&Host>) -> Host {
  let learned = shown.and_then(|shown| shown.key_owner().clone());
  match learned.filter(|_| saved.key_owner().as_deref() == Some("")) {
    Some(owner) => saved.with_key_owner(Some(owner)),
    None => saved,
  }
}

#[cfg(test)]
impl Monitor {
  /// Asks for this and waits until it is done, unless a host is being changed.
  pub(crate) fn set_collecting(&self, collecting: bool) {
    self.ask_collecting(collecting);
    self.follow_collecting();
  }
}

#[cfg(any(test, feature = "stand-in"))]
impl Monitor {
  /// Blocks a test until this is so. It looks again after each change to what `hosts`, `petitions`, `telling`, `docs`,
  /// `agent_log`, `settings` or `watcher` give, and after Mako wrote docs, whatever thread did it. `what` says what never
  /// came when the test hangs. Only time changes some states, such as an update that takes too long: those wake nobody.
  /// `is_so` must change nothing in a monitor, or it wakes itself. Never call this in an async test, since it blocks.
  pub fn wait_until(&self, what: &str, is_so: impl FnMut() -> bool) {
    if !crate::changes::wait(&self.runtime, crate::changes::HANG, is_so) {
      let hosts = self.hosts();
      let hosts: Vec<_> = hosts.iter().map(|host| (host.host().name(), host.status())).collect();
      panic!("nothing came of this: {what}. The hosts: {hosts:?}");
    }
  }
}

#[cfg(test)]
pub mod tests {
  use super::*;

  pub mod monitor {
    use std::{collections::BTreeMap, sync::atomic::AtomicUsize};

    use mako_config::SourceType;
    use mako_model::{Facts, Inventory, Offer, Part, Protected};
    use mako_sources::{
      ProtectedError,
      agent_stand_in::StandIn as Agent,
      stand_in::{self, StandIn as Server},
    };

    use super::*;
    use crate::{Details, LostApproval};

    static LOG: Mutex<String> = Mutex::new(String::new());

    /// A Mako with a key of its own, for agents that approve it.
    pub struct Lab {
      pub folder: tempfile::TempDir,
      pub key: Key,
      pub keyring: Arc<StandIn>,
      pub monitor: Monitor,
      pub runtime: Runtime,
    }

    impl Lab {
      pub fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (key, keyring) = (Key::random().unwrap(), Arc::<StandIn>::default());
        *lock(&keyring.own_key) = Some(key.to_text().to_string());
        Self {
          monitor: open_with(&folder, &keyring),
          folder,
          key,
          keyring,
          runtime: Runtime::new().unwrap(),
        }
      }

      /// Adds a host whose agent approved this Mako, and waits until it says so.
      pub fn add(&self, name: &str) -> (Agent, KnownAgent) {
        let agent = self.agent();
        let known = agent.approve(self.key.public());
        self.add_with(name, &agent, Some(known.clone()));
        self.until_approved(name, &known);
        (agent, known)
      }

      pub fn add_with(&self, name: &str, agent: &Agent, known: Option<KnownAgent>) {
        self
          .monitor
          .add_host(host(name, agent).with_approval(known), "")
          .unwrap();
      }

      pub fn agent(&self) -> Agent {
        let agent = self.runtime.block_on(Agent::start("26.12.3", None));
        agent.script().offer = Some(Offer::Offered);
        agent
      }

      pub fn saved(&self, name: &str) -> Option<KnownAgent> {
        let settings = File::new(Some(self.folder.path().join("config.toml")))
          .unwrap()
          .load()
          .unwrap();
        let host = settings.hosts().iter().find(|host| host.name() == name)?;
        host.approval().cloned()
      }

      pub fn state(&self, name: &str) -> HostState {
        self.monitor.state(name).unwrap()
      }

      /// Waits until the approval of a host stands like this.
      pub fn until(&self, name: &str, expected: &Approval) {
        wait(&format!("{name}: never {expected:?}"), || {
          self.state(name).approval().as_ref() == Some(expected)
        });
      }

      pub fn until_approved(&self, name: &str, known: &KnownAgent) {
        wait(&format!("{name}: never approved"), || {
          let state = self.state(name);
          state.approval() == Some(Approval::Approved) && state.host().approval() == Some(known)
        });
      }

      /// Waits until the details of a host stand like this.
      pub fn until_details(&self, name: &str, expected: Details) {
        wait(&format!("{name}: never {expected:?}"), || {
          self.state(name).details() == Some(expected)
        });
      }

      /// Waits until the approval is lost for this reason, on a host that works as before.
      pub fn until_lost(&self, name: &str, why: LostApproval) {
        self.until(name, &Approval::Lost(why));
        wait("no stats", || self.state(name).snapshot().is_some());
        let state = self.state(name);
        assert!(state.is_online() && state.protected().is_none());
        assert!(state.host().approval().is_some());
      }

      fn lose_key(&self) {
        *lock(&self.keyring.own_key) = None;
      }

      /// Asks the agent of a host for something that needs approval.
      fn use_approval(&self, requests: &mako_sources::ProtectedRequests) -> ProtectedError {
        let answer = requests.ask(Protected::Unknown, Duration::from_secs(5));
        self.runtime.block_on(answer).unwrap_err()
      }
    }

    /// Keeps what Mako's own log would.
    struct Recorder;

    impl log::Log for Recorder {
      fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target().starts_with("mako")
      }

      fn flush(&self) {}

      fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
          lock(&LOG).push_str(&record.args().to_string());
        }
      }
    }

    /// A keyring in memory that fails when a test asks it to.
    #[derive(Default)]
    pub struct StandIn {
      pub entries: Mutex<BTreeMap<String, String>>,
      pub is_locked: AtomicBool,
      /// How often somebody asked for the key of this Mako.
      pub key_loads: AtomicUsize,
      /// How often somebody asked for the token of a host.
      pub loads: AtomicUsize,
      /// The key of this Mako, which a test can damage.
      pub own_key: Mutex<Option<String>>,
      /// How many more saves work, or nothing when all do.
      pub saves_left: Mutex<Option<usize>>,
    }

    impl StandIn {
      fn token(&self, host: &Host) -> Option<String> {
        self.load(host).unwrap().map(|token| token.to_string())
      }
    }

    impl Keyring for StandIn {
      fn delete(&self, host: &Host) -> Result<(), mako_config::Error> {
        if self.is_locked.load(Ordering::SeqCst) {
          return Err(mako_config::Error::Invalid("the keyring is locked".into()));
        }
        lock(&self.entries).remove(&entry(host));
        Ok(())
      }

      fn load(&self, host: &Host) -> Result<Option<Zeroizing<String>>, mako_config::Error> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        if self.is_locked.load(Ordering::SeqCst) {
          return Err(mako_config::Error::Invalid("the keyring is locked".into()));
        }
        Ok(lock(&self.entries).get(&entry(host)).cloned().map(Zeroizing::new))
      }

      fn load_key(&self) -> Result<Option<Zeroizing<String>>, mako_config::Error> {
        self.key_loads.fetch_add(1, Ordering::SeqCst);
        if self.is_locked.load(Ordering::SeqCst) {
          return Err(mako_config::Error::Invalid("the keyring is locked".into()));
        }
        Ok(lock(&self.own_key).clone().map(Zeroizing::new))
      }

      fn lock_path(&self) -> Option<PathBuf> {
        None
      }

      fn save(&self, host: &Host, token: &str) -> Result<(), mako_config::Error> {
        if let Some(left) = lock(&self.saves_left).as_mut() {
          *left = left
            .checked_sub(1)
            .ok_or_else(|| mako_config::Error::Invalid("the keyring is locked".into()))?;
        }
        lock(&self.entries).insert(entry(host), token.to_owned());
        Ok(())
      }

      fn save_key(&self, text: &str) -> Result<(), mako_config::Error> {
        if self.is_locked.load(Ordering::SeqCst) {
          return Err(mako_config::Error::Invalid("the keyring is locked".into()));
        }
        *lock(&self.own_key) = Some(text.into());
        Ok(())
      }
    }

    /// Puts a folder where the settings file goes, so that no settings can be saved.
    pub fn block_settings(folder: &tempfile::TempDir) {
      let path = folder.path().join("config.toml");
      let _ = std::fs::remove_file(&path);
      std::fs::create_dir(path).unwrap();
    }

    pub fn host(name: &str, agent: &Agent) -> Host {
      Host::new(name, &agent.address, SourceType::Agent).unwrap()
    }

    pub fn open_with(folder: &tempfile::TempDir, keyring: &Arc<StandIn>) -> Monitor {
      Monitor::open_with(
        Some(folder.path().join("config.toml")),
        Some(folder.path().join("history.db")),
        keyring.clone(),
      )
      .unwrap()
    }

    pub fn wait(what: &str, is_done: impl FnMut() -> bool) {
      let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
      assert!(crate::changes::wait(&runtime, crate::changes::HANG, is_done), "{what}");
    }

    /// Waits for the one host to stop for this reason.
    fn assert_stops(monitor: &Monitor, why: &str) {
      wait(
        why,
        || matches!(monitor.hosts()[0].status(), Status::Offline(reason) | Status::Stopped { reason, .. } if reason.contains(why)),
      );
    }

    /// Makes one kind of write to a table of the history fail, at once or only when the transaction ends.
    fn break_history(folder: &tempfile::TempDir, write: &str, at_the_end: bool) {
      let fail = if at_the_end {
        "INSERT INTO child VALUES (1)"
      } else {
        "SELECT RAISE(ABORT, 'broken')"
      };
      sql(
        folder,
        &format!(
          "CREATE TABLE IF NOT EXISTS parent (id INTEGER PRIMARY KEY);
           CREATE TABLE IF NOT EXISTS child (id REFERENCES parent (id) DEFERRABLE INITIALLY DEFERRED);
           DROP TRIGGER IF EXISTS broken;
           CREATE TRIGGER broken BEFORE {write} BEGIN {fail}; END;"
        ),
      );
    }

    fn entry(host: &Host) -> String {
      format!("{} {}", host.name(), host.address())
    }

    fn hide_and_show(monitor: &Monitor) {
      monitor.set_collecting(false);
      monitor.set_collecting(true);
    }

    fn left(address: &str) -> Option<LeftKey> {
      Some(LeftKey {
        address: address.into(),
        name: "Mako on desk".into(),
      })
    }

    fn look(kernel: &str) -> Look {
      let facts = Facts::default().with_kernel(Part::Read(kernel.into()));
      Look::new(mako_model::now(), Inventory::default().with_facts(facts))
    }

    /// A Mako with a TrueNAS host whose key has a name there.
    fn named(folder: &tempfile::TempDir, keyring: &Arc<StandIn>) -> Monitor {
      let monitor = open_with(folder, keyring);
      let host = nas("nas", "127.0.0.1:1")
        .with_key_name(Some("Mako on desk".into()))
        .with_key_owner(Some("sam".into()));
      monitor.add_host(host, "1-key").unwrap();
      monitor
    }

    fn nas(name: &str, address: &str) -> Host {
      Host::new(name, address, SourceType::TrueNas).unwrap()
    }

    fn old_logins(server: &Server) -> usize {
      server.calls("auth.login_with_api_key")
    }

    fn open(folder: &tempfile::TempDir) -> Monitor {
      open_with(folder, &Arc::default())
    }

    fn owned(folder: &tempfile::TempDir) -> Monitor {
      let monitor = open(folder);
      let host = nas("nas", "127.0.0.1:1")
        .with_key_name(Some("mako".into()))
        .with_key_owner(Some("sam".into()));
      monitor.add_host(host, "1-key").unwrap();
      monitor
    }

    fn record_log() {
      if log::set_logger(&Recorder).is_ok() {
        log::set_max_level(log::LevelFilter::Trace);
      }
    }

    /// The owner and the key name in the settings.
    fn saved_owner(monitor: &Monitor) -> (Option<String>, Option<String>) {
      // A save changes the file first, and holds this until both are the same.
      let settings = lock(&monitor.settings);
      assert_eq!(monitor.file.load().unwrap(), *settings);
      let host = &settings.hosts()[0];
      (host.key_owner().clone(), host.key_name().clone())
    }

    /// The kernel that a host shows, once this holds for it.
    fn shown_kernel(monitor: &Monitor, until: impl Fn(&HostState) -> bool) -> Option<String> {
      let mut host = None;
      monitor.wait_until("the host is not so", || {
        host = monitor.hosts().into_iter().next().filter(|host| until(host));
        host.is_some()
      });
      let look = host?.look().clone()?;
      look.inventory().facts().kernel().read().cloned()
    }

    /// Runs SQL on the history as another program would.
    fn sql(folder: &tempfile::TempDir, sql: &str) {
      let history = rusqlite::Connection::open(folder.path().join("history.db")).unwrap();
      history.execute_batch(sql).unwrap();
    }

    mod add_host {
      use mako_sources::agent_stand_in::StandIn as Agent;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_no_approval_to_a_host_that_only_has_an_old_name() {
        let lab = Lab::new();
        let (agent, _known) = lab.add("box");
        lab.monitor.remove_host("box").unwrap();
        lab.add_with("box", &agent, None);
        assert_eq!(lab.state("box").approval(), Some(Approval::Never));
        let pi = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        lab.monitor.add_host(pi, "").unwrap();
        assert_eq!(lab.state("pi").approval(), None);
        let Lab {
          folder,
          keyring,
          monitor,
          ..
        } = lab;
        drop(monitor);
        let path = folder.path().join("config.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"ssh\""), "{text}");
        std::fs::write(&path, text.replace("\"ssh\"", "\"agent\"")).unwrap();
        let monitor = open_with(&folder, &keyring);
        for state in monitor.hosts() {
          assert_eq!(state.approval(), Some(Approval::Never));
        }
      }

      #[test]
      fn it_keeps_a_token_until_the_host_is_removed() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let host = Host::new("nas", "127.0.0.1:1", SourceType::TrueNas).unwrap();
        monitor.add_host(host.clone(), " 1-key ").unwrap();
        assert_eq!(keyring.token(&host).as_deref(), Some("1-key"));
        monitor.remove_host("nas").unwrap();
        assert_eq!(keyring.token(&host), None);
        *lock(&keyring.saves_left) = Some(0);
        assert!(monitor.add_host(host, "1-key").is_err());
        assert!(monitor.hosts().is_empty());
      }

      #[test]
      fn it_keeps_old_history_when_the_host_is_not_saved() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let at = mako_model::now();
        let reading = Reading::default().with_at(at).with_cpu(Some(5.0));
        monitor.store.record("nas", &[reading]).unwrap();
        monitor.store.trust("nas", "abc").unwrap();
        let host = Host::new("nas", "127.0.0.1:1", SourceType::TrueNas).unwrap();
        let keeps_all = || {
          assert_eq!(monitor.store.latest("nas").unwrap(), Some(at));
          assert_eq!(monitor.store.certificate("nas").unwrap().as_deref(), Some("abc"));
          assert_eq!(keyring.token(&host), None);
          assert!(monitor.hosts().is_empty());
        };
        *lock(&keyring.saves_left) = Some(0);
        assert!(monitor.add_host(host.clone(), "1-key").is_err());
        keeps_all();
        *lock(&keyring.saves_left) = None;
        block_settings(&folder);
        assert!(monitor.add_host(host.clone(), "1-key").is_err());
        keeps_all();
        std::fs::remove_dir(folder.path().join("config.toml")).unwrap();
        monitor.add_host(host.clone(), "1-key").unwrap();
        assert_eq!(monitor.store.latest("nas").unwrap(), None);
        monitor.remove_host("nas").unwrap();
        monitor.add_host(host.clone(), "2-key").unwrap();
        assert_eq!(keyring.token(&host).as_deref(), Some("2-key"));
      }

      #[test]
      fn it_needs_no_token_and_no_keyring_for_an_agent() {
        let folder = tempfile::tempdir().unwrap();
        let keyring: Arc<StandIn> = Arc::default();
        keyring.is_locked.store(true, Ordering::SeqCst);
        *lock(&keyring.saves_left) = Some(0);
        let runtime = Runtime::new().unwrap();
        let agent = runtime.block_on(Agent::start("26.12.3", None));
        let monitor = open_with(&folder, &keyring);
        let host = Host::new("box", &agent.address, SourceType::Agent).unwrap();
        monitor.add_host(host, "a key typed for TrueNAS").unwrap();
        assert!(lock(&keyring.entries).is_empty());
        wait("no connection with a locked keyring", || monitor.hosts()[0].is_online());
        assert!(keyring.is_locked.load(Ordering::SeqCst));
      }

      #[test]
      fn it_refuses_a_truenas_host_with_no_token_before_it_saves_anything() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = Host::new("nas", "nas.lan", SourceType::TrueNas).unwrap();
        assert!(monitor.add_host(host, " ").is_err());
        assert!(monitor.hosts().is_empty());
        assert!(!folder.path().join("config.toml").exists());
      }

      #[test]
      fn it_survives_a_restart_until_the_host_is_removed() {
        let folder = tempfile::tempdir().unwrap();
        let host = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        open(&folder).add_host(host.clone(), "").unwrap();
        let monitor = open(&folder);
        assert_eq!(monitor.hosts()[0].host(), &host.clone().with_color(Gem::Blue));
        assert!(monitor.add_host(host, "").is_err());
        monitor.remove_host("pi").unwrap();
        drop(monitor);
        assert!(open(&folder).hosts().is_empty());
      }
    }

    mod answer_docs {
      use mako_docs::Record;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_answers_for_a_host_with_a_record_or_none_and_leaves_a_broken_one() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        assert!(monitor.store.keep_files("broken", "", "{").unwrap());
        assert!(monitor.answer_docs(&["broken".into()], Answer::Use).is_err());
        assert_eq!(monitor.store.files("broken").unwrap(), "{");
        for answer in [Answer::Use, Answer::KeepApart] {
          monitor.answer_docs(&["pi".into()], answer).unwrap();
          let mut expected = Record::default();
          expected.answer(answer);
          assert_eq!(
            monitor.store.files("pi").unwrap(),
            serde_json::to_string(&expected).unwrap()
          );
        }
      }
    }

    mod change_layout {
      use mako_config::{
        Panel::{Cpu, Gpu, Memory, Network, Storage, Tasks},
        Place,
      };
      use pretty_assertions::assert_eq;

      use super::*;

      fn add(monitor: &Monitor, name: &str) {
        monitor
          .add_host(Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap(), "")
          .unwrap();
      }

      fn arrange(monitor: &Monitor, name: &str) -> Result<(), Error> {
        monitor.change_layout(name, &Panel::ALL, |layout| layout.moved(Gpu, Cpu, Place::Tabs))
      }

      fn saved(monitor: &Monitor, name: &str) -> Option<Layout<Panel>> {
        monitor
          .settings()
          .hosts()
          .iter()
          .find(|host| host.name() == name)
          .unwrap()
          .layout()
          .clone()
      }

      #[test]
      fn it_clears_one_host_and_keeps_the_other_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        add(&monitor, "a");
        add(&monitor, "b");
        std::thread::scope(|scope| {
          scope.spawn(|| arrange(&monitor, "a").unwrap());
          scope.spawn(|| arrange(&monitor, "b").unwrap());
        });
        let expected = saved(&monitor, "b").unwrap();
        assert_eq!(saved(&monitor, "a").as_ref(), Some(&expected));
        let path = folder.path().join("config.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
          text
            .lines()
            .filter(|line| line.starts_with("layout = "))
            .collect::<Vec<_>>(),
          vec![
            r#"layout = [[["cpu", "gpu"]], [["memory"], ["storage"]], [["network"], ["latency"], ["load"]], [["tasks"]]]"#;
            2
          ]
        );
        drop(monitor);
        let monitor = open(&folder);
        assert_eq!(saved(&monitor, "a").as_ref(), Some(&expected));
        monitor.change_layout("a", &[], |_| None).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap().matches("layout = ").count(), 1);
        drop(monitor);
        let monitor = open(&folder);
        assert_eq!(saved(&monitor, "a"), None);
        assert_eq!(saved(&monitor, "b"), Some(expected));
      }

      #[test]
      fn it_keeps_the_layout_through_edits_until_removal() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        add(&monitor, "a");
        add(&monitor, "b");
        arrange(&monitor, "a").unwrap();
        let expected = saved(&monitor, "a").unwrap();
        let renamed = Host::new("c", "127.0.0.1:2", SourceType::Agent).unwrap();
        monitor.edit_host("a", renamed, "").unwrap();
        monitor.move_host("c", 1).unwrap();
        monitor.set_panels("c", vec![Tasks]).unwrap();
        monitor.set_color("c", Gem::Pink).unwrap();
        monitor.set_interface("c", "eth0".into()).unwrap();
        monitor.set_docs_tab("c", true, DocsTab::Software).unwrap();
        drop(monitor);
        let monitor = open(&folder);
        assert_eq!(saved(&monitor, "c"), Some(expected));
        assert_eq!(saved(&monitor, "b"), None);
        monitor.remove_host("c").unwrap();
        add(&monitor, "c");
        assert_eq!(saved(&monitor, "c"), None);
      }

      #[test]
      fn it_leaves_memory_alone_when_the_host_is_gone_or_the_write_fails() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        add(&monitor, "a");
        arrange(&monitor, "a").unwrap();
        let before = monitor.settings();
        std::fs::write(folder.path().join("config.toml"), "").unwrap();
        assert!(monitor.change_layout("a", &[], |_| None).is_err());
        assert_eq!(monitor.settings(), before);
        block_settings(&folder);
        assert!(monitor.change_layout("a", &[], |_| None).is_err());
        assert_eq!(monitor.settings(), before);
      }

      #[test]
      fn it_serializes_moves_clears_and_changes_to_shown_panels() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        add(&monitor, "a");
        let clear = || monitor.change_layout("a", &[], |_| None).unwrap();
        let shown = [Cpu, Memory, Storage, Network, Tasks];
        let first = Layout::first(&Panel::FIRST, &shown);
        let moved = first.moved(Tasks, Cpu, Place::Above).unwrap();
        let change = || {
          monitor
            .change_layout("a", &shown, |layout| layout.moved(Tasks, Cpu, Place::Above))
            .unwrap()
        };
        let panels = || monitor.set_panels("a", shown.to_vec()).unwrap();
        for order in 0..3 {
          let run = |left: &(dyn Fn() + Sync), right: &dyn Fn()| {
            monitor.set_panels("a", vec![]).unwrap();
            match order {
              0 => {
                left();
                right();
              }
              1 => {
                right();
                left();
              }
              _ => std::thread::scope(|scope| {
                scope.spawn(left);
                right();
              }),
            }
            let layout = saved(&monitor, "a");
            assert_eq!(monitor.file.load().unwrap(), monitor.settings());
            assert_eq!(monitor.hosts()[0].host().layout(), &layout);
            layout
          };
          clear();
          arrange(&monitor, "a").unwrap();
          let layout = run(&clear, &change);
          match order {
            0 => assert_eq!(layout.as_ref(), Some(&moved)),
            1 => assert_eq!(layout, None),
            _ => assert!(layout.is_none() || layout.as_ref() == Some(&moved)),
          }
          clear();
          arrange(&monitor, "a").unwrap();
          assert_eq!(run(&clear, &panels), None);
          assert_eq!(
            monitor.settings().hosts()[0].panels().as_deref(),
            Some(shown.as_slice())
          );
          assert_eq!(run(&change, &panels).as_ref(), Some(&moved));
          assert_eq!(
            monitor.settings().hosts()[0].panels().as_deref(),
            Some(shown.as_slice())
          );
        }
      }
    }

    mod docs {
      use std::path::Path;

      use mako_model::{Entry, EntryKind, Facts, Inventory, Line, Part, Response, Sign, UpdateOrders, UpdateState};
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{AgentUpdate, Came, HostDocs, Lead, Returned};

      struct Lab {
        docs: tempfile::TempDir,
        folder: tempfile::TempDir,
        monitor: Monitor,
      }

      impl Lab {
        /// A Mako with a docs folder and one host that nobody can reach.
        fn new() -> Self {
          let (docs, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
          let monitor = open(&folder);
          let lab = Self {
            docs,
            folder,
            monitor,
          };
          lab.pick(lab.docs.path());
          lab.monitor.add_host(ssh("pi", 1), "").unwrap();
          lab
        }

        fn drop_folder(&self) {
          self
            .monitor
            .update_settings(|settings| settings.with_docs(None))
            .unwrap();
        }

        fn facts(&self, folder: &str) -> String {
          std::fs::read_to_string(self.docs.path().join(folder).join("facts.md")).unwrap_or_default()
        }

        fn log(&self, folder: &str) -> String {
          std::fs::read_to_string(self.docs.path().join(folder).join("log.md")).unwrap_or_default()
        }

        /// The look of an hour finds this kernel.
        fn look(&self, host: &Host, kernel: &str) {
          let facts = Facts::default().with_kernel(Part::Read(kernel.into()));
          let look = Look::new(mako_model::now(), Inventory::default().with_facts(facts));
          crate::looks::keep(&self.monitor.store, host, look, true).unwrap();
          self.monitor.keeper.take_look(host.name());
        }

        fn names(&self) -> Vec<String> {
          names(self.docs.path())
        }

        fn pick(&self, folder: &Path) {
          let folder = Some(folder.to_owned());
          self
            .monitor
            .update_settings(|settings| settings.with_docs(folder))
            .unwrap();
        }

        /// The agent of a host has one entry in its log, and sends it.
        fn tell(&self, host: &Host, series: &str, what: &str) {
          let line = Line::new(Sign::Came, format!("Installed {what}"));
          let entry = Entry::new(EntryKind::Changes, 0, 3_600_000)
            .with_id(format!("{series}-1"))
            .with_lines(vec![line]);
          let (ask, _) = mpsc::unbounded_channel();
          let keeper = &self.monitor.keeper;
          keeper.follow_agent(host, Some(format!("{series}-1")), ask);
          keeper.take_changes(host, vec![entry], None, true);
        }

        /// Waits until this much of the log of an agent is here, and returns its page.
        fn until_came(&self, host: &str, came: &Came, entries: usize) -> Page {
          let mut page = None;
          self
            .monitor
            .wait_until(&format!("{host}: {came:?} with {entries}"), || {
              let log = self.monitor.agent_log(host, None);
              page = log
                .filter(|log| (&log.came, log.entries) == (came, entries))
                .map(|log| log.page);
              page.is_some()
            });
          page.flatten().unwrap()
        }

        /// Waits until this holds for the docs of a host.
        fn wait(&self, host: &str, until: impl Fn(&HostDocs) -> bool) {
          self.monitor.wait_until(&format!("the docs of {host}"), || {
            self.monitor.docs().hosts.get(host).is_some_and(&until)
          });
        }

        fn wait_for(&self, folder: &str, text: &str) {
          self
            .monitor
            .wait_until(&format!("{folder}: {text}"), || self.facts(folder).contains(text));
        }

        fn wait_for_log(&self, folder: &str, text: &str) {
          self
            .monitor
            .wait_until(&format!("{folder}: {text}"), || self.log(folder).contains(text));
        }
      }

      fn agent(name: &str, address: &str) -> Host {
        Host::new(name, address, SourceType::Agent).unwrap()
      }

      /// Sends what follows the last entry that Mako has, each time that it asks an agent for more, until this is so. It
      /// gives how often Mako asked.
      fn answer_until(
        requests: &mut mpsc::UnboundedReceiver<Option<String>>,
        answer: impl Fn(i64),
        is_so: impl Fn() -> bool,
      ) -> usize {
        let mut requested = 0;
        let answering = async {
          let mut changes = crate::changes::changes();
          while !is_so() {
            tokio::select! {
              _ = changes.changed() => {}
              after = requests.recv() => {
                requested += 1;
                answer(after.unwrap().unwrap()[3..].parse().unwrap());
              }
            }
          }
        };
        let answering = async { tokio::time::timeout(crate::changes::HANG, answering).await };
        Runtime::new()
          .unwrap()
          .block_on(answering)
          .expect("the rest never came");
        requested
      }

      /// Waits for the next request that an agent gets.
      fn asked(requests: &mut mpsc::UnboundedReceiver<Option<String>>) -> Option<String> {
        let next = async { tokio::time::timeout(crate::changes::HANG, requests.recv()).await };
        let next = Runtime::new().unwrap().block_on(next);
        next.expect("nobody asked").expect("nobody can ask any more")
      }

      /// An entry in the log of an agent, which looks each hour.
      fn entry(number: i64) -> Entry {
        let line = Line::new(Sign::Came, format!("Installed tool-{number}"));
        Entry::new(EntryKind::Changes, (number - 1) * 3_600_000, number * 3_600_000)
          .with_id(format!("a1-{number}"))
          .with_lines(vec![line])
      }

      fn names(folder: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(folder).unwrap().flatten();
        let mut names: Vec<String> = entries.map(|entry| entry.file_name().into_string().unwrap()).collect();
        names.sort();
        names
      }

      /// Moves a folder. Windows refuses that for as long as Mako has a file in it open.
      fn rename(from: &Path, to: &Path) {
        wait("the folder is in use", || std::fs::rename(from, to).is_ok());
      }

      /// One round of all logs, and what came of each: the number of its entries, or nothing when it is as before.
      fn round(
        monitor: &Monitor,
        seen: &mut BTreeMap<LogOf, Stamp>,
      ) -> BTreeMap<LogOf, Result<Option<usize>, Problem>> {
        let mut came = BTreeMap::new();
        let before = seen.clone();
        let take = |of: LogOf, read: Result<Option<(Stamp, Page)>, Problem>| {
          let read = read.map(|read| {
            read.map(|(stamp, page)| {
              seen.insert(of.clone(), stamp);
              page.items.len()
            })
          });
          assert_eq!(came.insert(of, read), None);
        };
        monitor.logs(&before, take).unwrap();
        came
      }

      fn ssh(name: &str, port: u16) -> Host {
        Host::new(name, &format!("127.0.0.1:{port}"), SourceType::Ssh).unwrap()
      }

      /// A new entry of the user.
      fn words(text: &str) -> mako_docs::Change {
        mako_docs::Change {
          before: None,
          place: mako_docs::Place::Yours {
            day: "2026-12-27".parse().unwrap(),
            from: None,
            id: String::new(),
          },
          text: Some(text.into()),
        }
      }

      /// Before its approval, another computer could answer for the agent and send an entry with any number.
      #[test]
      fn it_adds_what_a_false_entry_kept_out_of_the_log() {
        let mut lab = super::Lab::new();
        let docs = tempfile::tempdir().unwrap();
        let folder = Some(docs.path().to_owned());
        lab
          .monitor
          .update_settings(|settings| settings.with_docs(folder))
          .unwrap();
        let log = || std::fs::read_to_string(docs.path().join("box/log.md")).unwrap_or_default();
        let look = |at| Look::new(at, Inventory::default());
        let agent = lab.agent();
        agent.look(look(1), [entry(1), entry(2), entry(1_000_000)]);
        lab.add_with("box", &agent, None);
        lab
          .monitor
          .wait_until("the false entry", || log().contains("tool-1000000"));
        agent.script().entries.pop();
        agent.look(look(2), [entry(3)]);
        let known = agent.approve(lab.key.public());
        let settings = lab.monitor.update_settings(|settings| {
          settings.with_changed_host_by("box", |host| host.with_approval(Some(known.clone())))
        });
        lab.monitor.stop_watch("box");
        lab.monitor.show_changes(settings.unwrap().hosts());
        lab.monitor.follow_collecting();
        lab.until_approved("box", &known);
        lab.monitor.wait_until("the missing entry", || log().contains("tool-3"));
        agent.look(look(4), [entry(4)]);
        lab.monitor.wait_until("the next entry", || log().contains("tool-4"));

        // The next start asks only for what is new.
        drop(std::mem::replace(
          &mut lab.monitor,
          open_with(&tempfile::tempdir().unwrap(), &Arc::default()),
        ));
        lab.monitor = open_with(&lab.folder, &lab.keyring);
        lab.until_approved("box", &known);
        agent.look(look(5), [entry(5)]);
        lab
          .monitor
          .wait_until("an entry after a restart", || log().contains("tool-5"));
        let wanted = agent.script().wanted.clone();
        assert_eq!(wanted[0], None);
        assert_eq!(wanted.iter().filter(|after| after.is_none()).count(), 2, "{wanted:?}");
        assert_eq!(wanted.last(), Some(&Some("a1-4".into())));
        for number in [1, 2, 3, 4, 5, 1_000_000] {
          assert_eq!(
            log().matches(&format!("Installed tool-{number}\n")).count(),
            1,
            "{number}"
          );
        }
      }

      #[test]
      fn it_asks_about_docs_that_were_there() {
        let lab = Lab::new();
        lab.look(&ssh("pi", 1), "6.1");
        lab.wait_for("pi", "Kernel: 6.1");
        lab.wait("pi", |docs| docs.folder.is_some());
        lab.monitor.remove_host("pi").unwrap();
        let before = lab.facts("pi");
        lab.monitor.add_host(ssh("pi", 1), "").unwrap();
        lab.look(&ssh("pi", 1), "6.2");
        lab.wait("pi", |docs| {
          docs
            .question
            .as_ref()
            .is_some_and(|question| question.lead == Lead::Added)
        });
        assert_eq!(lab.facts("pi"), before);
        lab.monitor.answer_docs(&["pi".into()], Answer::KeepApart).unwrap();
        lab.wait_for("pi (2)", "Kernel: 6.2");
        lab.wait("pi", |docs| docs.question.is_none());
        assert_eq!(lab.facts("pi"), before);
      }

      #[test]
      fn it_asks_anew_once_a_late_answer_ended_after_the_folder_is_no_longer_used() {
        let lab = Lab::new();
        let (host, keeper) = (agent("box", "127.0.0.1:1"), &lab.monitor.keeper);
        lab.monitor.add_host(host.clone(), "").unwrap();
        lab.look(&host, "6.1");
        let (ask, mut requests) = mpsc::unbounded_channel();
        keeper.follow_agent(&host, Some("a1-5".into()), ask);
        assert_eq!(asked(&mut requests), None);
        keeper.take_changes(&host, (1..=3).map(entry).collect(), None, false);
        lab.wait_for_log("box", "tool-3");
        lab.drop_folder();
        lab.monitor.ask_agents();
        lab.until_came("box", &Came::Part, 0);
        assert!(requests.try_recv().is_err(), "the agent would drop its answer");
        // This rest alone would look like the whole log.
        keeper.take_changes(&host, vec![entry(4), entry(5)], None, false);
        keeper.take_changes(&host, Vec::new(), None, true);
        assert_eq!(asked(&mut requests), None);
        keeper.take_changes(&host, (1..=5).map(entry).collect(), None, true);
        assert_eq!(lab.until_came("box", &Came::All, 5).items.len(), 5);
      }

      #[test]
      fn it_asks_for_the_whole_log_again_with_no_folder() {
        let lab = super::Lab::new();
        let agent = lab.agent();
        let look = |at| Look::new(at, Inventory::default());
        agent.look(look(1), [entry(1), entry(1_000_000)]);
        let known = agent.approve(lab.key.public());
        lab.add_with("box", &agent, Some(known.clone()));
        lab.until_approved("box", &known);
        lab.monitor.ask_agents();
        let has = |count| {
          let log = lab.monitor.agent_log("box", None);
          log.is_some_and(|log| log.came == Came::All && log.entries == count)
        };
        lab.monitor.wait_until("the false entry", || has(2));
        agent.script().entries.pop();
        agent.look(look(2), [entry(2), entry(3)]);
        lab.monitor.wait_until("the log of the agent alone", || has(3));
        agent.look(look(3), [entry(4)]);
        lab.monitor.wait_until("the next entry", || has(4));
        assert_eq!(agent.script().wanted, [None, None, Some("a1-3".into())]);
      }

      #[test]
      fn it_asks_the_agents_for_their_logs_once_with_no_folder() {
        let lab = Lab::new();
        lab.drop_folder();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let start = || runtime.block_on(mako_sources::agent_stand_in::StandIn::start("26.12.3", None));
        let (full, empty, off, old) = (start(), start(), start(), start());
        let look = |at| Look::new(at, Inventory::default());
        full.look(look(1), (1..=5).map(entry));
        empty.look(look(1), []);
        off.script().looks = Some(false);
        for (name, stand_in) in [("full", &full), ("empty", &empty), ("off", &off), ("old", &old)] {
          lab.monitor.add_host(agent(name, &stand_in.address), "").unwrap();
        }
        lab.monitor.add_host(agent("away", "127.0.0.1:1"), "").unwrap();
        let is_online = |name: &str| {
          let hosts = lab.monitor.hosts();
          hosts.iter().any(|host| host.host().name() == name && host.is_online())
        };
        wait("offline", || ["full", "empty", "off", "old"].into_iter().all(is_online));
        wait("no look", || {
          ["full", "empty"].iter().all(|name| {
            let host = lab
              .monitor
              .settings()
              .hosts()
              .iter()
              .find(|host| host.name() == *name)
              .cloned();
            crate::looks::load(&lab.monitor.store, &host.unwrap())
              .unwrap()
              .look()
              .is_some()
          })
        });
        assert_eq!(lab.monitor.agent_log("full", None), None);
        lab.monitor.ask_agents();
        lab.monitor.ask_agents();
        let page = lab.until_came("full", &Came::All, 5);
        assert_eq!(lab.until_came("empty", &Came::All, 0), Page::default());
        for name in ["away", "off", "old", "pi"] {
          assert_eq!(lab.monitor.agent_log(name, None), None);
        }
        let mark = lab.monitor.agent_log("full", None).unwrap().mark;
        assert_eq!(lab.monitor.agent_log("full", Some(mark)).unwrap().page, None);
        // All goes into the files once there are some, and nobody asks for it again.
        lab.pick(lab.docs.path());
        lab.wait_for_log("full", "tool-5");
        let of = LogOf::Host("full".into());
        assert_eq!(lab.monitor.log(&of, None).unwrap().unwrap().1, page);
        assert_eq!(lab.monitor.agent_log("full", None), None);
        assert_eq!(full.script().wanted, [None]);
        lab.drop_folder();
        lab.monitor.ask_agents();
        assert_eq!(lab.until_came("full", &Came::All, 5), page);
        assert_eq!(full.script().wanted, [None, None]);
        full.look(look(2), [entry(6)]);
        lab.until_came("full", &Came::All, 6);
        assert_eq!(full.script().wanted, [None, None, Some("a1-5".into())]);
        for stand_in in [&empty, &off, &old] {
          assert_eq!(stand_in.script().wanted, []);
        }
      }

      #[test]
      fn it_brings_the_whole_log_of_an_agent_to_an_empty_folder() {
        let lab = Lab::new();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let agent = runtime.block_on(mako_sources::agent_stand_in::StandIn::start("26.12.3", None));
        let look = |at| Look::new(at, Inventory::default());
        agent.look(look(1), (1..=5).map(entry));
        let host = Host::new("box", &agent.address, SourceType::Agent).unwrap();
        lab.monitor.add_host(host, "").unwrap();
        lab.wait_for_log("box", "tool-5");
        agent.look(look(2), [entry(6)]);
        lab.wait_for_log("box", "tool-6");
        assert_eq!(agent.script().wanted, [None, Some("a1-5".into())]);
        let text = lab.log("box");
        // A sync tool puts an older file of another Mako in its place.
        let older = text.replace("a1 6 -->", "a1 5 -->");
        let (start, end) = (
          older.find("### In the hour before 06:00"),
          older.find("### In the hour before 05:00"),
        );
        std::fs::write(
          lab.docs.path().join("box/log.md"),
          format!("{}{}", &older[..start.unwrap()], &older[end.unwrap()..]),
        )
        .unwrap();
        agent.look(look(3), []);
        lab.wait_for_log("box", "tool-6");
        assert_eq!(lab.log("box"), text);
        // Another folder has none of it.
        let other = lab.docs.path().join("other");
        std::fs::create_dir(&other).unwrap();
        lab.pick(&other);
        agent.look(look(4), []);
        lab.wait_for_log("other/box", "tool-6");
        assert_eq!(lab.log("other/box"), text);
      }

      /// The docs go on where they were, and say nothing about the time between.
      #[test]
      fn it_changes_nothing_while_an_agent_holds_its_docs_back() {
        let lab = super::Lab::new();
        let docs = tempfile::tempdir().unwrap();
        let folder = Some(docs.path().to_owned());
        lab
          .monitor
          .update_settings(|settings| settings.with_docs(folder))
          .unwrap();
        let file = |name: &str| std::fs::read_to_string(docs.path().join("box").join(name)).unwrap_or_default();
        let look = |hour: i64, kernel: &str| {
          let facts = Facts::default().with_kernel(Part::Read(kernel.into()));
          Look::new(hour * 3_600_000, Inventory::default().with_facts(facts))
        };
        let agent = lab.agent();
        {
          let mut script = agent.script();
          (script.guards, script.looks) = (true, Some(true));
        }
        agent.look(look(2, "6.1"), [entry(1), entry(2)]);
        let known = agent.approve(lab.key.public());
        lab.add_with("box", &agent, Some(known));
        lab.monitor.wait_until("the docs", || {
          file("facts.md").contains("6.1") && file("log.md").contains("tool-2")
        });
        let notes = lab.monitor.notes("box").unwrap();
        lab.monitor.save_notes("box", &notes, "Mine.").unwrap();
        let host = lab.state("box").host().clone();
        let saved = || {
          let looked = looks::load(&lab.monitor.store, &host).unwrap();
          let files = ["facts.md", "log.md", "notes.md"].map(file);
          (
            looked.look().clone(),
            files,
            lab.monitor.store.changes("box").unwrap().len(),
          )
        };
        let before = saved();
        assert_eq!((&before.0, before.2), (&Some(look(2, "6.1")), 0));

        agent.take_back();
        lab.until_details("box", Details::HeldBack);
        agent.look(look(3, "6.2"), [entry(3)]);
        for connection in 2..4 {
          agent.hang_up();
          wait("no new connection", || {
            let state = lab.state("box");
            agent.script().histories.len() == connection && state.snapshot().is_some()
          });
          lab.until_details("box", Details::HeldBack);
        }
        assert_eq!(saved(), before);
        assert!(lab.state("box").look().is_some());

        agent.approve(lab.key.public());
        lab.monitor.wait_until("the rest of the docs", || {
          file("facts.md").contains("6.2") && file("log.md").contains("tool-3")
        });
        for number in 1..=3 {
          assert_eq!(file("log.md").matches(&format!("tool-{number}")).count(), 1);
        }
        assert_eq!(agent.script().wanted, [None, Some("a1-2".into())]);
        assert_eq!(saved().2, 0);
        // The thread of the docs did all from before by now, and added nothing of its own.
        let log = lab.monitor.log(&LogOf::Host("box".into()), None).unwrap().unwrap().1;
        assert_eq!(log.items.len(), 3);
        assert!(file("notes.md").contains("Mine."));
      }

      #[test]
      fn it_drops_what_waits_of_a_computer_that_another_one_replaced() {
        let lab = Lab::new();
        let docs = lab.docs.path().join("docs");
        let away = lab.docs.path().join("away");
        std::fs::create_dir(&docs).unwrap();
        lab.pick(&docs);
        let host = |port| Host::new("box", &format!("127.0.0.1:{port}"), SourceType::Agent).unwrap();
        lab.monitor.add_host(host(1), "").unwrap();
        lab.look(&host(1), "6.1");
        lab.wait("box", |docs| docs.folder.is_some());
        let replace: [&dyn Fn(); 2] = [&|| drop(lab.monitor.edit_host("box", host(2), "").unwrap()), &|| {
          lab.monitor.remove_host("box").unwrap();
          lab.monitor.add_host(host(3), "").unwrap();
        }];
        for (round, replace) in replace.iter().enumerate() {
          let (old, new) = (host(round as u16 + 1), host(round as u16 + 2));
          rename(&docs, &away);
          lab.tell(&old, &format!("a{round}"), "the-old-tool");
          replace();
          // The thread that writes can be late, and take this once the settings name the new computer.
          lab.tell(&old, &format!("a{round}"), "the-old-tool");
          rename(&away, &docs);
          let kernel = format!("7.{round}");
          lab.look(&new, &kernel);
          if round == 1 {
            // The folder of the first two is still there under this name.
            lab.wait("box", |docs| docs.question.is_some());
            lab.monitor.answer_docs(&["box".into()], Answer::KeepApart).unwrap();
          }
          let all = |read: &dyn Fn(&str) -> String| {
            names(&docs)
              .iter()
              .map(|name| read(&format!("docs/{name}")))
              .collect::<String>()
          };
          wait("no look", || all(&|name| lab.facts(name)).contains(&kernel));
          lab.tell(&new, &format!("a9{round}"), &format!("tool-{round}"));
          let logs = || all(&|name| lab.log(name));
          wait("no entry", || logs().contains(&format!("tool-{round}")));
          assert!(!logs().contains("the-old-tool"), "{}", logs());
        }
      }

      #[test]
      fn it_goes_on_with_the_computer_that_the_user_chose() {
        let lab = Lab::new();
        lab.look(&ssh("pi", 1), "6.1");
        lab.wait_for("pi", "Kernel: 6.1");
        lab
          .monitor
          .edit_host_as("pi", ssh("pi", 2), "", Computer::Same)
          .unwrap();
        lab.look(&ssh("pi", 2), "6.2");
        lab.wait_for_log("pi", "Kernel: 6.1 → 6.2");
        // The write after the edit can find the change for the log before it knows the look for the facts.
        lab.wait_for("pi", "Kernel: 6.2");
        assert_eq!(lab.log("pi").matches("Kernel: 6.1 → 6.2").count(), 1);
        lab.monitor.edit_host_as("pi", ssh("pi", 3), "", Computer::New).unwrap();
        lab.look(&ssh("pi", 3), "7.0");
        lab.wait_for("pi", "Kernel: 7.0");
        let names = lab.names();
        assert_eq!((names.len(), names[0].as_str()), (2, "pi"));
        assert!(lab.facts(&names[1]).contains("Kernel: 6.2") && names[1].starts_with("pi (until "));
      }

      #[test]
      fn it_holds_no_more_of_a_log_than_it_has_room_for() {
        let lab = Lab::new();
        lab.drop_folder();
        let (host, keeper) = (agent("box", "127.0.0.1:1"), &lab.monitor.keeper);
        lab.monitor.add_host(host.clone(), "").unwrap();
        lab.monitor.ask_agents();
        let (ask, mut requests) = mpsc::unbounded_channel();
        // Six of these fit, and not seven.
        let text = "x".repeat(crate::docs::LOG_LIMIT * 3 / 20);
        let long = |number: i64| {
          let words = Line::new(Sign::Came, format!("tool-{number} {text}"));
          entry(number).with_lines(vec![words])
        };
        let answer = |after: i64| {
          for number in after + 1..=20 {
            keeper.take_changes(&host, vec![long(number)], None, false);
          }
          keeper.take_changes(&host, Vec::new(), None, true);
        };
        keeper.follow_agent(&host, Some("a1-20".into()), ask.clone());
        assert_eq!(asked(&mut requests), None);
        // The queue can fill up before the log does, and then Mako asks for the rest.
        answer(0);
        let log = || lab.monitor.agent_log("box", None).unwrap();
        answer_until(&mut requests, answer, || log().came == Came::Full);
        assert_eq!(log().page.unwrap().items.len(), 6);
        // News of the agent brings nothing more while there is no room.
        keeper.follow_agent(&host, Some("a1-20".into()), ask);
        // The thread takes its orders one after the other, so it is done with that once it asks this one.
        let other = agent("other", "127.0.0.1:2");
        lab.monitor.add_host(other.clone(), "").unwrap();
        let (ask, mut others) = mpsc::unbounded_channel();
        keeper.follow_agent(&other, Some("a1-1".into()), ask);
        assert_eq!(asked(&mut others), None);
        assert!(requests.try_recv().is_err());

        // A folder has room for all of it, which comes in parts that fit.
        // Mako makes the folder of a host once it has looked at it.
        lab.look(&host, "6.1");
        lab.pick(lab.docs.path());
        let requested = answer_until(&mut requests, answer, || lab.log("box").contains("tool-20 "));
        assert!(requested >= 2, "{requested}");
        let log = lab.log("box");
        for number in 1..=20 {
          assert_eq!(log.matches(&format!("tool-{number} ")).count(), 1, "{number}");
        }
      }

      #[test]
      fn it_keeps_the_entries_of_an_agent_as_long_as_it_is_the_same_computer() {
        let lab = Lab::new();
        lab.drop_folder();
        let (host, keeper) = (agent("box", "127.0.0.1:1"), &lab.monitor.keeper);
        lab.monitor.add_host(host.clone(), "").unwrap();
        lab.monitor.ask_agents();
        let (ask, mut requests) = mpsc::unbounded_channel();
        keeper.follow_agent(&host, Some("a1-5".into()), ask);
        assert_eq!(asked(&mut requests), None);
        lab.until_came("box", &Came::Part, 0);
        keeper.take_changes(&host, (1..=3).map(entry).collect(), None, false);
        let page = lab.until_came("box", &Came::Part, 3);
        assert_eq!(page, Page::of(&[entry(1), entry(2), entry(3)]));
        // The connection ends between two parts.
        let (ask, mut requests) = mpsc::unbounded_channel();
        keeper.follow_agent(&host, Some("a1-5".into()), ask.clone());
        assert_eq!(asked(&mut requests), Some("a1-3".into()));
        keeper.take_changes(&host, vec![entry(4), entry(5)], None, true);
        lab.until_came("box", &Came::All, 5);
        // The agent lost its state folder. One that does not know an entry sends all.
        keeper.follow_agent(&host, Some("a2-2".into()), ask.clone());
        assert_eq!(asked(&mut requests), None);
        let other = |number: i64| entry(number + 5).with_id(format!("a2-{number}"));
        keeper.take_changes(&host, vec![entry(5), other(1)], None, true);
        lab.until_came("box", &Came::Short, 6);
        // It tells of one more while it answers.
        keeper.follow_agent(&host, Some("a2-3".into()), ask.clone());
        assert_eq!(asked(&mut requests), Some("a2-1".into()));
        keeper.follow_agent(&host, Some("a2-4".into()), ask.clone());
        keeper.take_changes(&host, vec![other(2), other(3)], None, true);
        assert_eq!(asked(&mut requests), Some("a2-3".into()));
        keeper.take_changes(&host, Vec::new(), Some("no".into()), true);
        lab.until_came("box", &Came::Failed("no".into()), 8);
        assert_eq!(asked(&mut requests), Some("a2-3".into()));
        // An older agent says nothing when it cannot read its log. The looks of the next hours make Mako ask again.
        for _ in 0..2 {
          keeper.follow_agent(&host, Some("a2-4".into()), ask.clone());
        }
        assert_eq!(asked(&mut requests), Some("a2-3".into()));
        keeper.take_changes(&host, vec![other(4)], None, true);
        let page = lab.until_came("box", &Came::All, 9);
        // Nobody can reach this host.
        lab.monitor.edit_host("box", agent("crate", "127.0.0.1:1"), "").unwrap();
        assert_eq!(lab.until_came("crate", &Came::All, 9), page);
        let moved = agent("crate", "127.0.0.1:2");
        lab
          .monitor
          .edit_host_as("crate", moved.clone(), "", Computer::Same)
          .unwrap();
        assert_eq!(lab.until_came("crate", &Came::All, 9), page);
        assert_eq!(lab.monitor.agent_log("box", None), None);
        lab.monitor.remove_host("crate").unwrap();
        lab.monitor.add_host(moved.clone(), "").unwrap();
        let is_gone = || lab.monitor.agent_log("crate", None).is_none();
        wait("it is still there", is_gone);
        let (ask, mut requests) = mpsc::unbounded_channel();
        keeper.follow_agent(&moved, Some("a2-4".into()), ask);
        assert_eq!(asked(&mut requests), None);
        lab.until_came("crate", &Came::Part, 0);
        lab
          .monitor
          .edit_host("crate", agent("crate", "127.0.0.1:3"), "")
          .unwrap();
        assert!(is_gone());
        assert_eq!(names(lab.docs.path()), [""; 0]);
      }

      #[test]
      fn it_keeps_the_files_of_a_host_as_they_are_after_a_restart_and_a_removal() {
        let lab = Lab::new();
        lab.look(&ssh("pi", 1), "6.1");
        lab.wait_for("pi", "Kernel: 6.1");
        lab.wait("pi", |docs| docs.folder.is_some());
        let state = || {
          let data = std::fs::metadata(lab.docs.path().join("pi/facts.md")).unwrap();
          (lab.facts("pi"), data.modified().unwrap())
        };
        let before = state();
        let monitor = open(&lab.folder);
        monitor.wait_until("docs of pi", || monitor.docs().hosts.contains_key("pi"));
        assert_eq!(monitor.docs().hosts["pi"].folder, Some(lab.docs.path().join("pi")));
        // The agent of the host does not look any more.
        crate::looks::forget(&monitor.store, &ssh("pi", 1)).unwrap();
        monitor.keeper.take_look("pi");
        monitor.remove_host("pi").unwrap();
        monitor.wait_until("no docs of pi", || !monitor.docs().hosts.contains_key("pi"));
        assert_eq!(state(), before);
      }

      #[test]
      fn it_keeps_the_log_of_a_host_named_lab_apart() {
        for name in ["lab", "Lab"] {
          let lab = Lab::new();
          lab.monitor.add_host(ssh(name, 2), "").unwrap();
          let host = LogOf::Host(name.into());
          for (of, text) in [(&host, "Of the host"), (&LogOf::Lab, "Of the lab")] {
            assert!(matches!(lab.monitor.note(of, &words(text)), Ok(Noted::Done(_))));
          }
          let file = std::fs::read_to_string(lab.docs.path().join("lab-log.md")).unwrap();
          assert!(file.contains("Of the lab") && !file.contains("Of the host"), "{file}");
          let log = lab.log(name);
          assert!(log.contains("Of the host") && !log.contains("Of the lab"), "{log}");
          for of in [&host, &LogOf::Lab] {
            let (_, page) = lab.monitor.log(of, None).unwrap().unwrap();
            assert_eq!(page.items.len(), 1);
          }
        }
      }

      #[test]
      fn it_keeps_the_notes_of_a_host_that_nobody_reached() {
        let lab = Lab::new();
        let none = lab.monitor.notes("pi").unwrap();
        assert!(none.is_empty() && !none.is_there());
        assert_eq!(lab.names(), [""; 0]);
        let Saved::Done(first) = lab.monitor.save_notes("pi", &none, "Mine\n").unwrap() else {
          panic!("they changed");
        };
        lab.wait_for("pi", "Mako could not read this yet.");
        assert!(matches!(
          lab.monitor.note(&LogOf::Host("pi".into()), &words("Bought it")),
          Ok(Noted::Done(_))
        ));
        // Somebody else writes them, and the host gets another name.
        let path = |host: &str| lab.docs.path().join(host).join("notes.md");
        std::fs::write(path("pi"), "Theirs\n").unwrap();
        lab.monitor.edit_host("pi", ssh("berry", 1), "").unwrap();
        let Saved::Changed(theirs) = lab.monitor.save_notes("berry", &first, "Mine too\n").unwrap() else {
          panic!("they did not change");
        };
        assert_eq!(theirs.text(), "Theirs\n");
        assert_eq!(lab.monitor.notes("berry"), Ok(theirs.clone()));
        let berry = LogOf::Host("berry".into());
        // Mako writes the new name into the log by itself, so the file can still change once.
        lab.monitor.wait_until("a log that stays", || {
          let (stamp, page) = lab.monitor.log(&berry, None).unwrap().unwrap();
          assert_eq!(page.items.len(), 1);
          lab.monitor.log(&berry, Some(stamp)) == Ok(None)
        });
        let aside = lab.monitor.keep_aside(&berry, "notes.md", &theirs.text()).unwrap();
        assert!(matches!(
          lab.monitor.save_notes("berry", &theirs, "Mine too\n"),
          Ok(Saved::Done(_))
        ));
        assert_eq!(std::fs::read_to_string(path("berry")).unwrap(), "Mine too\n");
        assert_eq!(
          std::fs::read_to_string(path("berry").with_file_name(aside)).unwrap(),
          "Theirs\n"
        );
        assert_eq!(lab.names(), ["berry"]);
        lab.pick(&lab.docs.path().join("gone"));
        assert_eq!(lab.monitor.notes("berry"), Err(Problem::Gone));
        assert_eq!(lab.monitor.save_notes("berry", &theirs, "x"), Err(Problem::Gone));
      }

      #[test]
      fn it_names_what_is_wrong_and_goes_on_with_the_others() {
        let lab = Lab::new();
        lab.monitor.add_host(ssh("nas", 1), "").unwrap();
        lab.look(&ssh("pi", 1), "6.1");
        lab.wait_for("pi", "Kernel: 6.1");
        std::fs::write(lab.docs.path().join("pi/facts.md"), "Mine").unwrap();
        lab.look(&ssh("pi", 1), "6.2");
        lab.look(&ssh("nas", 1), "6.2");
        let broken = Some(mako_docs::Problem::Broken("facts.md".into()));
        lab.wait("pi", |docs| docs.problem == broken);
        lab.wait_for("nas", "Kernel: 6.2");
        assert_eq!(lab.facts("pi"), "Mine");
        std::fs::remove_file(lab.docs.path().join("pi/facts.md")).unwrap();
        lab.monitor.keeper.follow_settings();
        lab.wait_for("pi", "Kernel: 6.2");
        lab.wait("pi", |docs| docs.problem.is_none());
      }

      #[test]
      fn it_leaves_a_log_as_it_is_when_the_whole_one_breaks_off() {
        let lab = super::Lab::new();
        let docs = tempfile::tempdir().unwrap();
        let folder = Some(docs.path().to_owned());
        lab
          .monitor
          .update_settings(|settings| settings.with_docs(folder))
          .unwrap();
        let log = || std::fs::read_to_string(docs.path().join("box/log.md")).unwrap_or_default();
        // The test speaks for the agent, which is away.
        let away = lab.agent();
        let known = away.approve(lab.key.public());
        away.leave();
        lab.add_with("box", &away, Some(known));
        let host = lab.state("box").host().clone();
        looks::keep(&lab.monitor.store, &host, look("6.1"), true).unwrap();
        let keeper = &lab.monitor.keeper;
        let connect = |newest: &str| {
          let (ask, requests) = mpsc::unbounded_channel();
          keeper.follow_agent(&host, Some(newest.into()), ask);
          requests
        };
        let mut first = connect("a1-1000000");
        assert_eq!(first.blocking_recv(), Some(None));
        keeper.take_changes(&host, vec![entry(1), entry(2), entry(1_000_000)], None, true);
        lab
          .monitor
          .wait_until("the false entry", || log().contains("tool-1000000"));
        let before = log();
        let mut second = connect("a1-4");
        assert_eq!(second.blocking_recv(), Some(None));
        keeper.take_changes(&host, vec![entry(1)], None, false);
        // An agent that goes on about its newest entry, and never ends its answer, gets no more requests.
        let (ask, mut third) = mpsc::unbounded_channel();
        keeper.follow_agent(&host, Some("a1-4".into()), ask.clone());
        assert_eq!(third.blocking_recv(), Some(None));
        for _ in 0..6 {
          keeper.follow_agent(&host, Some("a1-4".into()), ask.clone());
        }
        // The next connection has a log of another series, which shows that Mako is done with all before.
        let mut fourth = connect("a2-1");
        assert_eq!(fourth.blocking_recv(), Some(None));
        assert!(third.try_recv().is_err());
        assert_eq!(log(), before);
        keeper.take_changes(&host, vec![entry(5).with_id("a2-1".into())], None, true);
        lab.monitor.wait_until("the new series", || log().contains("tool-5"));
        assert!(
          log().contains("mako a1-1000000 ") && log().contains("mako a1-2 "),
          "{}",
          log()
        );
      }

      /// Each folder has numbers of its own, and a connection that ends takes its answer with it.
      #[test]
      fn it_mends_a_log_at_once_after_a_lost_connection_or_in_another_folder() {
        let lab = super::Lab::new();
        let docs = tempfile::tempdir().unwrap();
        let pick = |folder: Option<&Path>| {
          let folder = folder.map(Into::into);
          lab
            .monitor
            .update_settings(|settings| settings.with_docs(folder))
            .unwrap();
        };
        let log = || std::fs::read_to_string(docs.path().join("box/log.md")).unwrap_or_default();
        // The test speaks for the agent, which is away.
        let away = lab.agent();
        let known = away.approve(lab.key.public());
        away.leave();
        pick(Some(docs.path()));
        lab.add_with("box", &away, Some(known));
        let host = lab.state("box").host().clone();
        looks::keep(&lab.monitor.store, &host, look("6.1"), true).unwrap();
        let keeper = &lab.monitor.keeper;
        let connect = |newest: &str| {
          let (ask, mut requests) = mpsc::unbounded_channel();
          keeper.follow_agent(&host, Some(newest.into()), ask);
          assert_eq!(requests.blocking_recv(), Some(None));
          requests
        };
        let _first = connect("a1-1000000");
        keeper.take_changes(&host, vec![entry(1), entry(1_000_000)], None, true);
        lab
          .monitor
          .wait_until("the false entry", || log().contains("tool-1000000"));
        let before = log();
        let _second = connect("a1-2");
        keeper.take_changes(&host, vec![entry(1)], None, false);
        let _third = connect("a1-2");
        keeper.take_changes(&host, vec![entry(1), entry(2)], None, true);
        lab.monitor.wait_until("the missing entry", || log().contains("tool-2"));

        pick(None);
        std::fs::write(docs.path().join("box/log.md"), before).unwrap();
        lab.monitor.ask_agents();
        let has = |count| {
          let log = lab.monitor.agent_log("box", None);
          log.is_some_and(|log| log.entries == count)
        };
        let _fourth = connect("a1-1000000");
        keeper.take_changes(&host, vec![entry(1), entry(1_000_000)], None, true);
        lab.monitor.wait_until("the false entry with no folder", || has(2));
        let mut fifth = connect("a1-3");
        keeper.take_changes(&host, (1..=3).map(entry).collect(), None, true);
        lab.monitor.wait_until("the log of the agent alone", || has(3));
        pick(Some(docs.path()));
        assert_eq!(fifth.blocking_recv(), Some(None));
        keeper.take_changes(&host, (1..=3).map(entry).collect(), None, true);
        lab
          .monitor
          .wait_until("the rest in the folder", || log().contains("tool-3"));
      }

      #[test]
      fn it_names_what_is_wrong_with_the_log_of_the_lab_alone() {
        let lab = Lab::new();
        let path = lab.docs.path().join("lab-log.md");
        let broken = |file: &str| Some(Problem::Broken(file.into()));
        let until = |problem: Option<Problem>| {
          wait("another problem", || lab.monitor.docs().lab.problem == problem);
        };
        // The thread is done with the new host, so only the read can tell it.
        lab.look(&ssh("pi", 1), "6.1");
        lab.wait_for("pi", "Kernel: 6.1");
        lab.wait("pi", |docs| docs.folder.is_some());
        std::fs::write(&path, "Mine").unwrap();
        assert_eq!(lab.monitor.log(&LogOf::Lab, None).err(), broken("lab-log.md"));
        until(broken("lab-log.md"));
        assert_eq!(
          lab.monitor.note(&LogOf::Lab, &words("Switch")).err(),
          broken("lab-log.md")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Mine");
        // The host goes on, and its look finds that the file is well again.
        std::fs::write(lab.docs.path().join("lab-log 2.md"), "Theirs").unwrap();
        std::fs::remove_file(&path).unwrap();
        lab.look(&ssh("pi", 1), "6.2");
        lab.wait_for("pi", "Kernel: 6.2");
        // A pass from before can have listed the copies too early, and read the log after the test removed it.
        wait("the copy and no problem", || {
          let docs = lab.monitor.docs().lab;
          docs.problem.is_none() && docs.copies == ["lab-log 2.md"]
        });
        // A folder in the way reads as an empty log, and Mako still tells of it.
        std::fs::create_dir(&path).unwrap();
        lab.look(&ssh("pi", 1), "6.2");
        until(Some(Problem::InTheWay("lab-log.md".into())));
        std::fs::remove_dir(&path).unwrap();
        lab.look(&ssh("pi", 1), "6.2");
        until(None);
        // The lab goes on while a host has a problem.
        std::fs::write(lab.docs.path().join("pi/facts.md"), "Mine").unwrap();
        lab.look(&ssh("pi", 1), "6.3");
        lab.wait("pi", |docs| docs.problem == broken("facts.md"));
        assert!(matches!(
          lab.monitor.note(&LogOf::Lab, &words("Switch")),
          Ok(Noted::Done(_))
        ));
        assert_eq!(lab.monitor.docs().lab.problem, None);
      }

      #[test]
      fn it_reads_all_logs_with_one_list_and_only_what_changed() {
        let lab = Lab::new();
        let of = |number: usize| LogOf::Host(format!("host-{number}"));
        lab.monitor.remove_host("pi").unwrap();
        for number in 0..20 {
          lab
            .monitor
            .add_host(ssh(&format!("host-{number}"), number as u16 + 1), "")
            .unwrap();
          lab.monitor.note(&of(number), &words("Bought it")).unwrap();
          lab.wait_for(&format!("host-{number}"), "Mako could not read this yet.");
        }
        lab.monitor.note(&LogOf::Lab, &words("Switch")).unwrap();
        let mut seen = BTreeMap::new();
        let came = round(&lab.monitor, &mut seen);
        assert_eq!(came.len(), 21);
        assert!(came.values().all(|read| *read == Ok(Some(1))), "{came:?}");
        // The thread can still write a file or two, so this waits for a round with no news.
        let quiet = |seen: &mut BTreeMap<LogOf, Stamp>| {
          lab.monitor.wait_until("a round with no news", || {
            mako_docs::tally::take();
            round(&lab.monitor, seen).values().all(|read| *read == Ok(None))
          });
          mako_docs::tally::take()
        };
        let nothing = mako_docs::tally::Tally {
          files: Vec::new(),
          ids: 20,
          lists: 1,
        };
        assert_eq!(quiet(&mut seen), nothing);
        for (changed, file) in [(of(7), "log.md"), (LogOf::Lab, "lab-log.md")] {
          // Mako reads a log again once its stamp is old, so each part starts with new ones.
          seen.clear();
          round(&lab.monitor, &mut seen);
          quiet(&mut seen);
          lab.monitor.note(&changed, &words("And another")).unwrap();
          mako_docs::tally::take();
          let came = round(&lab.monitor, &mut seen);
          let tally = mako_docs::tally::take();
          let news: Vec<_> = came.into_iter().filter(|(_, read)| *read != Ok(None)).collect();
          assert_eq!(news, [(changed, Ok(Some(2)))]);
          assert_eq!((tally.lists, tally.files), (1, vec![file.into()]));
          quiet(&mut seen);
        }
      }

      #[test]
      fn it_reads_each_log_of_a_round_beside_those_that_fail() {
        let lab = Lab::new();
        for name in ["broken", "newer", "unread", "asked"] {
          lab.monitor.add_host(ssh(name, 2), "").unwrap();
        }
        let of = |name: &str| LogOf::Host(name.into());
        for name in ["pi", "broken", "newer", "unread"] {
          lab.monitor.note(&of(name), &words("Bought it")).unwrap();
          lab.wait_for(name, "Mako could not read this yet.");
        }
        let path = |name: &str| lab.docs.path().join(name).join("log.md");
        let newer = lab.log("newer").replace("mako log 1", "mako log 99");
        assert_ne!(newer, lab.log("newer"));
        std::fs::write(path("newer"), newer).unwrap();
        std::fs::write(path("broken"), "Mine").unwrap();
        std::fs::remove_file(path("unread")).unwrap();
        std::fs::create_dir(path("unread")).unwrap();
        std::fs::create_dir(lab.docs.path().join("asked")).unwrap();
        std::fs::write(path("asked"), "Theirs").unwrap();
        let came = round(&lab.monitor, &mut BTreeMap::new());
        assert_eq!(came[&of("pi")], Ok(Some(1)));
        assert_eq!(came[&LogOf::Lab], Ok(Some(0)));
        assert_eq!(came[&of("broken")], Err(Problem::Broken("log.md".into())));
        assert_eq!(came[&of("newer")], Err(Problem::Newer));
        assert_eq!(came[&of("asked")], Err(Problem::Unanswered));
        assert!(came[&of("unread")].is_err());
      }

      #[test]
      fn it_reads_no_log_of_another_host_in_a_round() {
        let lab = Lab::new();
        lab.monitor.add_host(ssh("nas", 2), "").unwrap();
        let of = |name: &str| LogOf::Host(name.into());
        for (name, count) in [("pi", 1), ("nas", 2)] {
          for number in 0..count {
            lab.monitor.note(&of(name), &words(&format!("Entry {number}"))).unwrap();
          }
          lab.wait_for(name, "Mako could not read this yet.");
        }
        let mut seen = BTreeMap::new();
        round(&lab.monitor, &mut seen);
        // The two swap their names.
        for (old, new, port) in [("pi", "other", 1), ("nas", "pi", 2), ("other", "nas", 1)] {
          lab.monitor.edit_host(old, ssh(new, port), "").unwrap();
        }
        let came = round(&lab.monitor, &mut seen);
        assert_eq!((&came[&of("pi")], &came[&of("nas")]), (&Ok(Some(2)), &Ok(Some(1))));
        // Another Mako moves a folder and the user removes and adds hosts, all after the list of the round.
        let mut came = BTreeMap::new();
        lab
          .monitor
          .logs(&BTreeMap::new(), |of, read| {
            if came.is_empty() {
              // One of them has a number when its new name was not free yet.
              for name in lab.names() {
                rename(
                  &lab.docs.path().join(&name),
                  &lab.docs.path().join(format!("moved {name}")),
                );
              }
            }
            came.insert(of, read.map(|read| read.unwrap().1.items.len()));
          })
          .unwrap();
        assert_eq!((&came[&of("pi")], &came[&of("nas")]), (&Ok(2), &Ok(1)));
        let mut names = Vec::new();
        lab
          .monitor
          .logs(&BTreeMap::new(), |of, _| {
            if names.is_empty() {
              let other = if of == LogOf::Host("pi".into()) { "nas" } else { "pi" };
              lab.monitor.remove_host(other).unwrap();
            }
            names.push(of);
          })
          .unwrap();
        assert_eq!((names.len(), &names[1]), (2, &LogOf::Lab));
      }

      #[test]
      fn it_saves_in_the_middle_of_a_round_and_stops_when_the_folder_goes() {
        let lab = Lab::new();
        let (docs, away) = (lab.docs.path().join("docs"), lab.docs.path().join("away"));
        std::fs::create_dir(&docs).unwrap();
        lab.pick(&docs);
        lab.monitor.add_host(ssh("nas", 2), "").unwrap();
        // This would wait for ever if the round kept its turn.
        let mut counts = Vec::new();
        let take = |_, read: Result<Option<(Stamp, Page)>, Problem>| {
          counts.push(read.unwrap().unwrap().1.items.len());
          lab.monitor.note(&LogOf::Lab, &words("Switch")).unwrap();
        };
        lab.monitor.logs(&BTreeMap::new(), take).unwrap();
        assert_eq!(counts, [0, 0, 2]);
        let mut count = 0;
        let read = lab.monitor.logs(&BTreeMap::new(), |_, _| {
          count += 1;
          rename(&docs, &away);
        });
        assert_eq!((read, count), (Err(Problem::Gone), 1));
        assert_eq!(
          lab.monitor.logs(&BTreeMap::new(), |_, _| panic!("a log")),
          Err(Problem::Gone)
        );
      }

      #[test]
      fn it_says_that_an_agent_cannot_read_its_log_and_asks_again() {
        let lab = Lab::new();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let agent = runtime.block_on(mako_sources::agent_stand_in::StandIn::start("26.12.3", None));
        agent.script().failure = Some((2, "permission denied".into()));
        agent.look(Look::new(1, Inventory::default()), (1..=5).map(entry));
        let host = Host::new("box", &agent.address, SourceType::Agent).unwrap();
        lab.monitor.add_host(host, "").unwrap();
        lab.wait_for_log("box", "tool-2");
        // It stopped part way, and then it cannot even open the log.
        for end in [2, 0] {
          agent.script().failure = Some((end, format!("no more than {end}")));
          lab.wait("box", |docs| {
            docs.agent_failure.as_deref() == Some(&format!("no more than {end}"))
          });
          assert!(!lab.log("box").contains("tool-3"));
        }
        agent.script().failure = None;
        lab.wait_for_log("box", "tool-5");
        lab.wait("box", |docs| docs.agent_failure.is_none());
        let text = lab.log("box");
        for number in 1..=5 {
          assert_eq!(text.matches(&format!("Installed tool-{number}")).count(), 1);
        }
        let script = agent.script();
        assert_eq!((&script.wanted[0], &script.wanted[1]), (&None, &Some("a1-2".into())));
        assert_eq!(script.histories.len(), 1, "it connected again");
      }

      #[test]
      fn it_starts_the_log_again_in_another_folder() {
        let lab = Lab::new();
        lab.look(&ssh("pi", 1), "6.1");
        lab.look(&ssh("pi", 1), "6.2");
        lab.wait_for_log("pi", "Kernel: 6.1 → 6.2");
        assert!(lab.log("pi").contains("The log starts here, on "));
        // The next look takes what is in the file off the list.
        lab.look(&ssh("pi", 1), "6.2");
        lab
          .monitor
          .wait_until("an empty list", || lab.monitor.store.changes("pi").unwrap().is_empty());
        let other = lab.docs.path().join("other");
        std::fs::create_dir(&other).unwrap();
        lab.pick(&other);
        lab.wait_for_log("other/pi", "The log starts here, on ");
        lab.look(&ssh("pi", 1), "6.3");
        lab.wait_for_log("other/pi", "Kernel: 6.2 → 6.3");
        assert!(!lab.log("pi").contains("6.3"));
      }

      /// Another computer can answer at the address of the host. The docs go on with the approved agent, or with a new one
      /// once the user approved that.
      #[test]
      fn it_takes_nothing_from_an_agent_with_another_certificate() {
        let lab = super::Lab::new();
        let docs = tempfile::tempdir().unwrap();
        let folder = Some(docs.path().to_owned());
        lab
          .monitor
          .update_settings(|settings| settings.with_docs(folder))
          .unwrap();
        let file = |name: &str| std::fs::read_to_string(docs.path().join("box").join(name)).unwrap_or_default();
        let look = |hour: i64, kernel: &str| {
          let facts = Facts::default().with_kernel(Part::Read(kernel.into()));
          Look::new(hour * 3_600_000, Inventory::default().with_facts(facts))
        };
        let agent = lab.agent();
        agent.script().answer = Some(UpdateOrders::Accepted);
        agent.look(look(2, "6.1"), [entry(1), entry(2)]);
        let known = agent.approve(lab.key.public());
        lab.add_with("box", &agent, Some(known));
        lab.monitor.wait_until("the docs", || {
          file("facts.md").contains("6.1") && file("log.md").contains("tool-2")
        });
        let real = agent.script().certificate.clone();
        let host = lab.state("box").host().clone();
        let saved = || {
          let looked = looks::load(&lab.monitor.store, &host).unwrap();
          (looked.look().clone(), ["facts.md", "log.md"].map(file))
        };
        let before = saved();

        for (attempt, looks) in [(1, Some(false)), (2, Some(true)), (3, None)] {
          agent.change_certificate();
          {
            let mut script = agent.script();
            script.looks = looks;
            script.look = Some(look(900_000, "another"));
            script.entries = vec![entry(1_000_000)];
          }
          // The pause would grow with each lost connection.
          hide_and_show(&lab.monitor);
          wait("no new connection", || agent.script().histories.len() == attempt + 1);
          wait("offline", || lab.state("box").is_online());
          for response in [
            Response::Look {
              look: Box::new(look(900_000, "another")),
              newest: Some("a1-1000000".into()),
            },
            Response::Changes {
              entries: vec![entry(1_000_000)],
              failure: None,
              is_last: true,
            },
            Response::Looked {
              at: 7,
              newest: Some("a1-1000000".into()),
            },
            Response::LookFailed {
              reason: "no".into(),
            },
          ] {
            agent.whisper(&response);
          }
          // Mako has taken in all of that once it hears this.
          agent.say(attempt as u64, UpdateState::Newest);
          wait("no word about the update", || {
            lab.state("box").agent().as_ref().unwrap().update() == &AgentUpdate::Newest
          });
          let state = lab.state("box");
          assert_eq!(state.look().as_deref(), Some(&look(2, "6.1")));
          assert_eq!((state.look_failure(), saved()), (&None, before.clone()));
          // Else the screens would say that docs are off or that the agent is too old.
          assert_eq!(state.agent().as_ref().unwrap().looks(), Some(true));
          assert!(!agent.script().heard.last().unwrap().contains("docs"));
        }

        {
          let mut script = agent.script();
          (script.certificate, script.looks) = (real, Some(true));
          (script.entries, script.look) = (vec![entry(1), entry(2), entry(3)], Some(look(3, "6.2")));
        }
        agent.hang_up();
        lab.monitor.wait_until("the docs of the approved agent", || {
          file("facts.md").contains("6.2") && file("log.md").contains("tool-3")
        });

        agent.change_certificate();
        {
          let mut script = agent.script();
          script.entries = vec![entry(9).with_id("a7-1".into())];
          script.look = Some(look(9, "6.3"));
        }
        let asked = agent.script().histories.len();
        agent.hang_up();
        wait("no new agent", || agent.script().histories.len() > asked);
        // As a request for approval does it.
        let known = agent.approve(lab.key.public());
        let settings = lab.monitor.update_settings(|settings| {
          settings.with_changed_host_by("box", |host| host.with_approval(Some(known.clone())))
        });
        lab.monitor.stop_watch("box");
        lab.monitor.show_changes(settings.unwrap().hosts());
        lab.monitor.follow_collecting();
        lab.monitor.wait_until("the docs of the new agent", || {
          file("facts.md").contains("6.3") && file("log.md").contains("tool-9")
        });
        let log = file("log.md");
        assert!(
          ["tool-1\n", "tool-2", "tool-3"].iter().all(|tool| log.contains(tool)),
          "{log}"
        );
        assert!(!log.contains("tool-1000000"), "{log}");
        assert_eq!(agent.script().wanted, [None, Some("a1-2".into()), None]);
      }

      #[test]
      fn it_tells_what_changed_while_the_folder_was_gone() {
        let lab = Lab::new();
        let docs = lab.docs.path().join("docs");
        let away = lab.docs.path().join("away");
        std::fs::create_dir(&docs).unwrap();
        lab.pick(&docs);
        lab.monitor.add_host(ssh("nas", 3), "").unwrap();
        for host in [ssh("pi", 1), ssh("nas", 3)] {
          lab.look(&host, "6.1");
          lab.wait(host.name(), |docs| docs.folder.is_some());
        }
        rename(&docs, &away);
        lab.monitor.keeper.follow_settings();
        let until = |is_so: &dyn Fn(&crate::Docs) -> bool| {
          lab.monitor.wait_until("other docs", || is_so(&lab.monitor.docs()));
        };
        until(&|docs| docs.problem.is_some());
        lab.look(&ssh("pi", 1), "6.2");
        lab.monitor.edit_host("pi", ssh("berry", 1), "").unwrap();
        lab.monitor.remove_host("nas").unwrap();
        // Mako cannot read at first which folder the new name has.
        let store = &lab.monitor.store;
        let record = store.files("berry").unwrap();
        assert!(store.keep_files("berry", &record, "damaged").unwrap());
        rename(&away, &docs);
        lab.monitor.keeper.follow_settings();
        until(&|docs| matches!(docs.problem, Some(Problem::Other(_))));
        assert_eq!(lab.monitor.docs().returned, None);
        assert!(store.keep_files("berry", "damaged", &record).unwrap());
        lab.monitor.keeper.follow_settings();
        let expected = Returned {
          removed: vec!["nas".into()],
          renamed: vec!["pi".into()],
        };
        until(&|docs| docs.problem.is_none() && docs.returned.as_ref() == Some(&expected));
        lab.wait("berry", |docs| docs.folder.is_some());
        assert_eq!(names(&docs), ["berry", "nas"]);
        lab.wait_for_log("docs/berry", "Kernel: 6.1 → 6.2");
        lab.monitor.forget_docs_return();
        assert_eq!(lab.monitor.docs().returned, None);
      }

      #[test]
      fn it_writes_each_entry_of_the_lab_once_while_the_folder_goes_away() {
        let lab = Lab::new();
        let (docs, away) = (lab.docs.path().join("docs"), lab.docs.path().join("away"));
        std::fs::create_dir(&docs).unwrap();
        lab.pick(&docs);
        let (tell, heard) = std::sync::mpsc::channel();
        let (give_back, given_back) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
          let lab = &lab;
          let file = docs.join("lab-log.md");
          scope.spawn(move || {
            // It goes on until a write met the folder gone, and then for a few more.
            let (mut number, mut left, mut has_failed) = (0, 5, false);
            let deadline = Instant::now() + Duration::from_secs(60);
            while left > 0 {
              assert!(Instant::now() < deadline, "no write of {number} met the folder gone");
              let entry = words(&format!("Entry {number}."));
              let written = lab.monitor.note(&LogOf::Lab, &entry);
              let _ = tell.send(written.is_ok());
              if written.is_err() {
                assert!(!has_failed, "entry {number} failed with the folder there");
                has_failed = true;
                // The user presses "Save" again once the folder is back.
                given_back.recv().unwrap();
                lab.monitor.note(&LogOf::Lab, &entry).unwrap();
              }
              number += 1;
              left -= i32::from(has_failed);
            }
            let text = std::fs::read_to_string(file).unwrap();
            for number in 0..number {
              assert_eq!(
                text.matches(&format!("Entry {number}.\n")).count(),
                1,
                "{number}: {text}"
              );
            }
          });
          assert!(heard.recv().unwrap(), "no entry");
          rename(&docs, &away);
          assert!(heard.iter().any(|is_written| !is_written), "no failure");
          assert!(!docs.exists());
          rename(&away, &docs);
          give_back.send(()).unwrap();
        });
      }

      #[test]
      fn it_writes_the_log_of_the_lab_with_no_hosts() {
        let lab = Lab::new();
        lab.monitor.remove_host("pi").unwrap();
        let count = || {
          let read = lab.monitor.log(&LogOf::Lab, None);
          read.map(|read| read.unwrap().1.items.len())
        };
        assert_eq!((count(), lab.names()), (Ok(0), vec![]));
        lab.monitor.note(&LogOf::Lab, &words("Switch")).unwrap();
        assert_eq!((count(), lab.names()), (Ok(1), vec!["lab-log.md".into()]));
        let file = || std::fs::read_to_string(lab.docs.path().join("lab-log.md")).unwrap();
        let before = file();
        // Another folder starts another log, and the old file stays.
        let other = lab.docs.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("lab-log 2.md"), "Theirs").unwrap();
        lab.pick(&other);
        assert_eq!(count(), Ok(0));
        wait("no copy", || !lab.monitor.docs().lab.copies.is_empty());
        lab.monitor.note(&LogOf::Lab, &words("Rack")).unwrap();
        let aside = lab.monitor.keep_aside(&LogOf::Lab, "lab-log.md", "Mine").unwrap();
        assert!(aside.starts_with("lab-log (not kept, "), "{aside}");
        assert_eq!(names(&other).len(), 3);
        // Mako stops using a folder.
        lab
          .monitor
          .update_settings(|settings| settings.with_docs(None))
          .unwrap();
        assert_eq!(count(), Err(Problem::Gone));
        assert_eq!(lab.monitor.note(&LogOf::Lab, &words("Lost")), Err(Problem::Gone));
        wait("still docs", || lab.monitor.docs() == Docs::default());
        lab.pick(lab.docs.path());
        assert_eq!((count(), file()), (Ok(1), before));
      }

      #[test]
      fn it_writes_what_an_agent_told_while_the_folder_was_gone() {
        let lab = Lab::new();
        let docs = lab.docs.path().join("docs");
        let away = lab.docs.path().join("away");
        std::fs::create_dir(&docs).unwrap();
        lab.pick(&docs);
        let host = Host::new("box", "127.0.0.1:1", SourceType::Agent).unwrap();
        lab.monitor.add_host(host.clone(), "").unwrap();
        lab.look(&host, "6.1");
        lab.wait("box", |docs| docs.folder.is_some());
        rename(&docs, &away);
        lab.tell(&host, "a1", "tool-1");
        wait("no problem", || lab.monitor.docs().problem.is_some());
        rename(&away, &docs);
        lab.monitor.keeper.follow_settings();
        lab.wait_for_log("docs/box", "tool-1");
      }
    }

    mod edit_host {
      use mako_sources::stand_in::{self, Certificate, StandIn as Server};
      use pretty_assertions::assert_eq;

      use super::*;

      const BREAKS: [(&str, bool); 7] = [
        ("DELETE ON readings", false),
        ("UPDATE ON readings", false),
        ("DELETE ON certificates", false),
        ("DELETE ON certificates", true),
        ("DELETE ON docs", true),
        ("UPDATE ON docs", false),
        ("UPDATE ON readings", true),
      ];

      fn looked(at: i64) -> mako_store::Looked {
        mako_store::Looked::default().with_look(Some(Look::new(at, mako_model::Inventory::default())))
      }

      fn seed(monitor: &Monitor, name: &str, at: i64) {
        let reading = Reading::default().with_at(at).with_cpu(Some(5.0));
        monitor.store.record(name, &[reading]).unwrap();
        monitor.store.trust(name, "abc").unwrap();
        let change = monitor.store.begin().unwrap();
        change.keep_look(name, &looked(at), &[]).unwrap();
        change.commit().unwrap();
      }

      #[test]
      fn it_connects_again_when_only_the_owner_changes() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = owned(&folder);
        monitor.store.trust("nas", "abc").unwrap();
        let task = |monitor: &Monitor| monitor.watches()[0].task.as_ref().unwrap().id();
        let before = task(&monitor);
        monitor.edit_host("nas", nas("nas", "127.0.0.1:1"), "").unwrap();
        assert_eq!(task(&monitor), before);
        let theirs = nas("nas", "127.0.0.1:1").with_key_owner(Some("alex".into()));
        monitor.edit_host("nas", theirs.clone(), "").unwrap();
        assert_ne!(task(&monitor), before);
        assert_eq!(saved_owner(&monitor).0.as_deref(), Some("alex"));
        assert_eq!(monitor.keyring.load(&theirs).unwrap().unwrap().as_str(), "1-key");
        assert_eq!(monitor.store.certificate("nas").unwrap().as_deref(), Some("abc"));
      }

      #[test]
      fn it_forgets_the_approval_only_when_the_user_says_that_it_is_a_new_computer() {
        for (computer, has_docs) in [
          (Computer::New, true),
          (Computer::Same, true),
          // The form does not ask without docs.
          (Computer::New, false),
        ] {
          let lab = super::Lab::new();
          let docs = tempfile::tempdir().unwrap();
          let folder = has_docs.then(|| docs.path().to_owned());
          lab
            .monitor
            .update_settings(|settings| settings.with_docs(folder))
            .unwrap();
          let agent = lab.agent();
          let known = agent.approve(lab.key.public());
          lab.add_with("box", &agent, Some(known.clone()));
          lab.until_approved("box", &known);
          let old = lab.state("box").host().address().clone();
          // Neither the name nor the looks say anything about the computer.
          let host = Host::new("crate", &old, SourceType::Agent).unwrap();
          lab.monitor.edit_host("box", host.clone(), "").unwrap();
          let host = host.with_description("Another one".into());
          lab.monitor.edit_host("crate", host, "").unwrap();
          assert_eq!(lab.saved("crate"), Some(known.clone()));
          assert!(lab.monitor.left_approvals().is_empty());

          let other = lab.agent();
          other.look(look("6.9"), []);
          let host = Host::new("crate", &other.address, SourceType::Agent).unwrap();
          lab.monitor.edit_host_as("crate", host, "", computer).unwrap();
          let is_forgotten = computer == Computer::New && has_docs;
          assert_eq!(lab.saved("crate"), (!is_forgotten).then(|| known.clone()));
          let left = lab.monitor.left_approvals();
          assert_eq!(left.len(), usize::from(is_forgotten));
          if is_forgotten {
            assert_eq!(
              (&left[0].address, left[0].id, left[0].why),
              (&old, known.id, LeftReason::OtherSource)
            );
            assert_eq!(lab.state("crate").approval(), Some(Approval::Never));
            let facts = docs.path().join("crate/facts.md");
            lab.monitor.wait_until("the docs of the new computer", || {
              std::fs::read_to_string(&facts).is_ok_and(|facts| facts.contains("6.9"))
            });
          }
        }
      }

      #[test]
      fn it_forgets_the_look_at_another_computer_alone() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let ssh = |name, address| Host::new(name, address, SourceType::Ssh).unwrap();
        monitor.add_host(ssh("pi", "127.0.0.1:1"), "").unwrap();
        crate::looks::keep(&monitor.store, &ssh("pi", "127.0.0.1:1"), look("6.1"), true).unwrap();
        let kernel = || shown_kernel(&monitor, |_| true);
        monitor
          .edit_host("pi", ssh("pi", "127.0.0.1:1").with_description("Shelf".into()), "")
          .unwrap();
        monitor.set_color("pi", Gem::Teal).unwrap();
        monitor.edit_host("pi", ssh("berry", "127.0.0.1:1"), "").unwrap();
        assert_eq!(kernel().as_deref(), Some("6.1"));
        assert_eq!(monitor.store.changes("berry").unwrap().len(), 1);
        monitor.edit_host("berry", ssh("berry", "127.0.0.1:2"), "").unwrap();
        assert_eq!(kernel(), None);
        assert_eq!(monitor.store.changes("berry").unwrap(), []);
      }

      #[test]
      fn it_forgets_the_owner_of_a_key_with_the_source() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = owned(&folder);
        let agent = Host::new("nas", "127.0.0.1:1", SourceType::Agent).unwrap();
        monitor.edit_host("nas", agent, "").unwrap();
        assert_eq!(saved_owner(&monitor), (None, None));
      }

      #[test]
      fn it_keeps_a_host_whole_when_the_database_fails() {
        for (write, at_the_end) in BREAKS {
          let folder = tempfile::tempdir().unwrap();
          let keyring = Arc::default();
          let monitor = open_with(&folder, &keyring);
          let host = |name, address| Host::new(name, address, SourceType::TrueNas).unwrap();
          let nas = host("nas", "127.0.0.1:1");
          monitor.add_host(nas.clone(), "1-key").unwrap();
          let at = mako_model::now();
          seed(&monitor, "nas", at);
          // What an earlier host of that name left behind.
          seed(&monitor, "tank", at - 1);
          let settings = std::fs::read(folder.path().join("config.toml")).unwrap();
          break_history(&folder, write, at_the_end);
          let is_whole = |what: &str| {
            let what = format!("{what}: {write}, {at_the_end}");
            assert_eq!(monitor.store.latest("nas").unwrap(), Some(at), "{what}");
            assert_eq!(monitor.store.latest("tank").unwrap(), Some(at - 1), "{what}");
            assert_eq!(monitor.store.looked("nas").unwrap(), looked(at), "{what}");
            assert_eq!(monitor.store.looked("tank").unwrap(), looked(at - 1), "{what}");
            assert_eq!(
              monitor.store.certificate("nas").unwrap().as_deref(),
              Some("abc"),
              "{what}"
            );
            assert_eq!(keyring.token(&nas).as_deref(), Some("1-key"), "{what}");
            assert_eq!(lock(&keyring.entries).len(), 1, "{what}");
            assert_eq!(monitor.settings().hosts().len(), 1, "{what}");
            assert_eq!(
              std::fs::read(folder.path().join("config.toml")).unwrap(),
              settings,
              "{what}"
            );
            assert!(monitor.watches()[0].task.is_some(), "{what}");
          };
          monitor.edit_host("nas", host("tank", "127.0.0.1:2"), "").unwrap_err();
          is_whole("edit");
          if !write.starts_with("UPDATE") {
            monitor.add_host(host("tank", "127.0.0.1:3"), "2-key").unwrap_err();
            is_whole("add");
            monitor.remove_host("nas").unwrap_err();
            is_whole("remove");
          }
          sql(&folder, "DROP TRIGGER broken");
          monitor.add_host(host("tank", "127.0.0.1:3"), "2-key").unwrap();
          assert_eq!(monitor.hosts()[1].last_seen(), None);
        }
      }

      #[test]
      fn it_keeps_the_approval_through_a_restart_and_a_new_address() {
        let mut lab = Lab::new();
        let (agent, known) = lab.add("box");
        // A window of its own opens the same files, as the next start of Mako does.
        drop(std::mem::replace(
          &mut lab.monitor,
          open_with(&tempfile::tempdir().unwrap(), &Arc::default()),
        ));
        lab.monitor = open_with(&lab.folder, &lab.keyring);
        lab.until_approved("box", &known);

        let moved = lab.agent();
        lab.monitor.edit_host("box", host("crate", &moved), "").unwrap();
        let changed = LostApproval::CertificateChanged {
          known: known.certificate.to_string(),
          presented: moved.script().certificate.fingerprint(),
        };
        lab.until_lost("crate", changed);
        {
          let (mut new, old) = (moved.script(), agent.script());
          new.certificate = old.certificate.clone();
          new.approved.clone_from(&old.approved);
        }
        moved.hang_up();
        lab.until_approved("crate", &known);

        block_settings(&lab.folder);
        assert!(lab.monitor.edit_host("crate", host("box", &agent), "").is_err());
        lab.until_approved("crate", &known);
      }

      #[test]
      fn it_keeps_the_connection_when_only_the_looks_change() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = Host::new("desk", "127.0.0.1:1", SourceType::Agent).unwrap();
        monitor.add_host(host.clone(), "").unwrap();
        let task = monitor.watches()[0].task.as_ref().unwrap().id();
        monitor
          .edit_host("desk", host.with_description("Mine".into()), "")
          .unwrap();
        monitor.set_color("desk", Gem::Teal).unwrap();
        assert_eq!(monitor.watches()[0].task.as_ref().unwrap().id(), task);
        let shown = monitor.hosts()[0].host().clone();
        assert_eq!((shown.description().as_str(), shown.color()), ("Mine", Gem::Teal));
        assert_eq!(monitor.settings().hosts(), [shown]);
      }

      #[test]
      fn it_keeps_the_owner_for_as_long_as_the_key() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = owned(&folder);
        let both = (Some("sam".to_owned()), Some("mako".to_owned()));
        monitor.edit_host("nas", nas("tank", "127.0.0.1:1"), "").unwrap();
        assert_eq!(saved_owner(&monitor), both);
        monitor.store.trust("tank", "abc").unwrap();
        monitor.edit_host("tank", nas("tank", "127.0.0.1:2"), "").unwrap();
        assert_eq!(saved_owner(&monitor), both);
        let described = nas("tank", "127.0.0.1:2").with_description("Pools".into());
        monitor.edit_host("tank", described, "").unwrap();
        monitor.set_color("tank", Gem::Teal).unwrap();
        monitor.set_interface("tank", "eno1".into()).unwrap();
        assert_eq!(saved_owner(&monitor), both);
        let theirs = nas("tank", "127.0.0.1:2").with_key_owner(Some("alex".into()));
        monitor.edit_host("tank", theirs, "2-key").unwrap();
        assert_eq!(saved_owner(&monitor), (Some("alex".into()), None));
        monitor.edit_host("tank", nas("tank", "127.0.0.1:2"), "3-key").unwrap();
        assert_eq!(saved_owner(&monitor), (None, None));
      }

      #[test]
      fn it_keeps_the_token_of_an_old_agent_when_the_keyring_or_the_settings_fail() {
        let folder = tempfile::tempdir().unwrap();
        let keyring: Arc<StandIn> = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let host = |name| Host::new(name, "127.0.0.1:1", SourceType::Agent).unwrap();
        monitor.add_host(host("box"), "").unwrap();
        keyring.save(&host("box"), "mako1-old").unwrap();
        let is_whole = || {
          assert_eq!(keyring.token(&host("box")).as_deref(), Some("mako1-old"));
          assert_eq!(keyring.token(&host("crate")), None);
          assert_eq!(monitor.settings().hosts()[0].name(), "box");
          assert!(monitor.watches()[0].task.is_some());
        };
        keyring.is_locked.store(true, Ordering::SeqCst);
        assert!(monitor.edit_host("box", host("crate"), "").is_err());
        keyring.is_locked.store(false, Ordering::SeqCst);
        is_whole();
        *lock(&keyring.saves_left) = Some(0);
        assert!(monitor.edit_host("box", host("crate"), "").is_err());
        *lock(&keyring.saves_left) = None;
        is_whole();
        block_settings(&folder);
        assert!(monitor.edit_host("box", host("crate"), "").is_err());
        is_whole();
      }

      #[test]
      fn it_moves_an_agent_that_offers_approval_without_a_keyring() {
        let (folder, runtime) = (tempfile::tempdir().unwrap(), Runtime::new().unwrap());
        let keyring: Arc<StandIn> = Arc::default();
        keyring.is_locked.store(true, Ordering::SeqCst);
        let agent = runtime.block_on(mako_sources::agent_stand_in::StandIn::start("26.12.3", None));
        agent.script().offer = Some(mako_model::Offer::Offered);
        let host = |name| Host::new(name, &agent.address, SourceType::Agent).unwrap();
        let monitor = open_with(&folder, &keyring);
        monitor.add_host(host("box"), "").unwrap();
        wait("no offer", || monitor.hosts()[0].offering() == Offering::Offered);
        monitor.edit_host("box", host("crate"), "").unwrap();
        assert_eq!(monitor.hosts()[0].host().name(), "crate");
      }

      #[test]
      fn it_moves_the_key_of_a_truenas_host_only_behind_its_certificate() {
        let runtime = Runtime::new().unwrap();
        for version in [stand_in::NEWEST, stand_in::OLDER] {
          for (has_met, is_same) in [(false, true), (true, false), (true, true)] {
            let (old, new) = (
              runtime.block_on(Server::start(version)),
              runtime.block_on(Server::start(version)),
            );
            let certificate = Certificate::self_signed();
            old.script().certificate = Some(certificate.clone());
            new.script().certificate = Some(if is_same {
              certificate
            } else {
              Certificate::self_signed()
            });
            let folder = tempfile::tempdir().unwrap();
            let monitor = open(&folder);
            monitor.set_collecting(has_met);
            let host = |address: &str| Host::new("nas", address, SourceType::TrueNas).unwrap();
            monitor.add_host(host(&old.address), stand_in::KEY).unwrap();
            if has_met {
              // It is online a moment before it knows whose key it has.
              wait("no first login", || {
                monitor.settings().hosts()[0].key_owner().as_deref() == Some(stand_in::OWNER)
              });
            }
            let result = monitor.edit_host("nas", host(&new.address), "");
            monitor.set_collecting(true);
            if !has_met {
              assert!(matches!(result, Err(Error::Token(_))), "{result:?}");
              assert_eq!(*monitor.settings().hosts()[0].address(), old.address);
              wait("the old address stands still", || monitor.hosts()[0].is_online());
              assert!(new.script().received.is_empty());
              monitor.edit_host("nas", host(&new.address), stand_in::KEY).unwrap();
              wait("no login with the typed key", || monitor.hosts()[0].is_online());
            } else if is_same {
              result.unwrap();
              wait("no second login", || monitor.hosts()[0].is_online());
            } else {
              result.unwrap();
              wait("no other certificate", || {
                matches!(monitor.hosts()[0].status(), Status::CertificateChanged { .. })
              });
              assert!(new.script().received.is_empty());
            }
          }
        }
      }

      #[test]
      fn it_moves_the_token_of_an_old_agent_and_forgets_it_with_the_source() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let host = |name, source| Host::new(name, "127.0.0.1:1", source).unwrap();
        let (first, second) = (host("box", SourceType::Agent), host("crate", SourceType::Agent));
        monitor.add_host(first.clone(), "").unwrap();
        keyring.save(&first, "mako1-old").unwrap();
        monitor.edit_host("box", second.clone(), "").unwrap();
        assert_eq!(keyring.token(&first), None);
        assert_eq!(keyring.token(&second).as_deref(), Some("mako1-old"));
        monitor
          .edit_host("crate", host("crate", SourceType::TrueNas), "1-key")
          .unwrap();
        assert_eq!(keyring.token(&second).as_deref(), Some("1-key"));
        monitor.edit_host("crate", second.clone(), "1-key").unwrap();
        assert_eq!(keyring.token(&second), None);
      }

      #[test]
      fn it_moves_the_token_with_the_name_and_the_address() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        let host = |name, address| Host::new(name, address, SourceType::TrueNas).unwrap();
        let (first, second, third) = (
          host("nas", "127.0.0.1:1"),
          host("tank", "127.0.0.1:1"),
          host("tank", "127.0.0.1:2"),
        );
        monitor.add_host(first.clone(), "1-key").unwrap();
        monitor.edit_host("nas", second.clone(), "").unwrap();
        assert_eq!(keyring.token(&first), None);
        assert_eq!(keyring.token(&second).as_deref(), Some("1-key"));
        monitor.store.trust("tank", "abc").unwrap();
        monitor.edit_host("tank", third.clone(), "").unwrap();
        assert_eq!(keyring.token(&second), None);
        assert_eq!(keyring.token(&third).as_deref(), Some("1-key"));
        let ssh = Host::new("tank", "127.0.0.1:2", SourceType::Ssh).unwrap();
        monitor.edit_host("tank", ssh, "").unwrap();
        assert_eq!(keyring.token(&third), None);
      }

      #[test]
      fn it_names_the_old_address_of_a_key_that_another_key_or_source_replaces() {
        for (source, token) in [(SourceType::TrueNas, "2-key"), (SourceType::Agent, "")] {
          let folder = tempfile::tempdir().unwrap();
          let monitor = named(&folder, &Arc::default());
          let host = |name| Host::new(name, "127.0.0.1:2", source).unwrap();
          assert_eq!(
            monitor.edit_host("nas", host("tank"), token).unwrap(),
            left("127.0.0.1:1")
          );
          assert_eq!(monitor.edit_host("tank", host("nas"), token).unwrap(), None);
          assert_eq!(monitor.remove_host("nas").unwrap().left, None);
        }
      }

      #[test]
      fn it_never_joins_the_owner_of_an_old_key_to_a_new_one() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        monitor.add_host(nas("nas", "127.0.0.1:1"), "0-key").unwrap();
        for round in 1..20 {
          let (file, settings) = (monitor.file.clone(), monitor.settings.clone());
          let (sender, started) = std::sync::mpsc::channel();
          let reports = monitor.runtime.spawn(async move {
            loop {
              tokio::task::block_in_place(|| save_owner(&file, &settings, "nas", "sam".into())).unwrap();
              let _ = sender.send(());
              tokio::task::yield_now().await;
            }
          });
          let old = monitor.watches()[0].task.replace(reports);
          let state = monitor.watches()[0].state.clone();
          monitor.stop(old, &state);
          started.recv().unwrap();
          assert_eq!(saved_owner(&monitor).0.as_deref(), Some("sam"));
          monitor
            .edit_host("nas", nas("nas", "127.0.0.1:1"), &format!("{round}-key"))
            .unwrap();
          assert_eq!(saved_owner(&monitor).0, None);
        }
      }

      #[test]
      fn it_puts_the_old_token_back_when_a_new_source_is_not_saved() {
        for (from, to) in [
          (SourceType::Agent, SourceType::TrueNas),
          (SourceType::TrueNas, SourceType::Agent),
        ] {
          let folder = tempfile::tempdir().unwrap();
          let keyring = Arc::default();
          let monitor = open_with(&folder, &keyring);
          let host = |source| Host::new("box", "127.0.0.1:1", source).unwrap();
          monitor.add_host(host(from), "old").unwrap();
          keyring.save(&host(from), "old").unwrap();
          block_settings(&folder);
          assert!(monitor.edit_host("box", host(to), "new").is_err());
          assert_eq!(keyring.token(&host(from)).as_deref(), Some("old"));
          assert_eq!(monitor.settings().hosts()[0].source(), from);
          assert!(monitor.watches()[0].task.is_some());
          if to == SourceType::TrueNas {
            *lock(&keyring.saves_left) = Some(1);
            let error = monitor.edit_host("box", host(to), "new").unwrap_err();
            assert!(matches!(error, Error::TokenLost { .. }), "{error}");
          }
        }
      }

      #[test]
      fn it_renames_a_host_in_place_and_keeps_its_history() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        for name in ["pi", "nas"] {
          let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
        }
        let at = mako_model::now();
        monitor
          .store
          .record("pi", &[Reading::default().with_at(at).with_cpu(Some(5.0))])
          .unwrap();
        let berry = Host::new("berry", "127.0.0.1:2", SourceType::Ssh).unwrap();
        monitor.edit_host("pi", berry, "").unwrap();
        let hosts = monitor.hosts();
        assert_eq!(hosts[0].host().name(), "berry");
        assert_eq!(hosts[0].host().color(), Gem::Blue);
        assert_eq!(hosts[0].last_seen(), Some(at));
        let taken = Host::new("nas", "127.0.0.1:2", SourceType::Ssh).unwrap();
        assert!(monitor.edit_host("berry", taken, "").is_err());
        assert_eq!(monitor.hosts().len(), 2);
      }
    }

    mod follow_agents {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_finds_each_host_by_its_name_also_in_another_list() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        monitor.set_collecting(false);
        for name in ["a", "b", "c", "d"] {
          let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
        }
        let mut same = monitor.hosts();
        // One host is gone, and the next two changed places.
        let mut other = monitor.hosts();
        other.remove(0);
        other.swap(0, 1);
        for watch in monitor.watches().iter() {
          let mut state = lock(&watch.state);
          let failure = state.host().name().clone();
          state.apply(&Event::Look(Err(failure)));
        }
        for shown in [&mut same, &mut other] {
          assert!(monitor.follow_agents(shown));
          for host in shown.iter() {
            assert_eq!(host.look_failure().as_ref(), Some(host.host().name()));
          }
          assert!(!monitor.follow_agents(shown));
        }
      }

      #[test]
      fn it_shows_no_approval_while_nobody_can_hear_the_agent() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        // What a paused window has on screen.
        wait("no stats", || lab.state("box").snapshot().is_some());
        let mut shown = lab.monitor.hosts();
        let requests = lab.state("box").protected().unwrap().clone();
        lab.monitor.set_collecting(false);
        assert_eq!(lab.state("box").approval(), Some(Approval::NotKnown));
        assert!(lab.state("box").protected().is_none());
        assert_eq!(
          lab.use_approval(&requests),
          ProtectedError::NotSent(mako_sources::NotSent::NotConnected)
        );
        assert!(lab.monitor.follow_agents(&mut shown));
        assert_eq!(shown[0].approval(), Some(Approval::NotKnown));
        assert!(shown[0].is_online() && !lab.monitor.follow_agents(&mut shown));

        lab.monitor.set_collecting(true);
        lab.until_approved("box", &known);
        assert!(lab.monitor.follow_agents(&mut shown));
        let requests = lab.state("box").protected().unwrap().clone();
        agent.leave();
        lab.until("box", &Approval::NotKnown);
        assert_eq!(
          lab.use_approval(&requests),
          ProtectedError::NotSent(mako_sources::NotSent::NotConnected)
        );
        assert!(lab.monitor.follow_agents(&mut shown));
        assert_eq!(shown[0].approval(), Some(Approval::NotKnown));
        assert!(shown[0].host().approval().is_some() && shown[0].snapshot().is_some());
        agent.return_as("26.12.4");
        lab.until_approved("box", &known);
        assert!(!agent.script().heard.concat().contains("protected"));
      }
    }

    mod follow_collecting {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_does_what_was_asked_during_an_edit_of_the_display() {
        for (is_layout, fails) in [(false, false), (false, true), (true, false), (true, true)] {
          let folder = tempfile::tempdir().unwrap();
          let monitor = open(&folder);
          let host = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
          if fails {
            block_settings(&folder);
          }
          for collecting in [false, true] {
            std::thread::scope(|scope| {
              let hide = || {
                monitor.ask_collecting(collecting);
                // It must not give up while the edit runs, so the edit holds what it waits for.
                assert!(monitor.displays.try_lock().is_err());
                let (tell, started) = std::sync::mpsc::channel();
                let monitor = &monitor;
                scope.spawn(move || {
                  tell.send(()).unwrap();
                  monitor.follow_collecting();
                });
                started.recv().unwrap();
              };
              let result = if is_layout {
                monitor.change_layout("pi", &[], |_| {
                  hide();
                  None
                })
              } else {
                monitor.change_host("pi", |host| {
                  hide();
                  host.with_color(Gem::Pink)
                })
              };
              assert_eq!(result.is_err(), fails);
            });
            assert_eq!(monitor.watches()[0].task.is_some(), collecting);
          }
        }
      }

      #[test]
      fn it_waits_for_a_write_with_the_list_free_and_never_starts_a_second_watch() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        monitor.add_host(host, "").unwrap();
        monitor.set_collecting(false);
        let is_writing = Arc::new(AtomicBool::new(false));
        let (tell, started) = std::sync::mpsc::channel();
        let (let_end, may_end) = std::sync::mpsc::channel();
        let task = {
          let is_writing = is_writing.clone();
          // As a watch that waits for the database, which nothing can abort.
          monitor.runtime.spawn(async move {
            tokio::task::block_in_place(|| {
              is_writing.store(true, Ordering::SeqCst);
              tell.send(()).unwrap();
              may_end.recv().unwrap();
              is_writing.store(false, Ordering::SeqCst);
            });
          })
        };
        started.recv().unwrap();
        monitor.watches()[0].task = Some(task);
        let has_task = || {
          let watches = monitor.watches.try_lock().ok()?;
          Some(watches[0].task.is_some())
        };
        std::thread::scope(|scope| {
          let hiding = scope.spawn(|| monitor.follow_collecting());
          wait("the list is locked", || has_task() == Some(false));
          monitor.ask_collecting(true);
          // It returns at once, and the other thread does what was asked.
          monitor.follow_collecting();
          assert!(!hiding.is_finished());
          assert!(is_writing.load(Ordering::SeqCst));
          assert_eq!(has_task(), Some(false));
          let_end.send(()).unwrap();
        });
        assert!(!is_writing.load(Ordering::SeqCst));
        assert_eq!(has_task(), Some(true));
      }
    }

    mod forget_approval {
      use mako_model::Offer;
      use mako_sources::agent_stand_in::StandIn as Agent;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_forgets_an_approval_that_the_agent_does_not_answer_for() {
        let lab = Lab::new();
        let (_agent, known) = lab.add("box");
        lab.until_approved("box", &known);
        let silence = Event::Approval(mako_sources::Approval::NoAnswer);
        lock(&lab.monitor.watches()[0].state).apply(&silence);
        assert_eq!(lab.state("box").approval(), Some(Approval::NotKnown));
        lab.monitor.forget_approval("box").unwrap();
        let is_forgotten = || {
          assert_eq!(lab.saved("box"), None);
          assert_eq!(lab.state("box").approval(), Some(Approval::Never));
          let left = lab.monitor.left_approvals();
          assert_eq!(left.len(), 1);
          assert_eq!(
            (left[0].id, left[0].host.as_str(), left[0].why),
            (known.id, "box", LeftReason::Forgotten)
          );
        };
        is_forgotten();
        // The answer comes late, also on the next connection.
        let answer = Event::Approval(mako_sources::Approval::Approved(known.id));
        for _ in 0..2 {
          lock(&lab.monitor.watches()[0].state).apply(&answer);
          is_forgotten();
          wait("no stats", || lab.state("box").is_online());
        }
        is_forgotten();
      }

      #[test]
      fn it_forgets_only_a_lost_approval_and_tells_the_agent_nothing() {
        let (folder, runtime) = (tempfile::tempdir().unwrap(), Runtime::new().unwrap());
        let (key, keyring) = (Key::random().unwrap(), Arc::<StandIn>::default());
        *lock(&keyring.own_key) = Some(key.to_text().to_string());
        let agent = runtime.block_on(Agent::start("26.12.3", None));
        agent.script().offer = Some(Offer::Offered);
        let known = agent.approve(key.public());
        let host = Host::new("box", &agent.address, SourceType::Agent).unwrap();
        let monitor = open_with(&folder, &keyring);
        let state = || monitor.hosts()[0].approval().unwrap();
        monitor.add_host(host.with_approval(Some(known.clone())), "").unwrap();
        wait("not approved", || state() == Approval::Approved);
        assert!(monitor.forget_approval("box").is_err());
        assert!(monitor.forget_approval("shed").is_err());
        monitor.set_collecting(false);
        assert!(monitor.forget_approval("box").is_err());
        monitor.set_collecting(true);
        wait("not approved", || state() == Approval::Approved);
        agent.take_back();
        wait("not lost", || matches!(state(), Approval::Lost(_)));

        let path = folder.path().join("config.toml");
        let settings = std::fs::read(&path).unwrap();
        block_settings(&folder);
        assert!(monitor.forget_approval("box").is_err());
        assert!(matches!(state(), Approval::Lost(_)));
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, settings).unwrap();
        agent.script().heard.clear();
        monitor.forget_approval("box").unwrap();
        assert_eq!(state(), Approval::Never);
        // It says so also when the agent lists this Mako again.
        agent.approve(key.public());
        wait("no stats", || agent.script().heard.len() >= 2);
        wait("no greeting", || {
          monitor.hosts()[0].offering() == crate::Offering::Offered
        });
        assert_eq!(state(), Approval::Never);
        assert!(!agent.script().heard.concat().contains("prove"));
        drop(monitor);
        assert_eq!(
          open_with(&folder, &keyring).hosts()[0].approval(),
          Some(Approval::Never)
        );
      }
    }

    mod move_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reorders_the_hosts_and_remembers_it() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        for name in ["a", "b", "c"] {
          let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
        }
        monitor.move_host("c", -1).unwrap();
        let order = |monitor: &Monitor| {
          monitor
            .hosts()
            .iter()
            .map(|host| host.host().name().clone())
            .collect::<String>()
        };
        assert_eq!(order(&monitor), "acb");
        drop(monitor);
        assert_eq!(order(&open(&folder)), "acb");
      }
    }

    mod remove_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_a_host_when_the_settings_fail() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = named(&folder, &Arc::default());
        block_settings(&folder);
        monitor.remove_host("nas").unwrap_err();
        assert_eq!(monitor.hosts().len(), 1);
        assert!(monitor.watches()[0].task.is_some());
      }

      #[test]
      fn it_names_the_key_beside_what_went_wrong_in_the_keyring() {
        for has_made_key in [false, true] {
          let folder = tempfile::tempdir().unwrap();
          let keyring: Arc<StandIn> = Arc::default();
          let monitor = named(&folder, &keyring);
          if !has_made_key {
            monitor.edit_host("nas", nas("nas", "127.0.0.1:1"), "2-key").unwrap();
          }
          keyring.is_locked.store(true, Ordering::SeqCst);
          let removal = monitor.remove_host("nas").unwrap();
          assert!(removal.keyring.is_some());
          assert_eq!(removal.left.is_some(), has_made_key);
          assert!(monitor.hosts().is_empty());
          assert!(monitor.settings().hosts().is_empty());
        }
      }

      #[test]
      fn it_names_the_key_that_it_leaves_behind() {
        let folder = tempfile::tempdir().unwrap();
        let keyring = Arc::default();
        let monitor = named(&folder, &keyring);
        assert_eq!(monitor.edit_host("nas", nas("tank", "127.0.0.1:1"), "").unwrap(), None);
        monitor.store.trust("tank", "abc").unwrap();
        assert_eq!(monitor.edit_host("tank", nas("tank", "127.0.0.1:2"), "").unwrap(), None);
        drop(monitor);
        let monitor = open_with(&folder, &keyring);
        let removal = monitor.remove_host("tank").unwrap();
        assert_eq!(removal.left, left("127.0.0.1:2"));
        assert!(removal.keyring.is_none());
      }
    }

    mod saved_host {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_knows_the_owner_that_a_watch_saved() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = nas("nas", "127.0.0.1:1");
        monitor.add_host(host.clone(), "1-key").unwrap();
        let task = monitor.watches()[0].task.as_ref().unwrap().id();
        save_owner(&monitor.file, &monitor.settings, "nas", "sam".into()).unwrap();
        assert_eq!(monitor.watches()[0].task.as_ref().unwrap().id(), task);
        assert_eq!(monitor.saved_host(host.clone()).key_owner().as_deref(), Some("sam"));
        save_owner(&monitor.file, &monitor.settings, "nas", "s\0m".into()).unwrap_err();
        save_owner(&monitor.file, &monitor.settings, "gone", "alex".into()).unwrap_err();
        assert_eq!(monitor.saved_host(host).key_owner().as_deref(), Some("sam"));
        assert_eq!(saved_owner(&monitor).0.as_deref(), Some("sam"));
      }
    }

    mod set_collecting {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_stops_and_restarts_every_watch() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        for name in ["pi", "nas"] {
          let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
        }
        let has_task = || [0, 1].map(|index| monitor.watches()[index].task.is_some());
        monitor.set_collecting(false);
        assert_eq!(has_task(), [false; 2]);
        monitor.set_collecting(true);
        assert_eq!(has_task(), [true; 2]);
      }

      #[test]
      fn it_waits_for_the_end_of_a_change_and_follows_the_newest_request() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = |name| Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
        monitor.add_host(host("pi"), "").unwrap();
        let failed = monitor.change::<()>(|| {
          monitor.stop_watch("pi");
          monitor.set_collecting(true);
          assert!(monitor.watches()[0].task.is_none());
          Err(Error::Token("no".into()))
        });
        assert!(failed.is_err());
        assert!(monitor.watches()[0].task.is_some());
        monitor
          .change(|| {
            monitor.set_collecting(false);
            assert!(monitor.watches()[0].task.is_some());
            Ok(())
          })
          .unwrap();
        assert!(monitor.watches()[0].task.is_none());
        monitor.add_host(host("nas"), "").unwrap();
        monitor.edit_host("nas", host("box"), "").unwrap();
        assert!(monitor.watches().iter().all(|watch| watch.task.is_none()));
      }
    }

    mod set_docs_tab {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_remembers_what_the_page_of_a_host_showed() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        for name in ["a", "b"] {
          let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
        }
        monitor.set_docs_tab("a", true, DocsTab::Software).unwrap();
        let renamed = Host::new("c", "127.0.0.1:1", SourceType::Ssh).unwrap();
        monitor.edit_host("a", renamed, "").unwrap();
        drop(monitor);
        let settings = open(&folder).settings();
        let shown = settings.hosts().iter().map(|host| (host.shows_docs(), host.docs_tab()));
        let expected = [(true, Some(DocsTab::Software)), (false, None)];
        assert_eq!(shown.collect::<Vec<_>>(), expected);
      }
    }

    mod set_panels {
      use pretty_assertions::assert_eq;

      use super::*;

      fn panels(monitor: &Monitor) -> Vec<Option<Vec<Panel>>> {
        let settings = monitor.settings();
        settings.hosts().iter().map(Host::panels).collect()
      }

      #[test]
      fn it_keeps_them_when_the_host_gets_another_name_or_address() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = |name, address| Host::new(name, address, SourceType::Ssh).unwrap();
        monitor.add_host(host("pi", "127.0.0.1:1"), "").unwrap();
        monitor.set_panels("pi", Vec::new()).unwrap();
        monitor.edit_host("pi", host("berry", "127.0.0.1:1"), "").unwrap();
        assert_eq!(panels(&monitor), [Some(Vec::new())]);
        monitor.edit_host("berry", host("berry", "127.0.0.1:2"), "").unwrap();
        drop(monitor);
        assert_eq!(panels(&open(&folder)), [Some(Vec::new())]);
      }

      #[test]
      fn it_remembers_the_panels_of_each_host_after_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        for name in ["a", "b", "c"] {
          let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
        }
        monitor.set_panels("a", vec![Panel::Cpu, Panel::Tasks]).unwrap();
        monitor.set_panels("b", Vec::new()).unwrap();
        let expected = [Some(vec![Panel::Cpu, Panel::Tasks]), Some(Vec::new()), None];
        assert_eq!(panels(&monitor), expected);
        drop(monitor);
        assert_eq!(panels(&open(&folder)), expected);
      }
    }

    mod show {
      use pretty_assertions::assert_eq;

      use super::*;

      const FAST: Duration = Duration::from_millis(100);

      fn paces(monitor: &Monitor) -> Vec<Option<Duration>> {
        monitor.watches().iter().map(|watch| *watch.pace.borrow()).collect()
      }

      #[test]
      fn it_does_nothing_when_it_says_the_same_again() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        for name in ["pi", "nas"] {
          let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
          monitor.add_host(host, "").unwrap();
        }
        let mut pace = monitor.watches()[0].pace.subscribe();
        monitor.show(&["pi"], FAST);
        assert_eq!(paces(&monitor), [Some(FAST), None]);
        assert!(pace.has_changed().unwrap());
        pace.mark_unchanged();
        monitor.show(&["pi"], FAST);
        assert!(!pace.has_changed().unwrap());
        monitor.show(&["nas"], FAST * 20);
        assert_eq!(paces(&monitor), [None, Some(FAST * 20)]);
      }

      #[test]
      fn it_reads_this_computer_that_fast_and_no_slower_for_a_host_that_hangs() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        // It takes the connection and says nothing.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = silent.local_addr().unwrap().to_string();
        monitor
          .add_host(Host::new("mute", &address, SourceType::Agent).unwrap(), "")
          .unwrap();
        monitor.set_collecting(false);
        let desk = Host::new("desk", "", SourceType::Local).unwrap();
        monitor.add_host(desk.clone(), "").unwrap();
        // With a look from just now, Mako starts none at the real computer, which can take a minute.
        let look = Look::new(mako_model::now(), mako_model::Inventory::default());
        crate::looks::keep(&monitor.store, &desk, look, true).unwrap();
        monitor.set_collecting(true);
        monitor.show(&["mute", "desk"], FAST);
        // At one a second the thread rests that long after each reading, so no two are closer on any computer. Only the
        // first of the fast ones can come right after such a reading.
        let close = || {
          let hosts = monitor.hosts();
          let times: Vec<i64> = hosts[1].samples().iter().map(|sample| sample.at()).collect();
          times.windows(2).filter(|pair| pair[1] - pair[0] < 900).count()
        };
        wait("no fast readings", || close() > 2);
      }

      #[test]
      fn it_still_counts_after_a_pause_and_a_change_of_the_host() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = |name, address| Host::new(name, address, SourceType::Ssh).unwrap();
        monitor.add_host(host("pi", "127.0.0.1:1"), "").unwrap();
        monitor.show(&["pi"], FAST);
        monitor.set_collecting(false);
        monitor.set_collecting(true);
        assert_eq!(paces(&monitor), [Some(FAST)]);
        monitor.edit_host("pi", host("box", "127.0.0.1:2"), "").unwrap();
        assert_eq!(paces(&monitor), [Some(FAST)]);
        let state = monitor.watches()[0].state.clone();
        lock(&state).apply(&Event::CertificateChanged {
          known: "a".into(),
          presented: "b".into(),
        });
        monitor.trust_certificate("box", "b").unwrap();
        assert_eq!(paces(&monitor), [Some(FAST)]);
        assert!(!Arc::ptr_eq(&state, &monitor.watches()[0].state));
      }
    }

    mod sign_in {
      use mako_sources::{
        SignInError,
        stand_in::{self, Answer, CODE, Certificate, NEW_KEY, NEWEST, OLDER, OWNER, PASSWORD, StandIn as Server},
      };
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::{Cancel, Cause, LeftKey, Pending, Progress, SignInFailed};

      struct Lab {
        folder: tempfile::TempDir,
        keyring: Arc<StandIn>,
        monitor: Monitor,
        server: Server,
        _runtime: Runtime,
      }

      impl Lab {
        fn new(version: &'static str, asks_for_code: bool) -> Self {
          record_log();
          let runtime = Runtime::new().unwrap();
          let server = runtime.block_on(Server::start(version));
          server.script().asks_for_code = asks_for_code;
          // The key that Mako makes is the one that the server knows, so that it can log in with it.
          server.on("api_key.create", |_| {
            Answer::Result(serde_json::json!({"id":7,"key":stand_in::KEY}))
          });
          let folder = tempfile::tempdir().unwrap();
          let keyring = Arc::default();
          Self {
            monitor: open_with(&folder, &keyring),
            folder,
            keyring,
            server,
            _runtime: runtime,
          }
        }

        fn code(&self, pending: &mut Pending) -> Result<Option<LeftKey>, SignInFailed> {
          self.monitor.send_code(pending, Zeroizing::new(CODE.into()))
        }

        fn nas(&self, name: &str) -> Host {
          Host::new(name, &self.server.address, SourceType::TrueNas).unwrap()
        }

        fn pending(&self, name: Option<&str>, host: Host) -> Box<Pending> {
          match self.sign_in(name, host).unwrap() {
            Progress::Code(pending) => pending,
            Progress::Done(_) => panic!("TrueNAS asks for a code"),
          }
        }

        /// Adds the host with a pasted key, history and a certificate of its own.
        fn seed(&self) -> i64 {
          let host = self
            .nas("nas")
            .with_color(Gem::Teal)
            .with_description("Pools".into())
            .with_interface(Some("eno1".into()))
            // Known already, so that the watch does not save it in the middle of a test.
            .with_key_owner(Some(OWNER.into()));
          self.monitor.add_host(host, "3-old").unwrap();
          let certificate = self.server.script().certificate.as_ref().unwrap().fingerprint();
          self.monitor.store.trust("nas", &certificate).unwrap();
          let at = mako_model::now() - 60_000;
          let reading = Reading::default().with_at(at).with_cpu(Some(5.0));
          self.monitor.store.record("nas", &[reading]).unwrap();
          at
        }

        fn sign_in(&self, name: Option<&str>, host: Host) -> Result<Progress, SignInFailed> {
          let password = Zeroizing::new(PASSWORD.into());
          self
            .monitor
            .sign_in(name, host, OWNER, password, Cancel::default(), Computer::New)
        }
      }

      fn is_left(failed: &SignInFailed) -> bool {
        failed
          .left
          .as_ref()
          .is_some_and(|left| left.name.starts_with("Mako on "))
      }

      #[test]
      fn it_adds_a_host_that_connects_with_its_own_key() {
        for (version, asks_for_code) in [(NEWEST, false), (NEWEST, true), (OLDER, false), (OLDER, true)] {
          let lab = Lab::new(version, asks_for_code);
          match lab.sign_in(None, lab.nas("nas")).unwrap() {
            Progress::Code(mut pending) => assert_eq!(lab.code(&mut pending).unwrap(), None),
            Progress::Done(left) => {
              assert_eq!(left, None);
              assert!(!asks_for_code);
            }
          }
          let settings = lab.monitor.settings();
          let host = &settings.hosts()[0];
          assert_eq!(host.key_owner().as_deref(), Some(OWNER));
          assert!(host.key_name().as_ref().unwrap().starts_with("Mako on "));
          assert_eq!(lab.keyring.token(host).as_deref(), Some(stand_in::KEY));
          let shown = lab.server.script().certificate.as_ref().map(Certificate::fingerprint);
          assert_eq!(lab.monitor.store.certificate("nas").unwrap(), shown);
          wait("no connection", || lab.monitor.hosts()[0].is_online());
          let Lab {
            folder,
            keyring,
            monitor,
            server,
            _runtime,
          } = lab;
          drop(monitor);
          let monitor = open_with(&folder, &keyring);
          wait("no connection after a restart", || monitor.hosts()[0].is_online());
          let old_logins = if version == NEWEST { 0 } else { 2 };
          assert_eq!(server.calls("auth.login_with_api_key"), old_logins);
          assert_eq!(server.calls_with("SCRAM"), 4 - 2 * old_logins);
          assert_eq!(server.calls_with("PASSWORD_PLAIN"), 1);
          drop(monitor);
          let mut kept = format!("{:?} {}", *lock(&keyring.entries), *lock(&LOG));
          for file in std::fs::read_dir(folder.path()).unwrap() {
            // The store can delete a file of its own meanwhile, and then it holds nothing.
            if let Ok(bytes) = std::fs::read(file.unwrap().path()) {
              kept += &String::from_utf8_lossy(&bytes);
            }
          }
          for secret in [PASSWORD, CODE, "marked"] {
            assert!(!kept.contains(secret), "{secret}");
          }
        }
      }

      #[test]
      fn it_changes_a_host_of_another_source_or_leaves_it_alone() {
        let lab = Lab::new(NEWEST, false);
        let agent = Host::new("nas", "127.0.0.1:1", SourceType::Agent).unwrap();
        let known = KnownAgent {
          certificate: [1; 32].into(),
          id: mako_model::ApprovalId::random().unwrap(),
          key: [2; 32].into(),
        };
        let approved = agent.clone().with_approval(Some(known.clone()));
        lab.monitor.add_host(approved, "").unwrap();
        lab.keyring.save(&agent, "mako1-old").unwrap();
        lab.server.on("auth.login_ex", |_| {
          Answer::Result(serde_json::json!({"response_type":"AUTH_ERR"}))
        });
        lab.sign_in(Some("nas"), lab.nas("nas")).unwrap_err();
        assert_eq!(lab.keyring.token(&agent).as_deref(), Some("mako1-old"));
        assert_eq!(lab.monitor.settings().hosts()[0].source(), SourceType::Agent);
        assert!(lab.monitor.watches()[0].task.is_some());
        assert_eq!(lab.monitor.settings().hosts()[0].approval(), Some(&known));
        assert!(lab.monitor.left_approvals().is_empty());
        lab.server.on("auth.login_ex", |_| Answer::Usual);
        lab.sign_in(Some("nas"), lab.nas("nas")).unwrap();
        let left = lab.monitor.left_approvals();
        assert_eq!((left[0].id, &left[0].address), (known.id, agent.address()));
        assert_eq!(left[0].why, LeftReason::OtherSource);
        assert_eq!(lab.keyring.token(&agent), None);
        assert_eq!(lab.monitor.settings().hosts()[0].source(), SourceType::TrueNas);
      }

      #[test]
      fn it_changes_nothing_and_deletes_the_key_when_a_save_fails() {
        for name in [None, Some("nas")] {
          for part in ["keyring", "settings", "database"] {
            for is_left_there in [false, true] {
              let lab = Lab::new(NEWEST, false);
              if name.is_some() {
                lab.seed();
              }
              let before = lab.monitor.settings();
              let certificate = lab.monitor.store.certificate("nas").unwrap();
              match part {
                "keyring" => *lock(&lab.keyring.saves_left) = Some(0),
                "settings" => block_settings(&lab.folder),
                _ => break_history(&lab.folder, "INSERT ON certificates", false),
              }
              if is_left_there {
                lab.server.on("api_key.delete", |_| Answer::HangUp);
              }
              let failed = lab.sign_in(name, lab.nas("nas")).unwrap_err();
              assert!(matches!(&*failed.cause, Cause::Host(_)), "{part}: {failed}");
              assert_eq!(is_left(&failed), is_left_there, "{part}");
              assert_eq!(lab.server.calls("api_key.delete"), 1, "{part}");
              assert_eq!(lab.monitor.settings(), before, "{part}");
              assert_eq!(lab.monitor.store.certificate("nas").unwrap(), certificate, "{part}");
              let token = lab.keyring.token(&lab.nas("nas"));
              assert_eq!(token.as_deref(), name.map(|_| "3-old"), "{part}");
              assert_eq!(lab.monitor.hosts().len(), before.hosts().len());
              assert!(lab.monitor.watches().iter().all(|watch| watch.task.is_some()));
            }
          }
        }
      }

      #[test]
      fn it_ends_when_it_is_cancelled() {
        // While TrueNAS keeps Mako waiting.
        let lab = Lab::new(NEWEST, false);
        lab.server.on("auth.login_ex", |_| Answer::Silence);
        let cancel = Cancel::default();
        std::thread::scope(|scope| {
          let sign_in = scope.spawn(|| {
            let password = Zeroizing::new(PASSWORD.into());
            lab
              .monitor
              .sign_in(None, lab.nas("nas"), OWNER, password, cancel.clone(), Computer::New)
          });
          wait("no call", || lab.server.calls("auth.login_ex") == 1);
          // Other changes do not wait for the sign-in.
          let pi = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
          lab.monitor.add_host(pi, "").unwrap();
          cancel.cancel();
          let failed = sign_in.join().unwrap().unwrap_err();
          assert!(matches!(&*failed.cause, Cause::Cancelled), "{failed}");
          assert_eq!(failed.left, None);
        });
        assert_eq!(lab.server.calls("api_key.create"), 0);

        // While TrueNAS makes the key.
        for is_lost in [false, true] {
          let lab = Lab::new(NEWEST, false);
          let cancel = Cancel::default();
          let canceller = cancel.clone();
          lab.server.on("api_key.create", move |_| {
            canceller.cancel();
            if is_lost { Answer::HangUp } else { Answer::Usual }
          });
          let password = Zeroizing::new(PASSWORD.into());
          let failed = lab
            .monitor
            .sign_in(None, lab.nas("nas"), OWNER, password, cancel, Computer::New)
            .unwrap_err();
          assert_eq!(lab.server.calls("api_key.delete"), usize::from(!is_lost));
          assert_eq!(is_left(&failed), is_lost);
          if let Some(LeftKey {
            address, ..
          }) = failed.left
          {
            assert_eq!(address, lab.server.address);
          }
          assert!(lab.monitor.hosts().is_empty());
          assert!(lock(&lab.keyring.entries).is_empty());
        }
      }

      #[test]
      fn it_lets_one_of_two_adds_win() {
        let lab = Lab::new(NEWEST, true);
        lab.monitor.set_collecting(false);
        let mut first = lab.pending(None, lab.nas("nas"));
        let mut second = lab.pending(None, lab.nas("nas"));
        lab.code(&mut first).unwrap();
        lab.server.on("api_key.create", |_| Answer::Usual);
        let failed = lab.code(&mut second).unwrap_err();
        assert!(failed.to_string().contains("already a host named nas"), "{failed}");
        assert_eq!(lab.server.script().received.last().unwrap().1, serde_json::json!([8]));
        assert!(NEW_KEY.starts_with("8-"));
        assert_eq!(lab.keyring.token(&lab.nas("nas")).as_deref(), Some(stand_in::KEY));
        assert!(lab.monitor.store.certificate("nas").unwrap().is_some());
        assert_eq!(lab.monitor.hosts().len(), 1);
      }

      #[test]
      fn it_refuses_a_bad_host_before_it_signs_in() {
        let lab = Lab::new(NEWEST, false);
        lab
          .monitor
          .add_host(Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap(), "")
          .unwrap();
        lab.sign_in(None, lab.nas("pi")).unwrap_err();
        lab.sign_in(Some("gone"), lab.nas("nas")).unwrap_err();
        assert!(lab.server.script().paths.is_empty());
      }

      #[test]
      fn it_replaces_the_key_and_keeps_the_rest() {
        let lab = Lab::new(NEWEST, false);
        let at = lab.seed();
        let pi = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        lab.monitor.add_host(pi, "").unwrap();
        let host = || lab.nas("nas").with_description("Pools".into());
        // The first key was pasted, and the second is Mako's own.
        for is_made in [false, true] {
          let Progress::Done(left) = lab.sign_in(Some("nas"), host()).unwrap() else {
            panic!("TrueNAS asked for a code");
          };
          assert_eq!(
            left.map(|left| left.address),
            is_made.then(|| lab.server.address.clone())
          );
        }
        let settings = lab.monitor.settings();
        let host = &settings.hosts()[0];
        assert_eq!((host.name().as_str(), host.color()), ("nas", Gem::Teal));
        assert_eq!(host.interface().as_deref(), Some("eno1"));
        assert_eq!(lab.keyring.token(host).as_deref(), Some(stand_in::KEY));
        let kept = lab.monitor.history("nas", at - 1, at + 1, 1).unwrap();
        assert_eq!(kept.len(), 1);
        wait("no connection", || lab.monitor.hosts()[0].is_online());
      }

      #[test]
      fn it_saves_nothing_when_the_host_changed_meanwhile() {
        type Change = fn(&Lab);
        let changes: [Change; 6] = [
          |lab| {
            let agent = Host::new("nas", &lab.server.address, SourceType::Agent).unwrap();
            lab.monitor.edit_host("nas", agent, "").unwrap();
          },
          |lab| {
            let moved = Host::new("nas", "127.0.0.1:1", SourceType::TrueNas).unwrap();
            lab.monitor.edit_host("nas", moved, "").unwrap();
          },
          |lab| drop(lab.monitor.edit_host("nas", lab.nas("nas"), "4-other").unwrap()),
          |lab| lab.monitor.store.trust("nas", "abc").unwrap(),
          |lab| drop(lab.monitor.remove_host("nas").unwrap()),
          |lab| drop(lab.monitor.edit_host("nas", lab.nas("tank"), "").unwrap()),
        ];
        for (index, change) in changes.into_iter().enumerate() {
          let lab = Lab::new(NEWEST, true);
          lab.monitor.set_collecting(false);
          lab.seed();
          let mut pending = lab.pending(Some("nas"), lab.nas("nas"));
          change(&lab);
          let settings = lab.monitor.settings();
          let entries = lock(&lab.keyring.entries).clone();
          let failed = lab.code(&mut pending).unwrap_err();
          assert!(matches!(&*failed.cause, Cause::HostChanged), "{index}: {failed}");
          assert_eq!(failed.left, None);
          assert_eq!(lab.server.calls("api_key.delete"), 1, "{index}");
          assert_eq!(lab.monitor.settings(), settings, "{index}");
          assert_eq!(*lock(&lab.keyring.entries), entries, "{index}");
        }
      }

      #[test]
      fn it_sends_no_login_to_another_certificate_after_the_sign_in() {
        let lab = Lab::new(NEWEST, false);
        lab.monitor.set_collecting(false);
        lab.sign_in(None, lab.nas("nas")).unwrap();
        let before = lab.server.script().received.len();
        lab.server.script().certificate = Some(Certificate::self_signed());
        lab.monitor.set_collecting(true);
        wait("no notice", || {
          matches!(lab.monitor.hosts()[0].status(), Status::CertificateChanged { .. })
        });
        assert_eq!(lab.server.script().received.len(), before);
      }

      #[test]
      fn it_starts_at_a_new_address_with_no_certificate() {
        let lab = Lab::new(NEWEST, false);
        let old = Host::new("nas", "127.0.0.1:1", SourceType::TrueNas).unwrap();
        lab.monitor.add_host(old, "3-old").unwrap();
        lab.monitor.store.trust("nas", "abc").unwrap();
        lab.sign_in(Some("nas"), lab.nas("nas")).unwrap();
        let shown = lab.server.script().certificate.as_ref().map(Certificate::fingerprint);
        assert_eq!(lab.monitor.store.certificate("nas").unwrap(), shown);
      }

      #[test]
      fn it_uses_the_saved_certificate_of_a_host_at_the_same_address() {
        for name in [None, Some("nas")] {
          let lab = Lab::new(NEWEST, false);
          lab.monitor.set_collecting(false);
          lab.seed();
          lab.server.script().certificate = Some(Certificate::self_signed());
          let host = lab.nas(name.unwrap_or("second"));
          let failed = lab.sign_in(name, host).unwrap_err();
          assert!(matches!(
            &*failed.cause,
            Cause::SignIn(SignInError::Connection(mako_sources::Error::CertificateChanged { .. }))
          ));
          assert!(matches!(
            lab.monitor.hosts()[0].status(),
            Status::CertificateChanged { .. }
          ));
          assert!(lab.server.script().received.is_empty());
          assert_eq!(lab.monitor.hosts().len(), 1);
        }
      }
    }

    mod trust_certificate {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_trusts_what_a_truenas_host_shows_and_connects_again() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let changed = Event::CertificateChanged {
          known: "old".into(),
          presented: "new".into(),
        };
        let host = Host::new("nas", "127.0.0.1:1", SourceType::TrueNas).unwrap();
        let state = Arc::new(Mutex::new(HostState::new(host, None, Vec::new())));
        lock(&state).apply(&changed);
        monitor.watches().push(Watch {
          pace: tokio::sync::watch::Sender::new(None),
          state,
          task: Some(monitor.runtime.spawn(async {})),
        });
        let is_waiting = || matches!(monitor.hosts()[0].status(), Status::CertificateChanged { .. });
        let error = monitor.trust_certificate("nas", "seen before").unwrap_err();
        assert!(matches!(error, Error::CertificateMoved(_)), "{error}");
        assert_eq!(monitor.store.certificate("nas").unwrap(), None);
        assert!(is_waiting());
        break_history(&folder, "INSERT ON certificates", false);
        monitor.trust_certificate("nas", "new").unwrap_err();
        assert_eq!(monitor.store.certificate("nas").unwrap(), None);
        assert!(is_waiting() || monitor.watches()[0].task.is_some());
        sql(&folder, "DROP TRIGGER broken");
        // The source that started again cannot connect, and must not say so between the next two lines.
        let task = monitor.watches()[0].task.take().unwrap();
        task.abort();
        monitor.runtime.block_on(task).ok();
        lock(&monitor.watches()[0].state).apply(&changed);
        monitor.trust_certificate("nas", "new").unwrap();
        assert_eq!(monitor.store.certificate("nas").unwrap().as_deref(), Some("new"));
        assert!(!is_waiting());
      }
    }

    mod update_agent {
      use mako_model::{UpdateOrders, UpdateState};
      use mako_sources::agent_stand_in::StandIn as Agent;
      use pretty_assertions::assert_eq;

      use super::*;
      use crate::AgentUpdate;

      const NEW: &str = "26.12.3";
      const OLD: &str = "26.12.2";

      struct Lab {
        agent: Agent,
        monitor: Monitor,
        _folder: tempfile::TempDir,
        _runtime: Runtime,
      }

      impl Lab {
        /// Connects to an agent at `OLD` that does this with an order.
        fn new(answer: Option<UpdateOrders>) -> Self {
          let runtime = Runtime::new().unwrap();
          let folder = tempfile::tempdir().unwrap();
          let lab = Self {
            agent: runtime.block_on(Agent::start(OLD, answer)),
            monitor: open(&folder),
            _folder: folder,
            _runtime: runtime,
          };
          lab.monitor.add_host(lab.host("box"), "").unwrap();
          lab.connected();
          lab
        }

        fn connected(&self) {
          wait("no connection", || {
            let host = &self.monitor.hosts()[0];
            host.is_online() && host.snapshot().is_some()
          });
        }

        fn host(&self, name: &str) -> Host {
          Host::new(name, &self.agent.address, SourceType::Agent).unwrap()
        }

        /// Sends the order and waits until the agent has it.
        fn order(&self, count: usize) {
          assert_eq!(self.monitor.update_agent("box"), Ok(()));
          wait("no order", || self.agent.script().orders == count);
        }

        fn until(&self, update: &AgentUpdate) {
          wait(&format!("never {update:?}"), || self.update().as_ref() == Some(update));
        }

        fn update(&self) -> Option<AgentUpdate> {
          self.monitor.hosts()[0]
            .agent()
            .as_ref()
            .map(|agent| agent.update().clone())
        }

        fn version(&self) -> Option<String> {
          self.monitor.hosts()[0]
            .agent()
            .as_ref()
            .map(|agent| agent.version().clone())
        }
      }

      fn failed(reason: &str) -> UpdateState {
        UpdateState::Failed(reason.into())
      }

      #[test]
      fn it_believes_an_agent_that_is_back_with_the_same_version() {
        let lab = Lab::new(Some(UpdateOrders::Accepted));
        lab.agent.say(1, UpdateState::Installing);
        lab.until(&AgentUpdate::Installing);
        lab.agent.hang_up();
        lab.until(&AgentUpdate::Restarting);
        lab.until(&AgentUpdate::Installing);
        lab.agent.leave();
        lab.until(&AgentUpdate::Restarting);
        lab.agent.say(1, failed("no space"));
        lab.agent.script().is_away = false;
        lab.until(&AgentUpdate::Failed("no space".into()));
        assert!(lab.monitor.hosts()[0].is_online());
      }

      #[test]
      fn it_does_not_count_a_pause_as_time_that_an_agent_was_gone() {
        let lab = Lab::new(Some(UpdateOrders::Accepted));
        lab.agent.say(1, UpdateState::Installing);
        lab.until(&AgentUpdate::Installing);
        lab.agent.leave();
        lab.until(&AgentUpdate::Restarting);
        lab.monitor.set_collecting(false);
        if let Some(agent) = &mut lock(&lab.monitor.watches()[0].state).agent {
          agent.since -= Duration::from_secs(600);
        }
        lab.monitor.set_collecting(true);
        assert_eq!(lab.update(), Some(AgentUpdate::Restarting));
      }

      #[test]
      fn it_follows_an_update_through_the_restart_in_every_mako() {
        let lab = Lab::new(Some(UpdateOrders::Accepted));
        let folder = tempfile::tempdir().unwrap();
        let other = open(&folder);
        other.add_host(lab.host("other"), "").unwrap();
        wait("no connection", || other.hosts()[0].is_online());
        let others = || other.hosts()[0].agent().as_ref().unwrap().update().clone();
        // Two presses at once.
        let sent = std::thread::scope(|scope| {
          let presses = [(); 2].map(|()| scope.spawn(|| lab.monitor.update_agent("box")));
          presses.map(|press| press.join().unwrap())
        });
        assert_eq!(sent.iter().filter(|sent| sent.is_ok()).count(), 1);
        assert_eq!(lab.update(), Some(AgentUpdate::Sent));
        lab.agent.say(1, UpdateState::Installing);
        lab.until(&AgentUpdate::Installing);
        wait("the other Mako sees nothing", || others() == AgentUpdate::Installing);
        for sent in [lab.monitor.update_agent("box"), other.update_agent("other")] {
          assert_eq!(sent, Err(NoOrder::Updating));
        }
        lab.agent.leave();
        lab.until(&AgentUpdate::Restarting);
        wait("the other Mako sees no restart", || others() == AgentUpdate::Restarting);
        assert!(matches!(lab.monitor.hosts()[0].status(), Status::Restarting(_)));
        assert_eq!(lab.monitor.update_agent("box"), Err(NoOrder::NotConnected));
        lab.agent.return_as(NEW);
        lab.until(&AgentUpdate::None);
        assert_eq!(lab.version().as_deref(), Some(NEW));
        assert_eq!(lab.agent.script().orders, 1);
      }

      #[test]
      fn it_forgets_an_update_when_the_host_is_another_one() {
        for state in [AgentUpdate::Sent, AgentUpdate::Restarting] {
          let lab = Lab::new(Some(UpdateOrders::Accepted));
          let begin = |name: &str| {
            lab.agent.script().is_away = false;
            lab.connected();
            if state == AgentUpdate::Sent {
              assert_eq!(lab.monitor.update_agent(name), Ok(()));
            } else {
              lab.agent.say(1, UpdateState::Installing);
              lab.until(&AgentUpdate::Installing);
              lab.agent.leave();
            }
            lab.until(&state);
          };
          let unreachable = |name| Host::new(name, "127.0.0.1:1", SourceType::Agent).unwrap();
          begin("box");
          lab.agent.leave();
          lab.monitor.edit_host("box", lab.host("new"), "").unwrap();
          assert_eq!(lab.update(), None);
          begin("new");
          lab.monitor.edit_host("new", unreachable("new"), "").unwrap();
          assert_eq!(lab.update(), None);
          lab.monitor.remove_host("new").unwrap();
          lab.monitor.add_host(unreachable("new"), "").unwrap();
          assert_eq!(lab.update(), None);
        }
      }

      #[test]
      fn it_has_no_answer_when_the_connection_breaks_first() {
        let lab = Lab::new(Some(UpdateOrders::Accepted));
        lab.agent.say(1, failed("no space"));
        lab.until(&AgentUpdate::Failed("no space".into()));
        lab.order(1);
        lab.agent.hang_up();
        lab.until(&AgentUpdate::NoAnswer);
        // The agent repeats the old failure to the new connection, and gets no order there.
        lab.connected();
        assert_eq!(lab.update(), Some(AgentUpdate::NoAnswer));
        assert_eq!(lab.agent.script().orders, 1);
        lab.agent.leave();
        wait("still online", || !lab.monitor.hosts()[0].is_online());
        lab.agent.say(2, failed("no space"));
        lab.agent.script().is_away = false;
        lab.until(&AgentUpdate::Failed("no space".into()));
      }

      #[test]
      fn it_leaves_no_host_in_the_middle_of_an_update_after_a_pause() {
        for state in [AgentUpdate::Sent, AgentUpdate::Installing, AgentUpdate::Restarting] {
          for is_done in [false, true] {
            let lab = Lab::new(Some(UpdateOrders::Accepted));
            if state == AgentUpdate::Sent {
              lab.order(1);
            } else {
              lab.agent.say(1, UpdateState::Installing);
              lab.until(&AgentUpdate::Installing);
            }
            if state == AgentUpdate::Restarting {
              lab.agent.leave();
            }
            lab.until(&state);
            lab.monitor.set_collecting(false);
            lab.agent.return_as(if is_done { NEW } else { OLD });
            lab.monitor.set_collecting(true);
            let expected = if state == AgentUpdate::Sent && !is_done {
              AgentUpdate::NoAnswer
            } else {
              AgentUpdate::None
            };
            lab.until(&expected);
            lab.connected();
            assert_eq!(lab.update(), Some(expected));
          }
        }
      }

      /// As somebody does who updates every agent at once.
      #[test]
      fn it_passes_over_a_host_that_has_not_approved_this_mako_and_says_so() {
        let lab = super::Lab::new();
        let add = |name: &str, guards: bool, is_approved: bool| {
          let agent = lab.agent();
          {
            let mut script = agent.script();
            (script.answer, script.guards) = (Some(UpdateOrders::Accepted), guards);
          }
          let known = is_approved.then(|| agent.approve(lab.key.public()));
          lab.add_with(name, &agent, known);
          agent
        };
        let agents = [
          add("approved", true, true),
          add("held back", true, false),
          add("older", false, false),
        ];
        lab.until_details("approved", Details::Open);
        lab.until_details("held back", Details::HeldBack);
        lab.until_details("older", Details::Unguarded);
        wait("offline", || lab.monitor.hosts().iter().all(HostState::is_online));
        let order = || ["approved", "held back", "older"].map(|name| lab.monitor.update_agent(name));
        assert_eq!(order(), [Ok(()), Err(NoOrder::NotApproved), Ok(())]);
        wait("no order", || [0, 2].iter().all(|at| agents[*at].script().orders == 1));
        for agent in &agents {
          agent.say(1, UpdateState::Newest);
        }
        let is_done = |name: &str| !lab.state(name).agent().as_ref().unwrap().is_updating();
        wait("still updating", || is_done("approved") && is_done("older"));
        agents[0].take_back();
        lab.until_details("approved", Details::HeldBack);
        assert_eq!(order(), [Err(NoOrder::NotApproved), Err(NoOrder::NotApproved), Ok(())]);
        wait("no order", || agents[2].script().orders == 2);
        assert_eq!([0, 1].map(|at| agents[at].script().orders), [1, 0]);

        // Nobody knows yet whether it still approves this Mako.
        lab.monitor.set_collecting(false);
        assert_eq!(lab.monitor.update_agent("approved"), Err(NoOrder::NotDecided));
      }

      #[test]
      fn it_reads_an_agent_at_the_first_release_and_connects_once_that_is_updated() {
        let lab = Lab::new(None);
        lab.agent.leave();
        lab.agent.script().secret = Some("secret".into());
        lab.agent.script().is_away = false;
        wait("not refused", || match lab.monitor.hosts()[0].status() {
          Status::Offline(reason) => reason.contains("mako-agent update"),
          _ => false,
        });
        lab.agent.script().secret = None;
        lab.agent.script().answer = Some(UpdateOrders::Accepted);
        lab.agent.return_as(NEW);
        wait("no new version", || lab.version().as_deref() == Some(NEW));
        wait("not connected", || lab.monitor.hosts()[0].is_online());
      }

      #[test]
      fn it_sends_nothing_where_no_order_belongs() {
        for answer in [None, Some(UpdateOrders::Off), Some(UpdateOrders::Impossible)] {
          let lab = Lab::new(answer);
          let hosts = lab.monitor.hosts();
          assert_eq!(hosts[0].agent().as_ref().unwrap().orders(), answer);
          assert_eq!(lab.version().as_deref(), Some(OLD));
          assert_eq!(lab.monitor.update_agent("box"), Err(NoOrder::NotTaken));
          assert_eq!(lab.monitor.update_agent("nobody"), Err(NoOrder::NotConnected));
        }
        let lab = Lab::new(Some(UpdateOrders::Accepted));
        let pi = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        lab.monitor.add_host(pi, "").unwrap();
        assert_eq!(lab.monitor.update_agent("pi"), Err(NoOrder::NotConnected));
        assert!(lab.monitor.hosts()[1].agent().is_none());
        lab.agent.leave();
        wait("still online", || !lab.monitor.hosts()[0].is_online());
        assert_eq!(lab.monitor.update_agent("box"), Err(NoOrder::NotConnected));
        assert_eq!(lab.agent.script().orders, 0);
      }

      #[test]
      fn it_shows_each_result_and_takes_a_new_order_after_it() {
        let lab = Lab::new(Some(UpdateOrders::Accepted));
        lab.agent.say(1, failed("no space"));
        lab.until(&AgentUpdate::Failed("no space".into()));
        lab.order(1);
        // The old failure is no answer to this order.
        assert_eq!(lab.update(), Some(AgentUpdate::Sent));
        lab.agent.say(2, failed("no space"));
        lab.until(&AgentUpdate::Failed("no space".into()));
        lab.order(2);
        lab.agent.say(3, UpdateState::Installing);
        lab.agent.say(3, UpdateState::Newest);
        lab.until(&AgentUpdate::Newest);
        lab.order(3);
      }
    }

    mod wait_until {
      use super::*;

      fn monitor(folder: &tempfile::TempDir) -> Monitor {
        let monitor = open(folder);
        let host = Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap();
        monitor.add_host(host, "").unwrap();
        monitor.set_collecting(false);
        monitor
      }

      #[test]
      fn it_is_not_woken_by_its_own_look() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = monitor(&folder);
        // The thread of the docs can still change something, but not during each look.
        monitor.wait_until("each look is a change", || {
          let changes = crate::changes();
          let mut hosts = monitor.hosts();
          monitor.follow_agents(&mut hosts);
          let _ = (monitor.docs(), monitor.petitions(), monitor.telling());
          let _ = (monitor.agent_log("pi", None), monitor.settings(), monitor.watcher());
          !changes.has_changed().unwrap()
        });
      }

      #[test]
      fn it_sees_what_another_thread_does() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = monitor(&folder);
        std::thread::scope(|scope| {
          let (looked, first) = std::sync::mpsc::channel();
          let monitor = &monitor;
          scope.spawn(move || {
            first.recv().unwrap();
            monitor.set_color("pi", Gem::Pink).unwrap();
          });
          monitor.wait_until("no new color", || {
            let is_so = monitor.hosts()[0].host().color() == Gem::Pink;
            let _ = looked.send(());
            is_so
          });
        });
      }
    }

    mod watch {
      use mako_model::{Entry, EntryKind, Offer, Response};
      use mako_sources::stand_in::{Answer, Certificate};
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_asks_for_the_gap_before_a_saved_reading_from_the_future() {
        let lab = Lab::new();
        let agent = lab.agent();
        lab.add_with("box", &agent, None);
        wait("no stats", || lab.state("box").snapshot().is_some());
        lab.monitor.set_collecting(false);
        let now = mako_model::now();
        let readings = [now, now + 3_600_000].map(|at| Reading::default().with_at(at));
        lab.monitor.store.record("box", &readings).unwrap();
        lab.monitor.set_collecting(true);
        wait("no new connection", || agent.script().histories.len() == 2);
        assert_eq!(agent.script().histories[1], Some(now));
      }

      #[test]
      fn it_asks_again_for_history_that_it_could_not_save() {
        let lab = Lab::new();
        let agent = lab.agent();
        agent.script().is_away = true;
        lab.add_with("box", &agent, None);
        lab.monitor.set_collecting(false);
        let start = mako_model::now() - 7_200_000;
        let at = start + 3_600_000;
        lab
          .monitor
          .store
          .record("box", &[Reading::default().with_at(start)])
          .unwrap();
        break_history(&lab.folder, &format!("INSERT ON readings WHEN new.at = {at}"), false);
        agent.script().is_away = false;
        lab.monitor.set_collecting(true);
        let lose = |connections: usize| {
          wait("no stats", || lab.state("box").snapshot().is_some());
          agent.whisper(&Response::History {
            readings: vec![Reading::default().with_at(at)],
          });
          agent.whisper_text("no message".into());
          wait("no new connection", || agent.script().histories.len() == connections);
          agent.script().histories[connections - 1]
        };
        // The live readings after it are saved, and hide no gap.
        assert_eq!(lose(2), Some(start));
        assert!(lab.monitor.store.latest("box").unwrap() > Some(at));
        sql(&lab.folder, "DROP TRIGGER broken");
        assert!(lose(3) >= Some(at));
      }

      #[test]
      fn it_follows_an_approval_through_the_agent_and_the_keyring() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        assert_eq!(lab.state("box").offering(), Offering::Offered);
        agent.take_back();
        lab.until_lost("box", LostApproval::NotListed);
        let again = agent.approve(lab.key.public());
        lab.until_approved("box", &again);
        assert!(again.id != known.id);
        wait("the new ID was not saved", || lab.saved("box").as_ref() == Some(&again));
        assert_eq!(lab.state("box").host().approval(), Some(&again));

        *lock(&lab.keyring.own_key) = Some("mako-key1-damaged".into());
        agent.hang_up();
        // From here a new watch reads the agent each time, since the pause grows with each lost connection.
        lab.until_lost("box", LostApproval::DamagedKey);
        lab.lose_key();
        hide_and_show(&lab.monitor);
        lab.until_lost("box", LostApproval::NoKey);
        *lock(&lab.keyring.own_key) = Some(Key::random().unwrap().to_text().to_string());
        hide_and_show(&lab.monitor);
        lab.until_lost("box", LostApproval::AnotherKey);
        lab.keyring.is_locked.store(true, Ordering::SeqCst);
        hide_and_show(&lab.monitor);
        lab.until_lost("box", LostApproval::KeyringLocked("the keyring is locked".into()));

        lab.keyring.is_locked.store(false, Ordering::SeqCst);
        *lock(&lab.keyring.own_key) = Some(lab.key.to_text().to_string());
        agent.script().offer = None;
        hide_and_show(&lab.monitor);
        lab.until_lost("box", LostApproval::OldAgent);
        agent.script().offer = Some(Offer::Unavailable);
        hide_and_show(&lab.monitor);
        lab.until_lost("box", LostApproval::Unavailable);
        {
          let mut script = agent.script();
          script.is_old_tls = true;
          script.offer = Some(Offer::Offered);
        }
        hide_and_show(&lab.monitor);
        lab.until_lost("box", LostApproval::OldTls);
        assert_eq!(lab.state("box").offering(), Offering::OldTls);
        agent.script().is_old_tls = false;
        hide_and_show(&lab.monitor);
        lab.until_approved("box", &again);
      }

      #[test]
      fn it_saves_one_new_id_for_each_connection_and_gives_up_the_newest() {
        let lab = Lab::new();
        let (agent, _known) = lab.add("box");
        let approve = || {
          let known = agent.approve(lab.key.public());
          lab.until_approved("box", &known);
          known
        };
        let first = approve();
        wait("the new ID was not saved", || lab.saved("box").as_ref() == Some(&first));
        // Once Mako shows the last one, it is done with those before.
        let last = [approve(), approve(), approve()].into_iter().last().unwrap();
        assert_eq!(lab.saved("box"), Some(first));
        agent.hang_up();
        wait("the last ID was not saved", || lab.saved("box").as_ref() == Some(&last));

        for removes in [false, true] {
          // One of these at least is not saved.
          let newest = [approve(), approve()].into_iter().last().unwrap();
          assert!(lab.saved("box").unwrap() != newest);
          if removes {
            let seen = crate::SeenApproval::of(&lab.state("box"));
            lab.monitor.remove_approved_host("box", &seen, true).unwrap();
            wait("still approved", || agent.script().approved.is_empty());
          } else {
            let end = lab.monitor.give_up_approval("box", newest.id);
            assert_eq!(end, crate::GiveUpEnd::Gone);
            assert!(agent.script().approved.is_empty());
            assert_eq!(lab.saved("box"), None);
            lab.monitor.remove_host("box").unwrap();
            let known = agent.approve(lab.key.public());
            lab.add_with("box", &agent, Some(known));
          }
        }
      }

      /// Only an agent that says that it does not look makes Mako forget the last look.
      #[test]
      fn it_follows_the_details_and_keeps_the_look_whatever_happens_to_the_approval() {
        let lab = Lab::new();
        let agent = lab.agent();
        agent.script().guards = true;
        agent.look(look("6.1"), []);
        let known = agent.approve(lab.key.public());
        lab.add_with("box", &agent, Some(known));
        let check = |details: Details, connections: usize| {
          lab.until_details("box", details);
          wait("no stats", || lab.state("box").snapshot().is_some());
          wait("no look", || lab.state("box").look().is_some());
          let state = lab.state("box");
          assert!(state.is_online() && !state.is_slow());
          assert_eq!(agent.script().histories.len(), connections);
          wait("the look is not saved", || {
            looks::load(&lab.monitor.store, state.host()).unwrap().look().is_some()
          });
        };
        check(Details::Open, 1);
        agent.take_back();
        check(Details::HeldBack, 1);
        agent.approve(lab.key.public());
        check(Details::Open, 1);
        let again = |connections: usize| {
          // The pause would grow with each lost connection.
          hide_and_show(&lab.monitor);
          wait("no new connection", || agent.script().histories.len() == connections);
        };
        lab.lose_key();
        again(2);
        check(Details::HeldBack, 2);
        *lock(&lab.keyring.own_key) = Some(lab.key.to_text().to_string());
        again(3);
        check(Details::Open, 3);
        // The same agent in an older version, and the newer one again.
        agent.script().guards = false;
        again(4);
        check(Details::Unguarded, 4);
        agent.script().guards = true;
        again(5);
        check(Details::Open, 5);
        agent.change_certificate();
        again(6);
        check(Details::HeldBack, 6);
      }

      #[test]
      fn it_keeps_the_approval_of_each_host_apart() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        lab.add_with("box again", &agent, Some(known.clone()));
        lab.add_with("box, never approved", &agent, None);
        lab.until_approved("box again", &known);
        wait("no greeting", || {
          lab.state("box, never approved").offering() == Offering::Offered
        });
        let again = agent.approve(lab.key.public());
        for name in ["box", "box again"] {
          lab.until_approved(name, &again);
          wait("the new ID was not saved", || lab.saved(name).as_ref() == Some(&again));
        }
        let state = lab.state("box, never approved");
        assert_eq!(state.approval(), Some(Approval::Never));
        assert!(state.protected().is_none());
        assert_eq!(lab.saved("box, never approved"), None);
        lab.monitor.remove_host("box").unwrap();
        assert_eq!(lab.state("box again").approval(), Some(Approval::Approved));
      }

      #[test]
      fn it_keeps_the_look_of_an_agent_until_that_looks_no_more() {
        let folder = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let agent = runtime.block_on(Agent::start("26.12.3", None));
        let entry = Entry::new(EntryKind::Started, 1, 1).with_id("a1-1".into());
        agent.look(look("6.1"), [entry]);
        let monitor = open(&folder);
        let host = Host::new("box", &agent.address, SourceType::Agent).unwrap();
        monitor.add_host(host, "").unwrap();
        assert_eq!(
          shown_kernel(&monitor, |host| host.look().is_some()).as_deref(),
          Some("6.1")
        );
        agent.leave();
        shown_kernel(&monitor, |host| !host.is_online());
        drop(monitor);
        let monitor = open(&folder);
        assert_eq!(shown_kernel(&monitor, |_| true).as_deref(), Some("6.1"));
        {
          let mut script = agent.script();
          (script.is_away, script.look, script.looks) = (false, None, Some(false));
        }
        assert_eq!(shown_kernel(&monitor, HostState::is_online), None);
        drop(monitor);
        assert_eq!(shown_kernel(&open(&folder), |_| true), None);
      }

      #[test]
      fn it_logs_in_each_time_on_the_older_api_whatever_the_mark() {
        let runtime = Runtime::new().unwrap();
        let server = runtime.block_on(Server::start(stand_in::OLDER));
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        let host = nas("nas", &server.address).with_key_owner(Some(String::new()));
        monitor.add_host(host, stand_in::KEY).unwrap();
        wait("no name", || {
          saved_owner(&monitor).0.as_deref() == Some(stand_in::OWNER)
        });
        hide_and_show(&monitor);
        wait("no second login", || old_logins(&server) == 2);
      }

      #[test]
      fn it_looks_once_an_hour_also_on_a_new_connection() {
        let (folder, runtime) = (tempfile::tempdir().unwrap(), Runtime::new().unwrap());
        let nas = runtime.block_on(Server::start(stand_in::NEWEST));
        let system = serde_json::json!({ "cores": 4, "model": "N100", "physmem": 1024, "version": "27.0" });
        nas.on("system.info", move |_| Answer::Result(system.clone()));
        let monitor = open(&folder);
        let host = Host::new("nas", &nas.address, SourceType::TrueNas).unwrap();
        let host = host.with_key_owner(Some(stand_in::OWNER.into()));
        monitor.add_host(host, stand_in::KEY).unwrap();
        shown_kernel(&monitor, |host| host.look().is_some());
        assert_eq!(nas.calls("disk.query"), 1);
        monitor.set_collecting(false);
        let samples = monitor.hosts()[0].samples().len();
        monitor.set_collecting(true);
        // A look that is due starts after the first of these. The second comes with the next questions, 10 seconds later.
        shown_kernel(&monitor, |host| host.samples().len() > samples + 1);
        assert_eq!(nas.calls("disk.query"), 1);
      }

      #[test]
      fn it_needs_the_key_only_where_an_agent_approved_it_and_puts_it_nowhere() {
        record_log();
        let lab = Lab::new();
        let agent = lab.agent();
        lab.add_with("never", &agent, None);
        wait("no stats", || lab.state("never").snapshot().is_some());
        assert_eq!(lab.keyring.key_loads.load(Ordering::SeqCst), 0);
        let (_agent, _known) = lab.add("box");
        assert_eq!(lab.keyring.key_loads.load(Ordering::SeqCst), 1);
        wait("no stats", || lab.state("box").snapshot().is_some());
        let key = lab.key.to_text();
        // The secret half comes first, after `mako-key1-`.
        let secret = &key[10..30];
        let mut files = 0;
        for file in std::fs::read_dir(lab.folder.path()).unwrap() {
          let bytes = std::fs::read(file.unwrap().path()).unwrap();
          let text = String::from_utf8_lossy(&bytes);
          assert!(!text.contains(secret));
          files += 1;
        }
        assert!(files >= 2);
        assert!(!lock(&LOG).contains(secret));
      }

      #[test]
      fn it_reads_another_key_until_each_host_approves_the_new_one() {
        let lab = Lab::new();
        let hosts = ["one", "two", "three"].map(|name| (name, lab.add(name).0));
        lab.lose_key();
        for (name, agent) in &hosts {
          agent.hang_up();
          lab.until_lost(name, LostApproval::NoKey);
        }
        let key = mako_config::make_key(&*lab.keyring).unwrap();
        for (name, agent) in &hosts {
          agent.hang_up();
          lab.until_lost(name, LostApproval::AnotherKey);
        }
        let known = hosts[1].1.approve(key.public());
        lab
          .monitor
          .update_settings(|settings| {
            settings.with_changed_host_by("two", |host| host.with_approval(Some(known.clone())))
          })
          .unwrap();
        lab.monitor.set_collecting(false);
        lab.monitor.show_changes(lab.monitor.settings().hosts());
        lab.monitor.set_collecting(true);
        lab.until_approved("two", &known);
        lab.until_lost("one", LostApproval::AnotherKey);
        lab.until_lost("three", LostApproval::AnotherKey);
      }

      #[test]
      fn it_reads_no_token_for_an_agent_that_approved_it() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        agent.hang_up();
        lab.until_approved("box", &known);
        wait("no stats", || lab.state("box").snapshot().is_some());
        assert_eq!(lab.keyring.loads.load(Ordering::SeqCst), 0);
      }

      #[test]
      fn it_remembers_an_owner_it_could_not_save_until_it_closes() {
        let runtime = Runtime::new().unwrap();
        for renames in [false, true] {
          let server = runtime.block_on(Server::start(stand_in::NEWEST));
          let folder = tempfile::tempdir().unwrap();
          let (path, aside) = (folder.path().join("config.toml"), folder.path().join("aside"));
          let (from, to) = (path.clone(), aside.clone());
          server.on("auth.me", move |_| {
            std::fs::rename(&from, &to).unwrap();
            std::fs::create_dir(&from).unwrap();
            Answer::Usual
          });
          let keyring = Arc::default();
          let monitor = open_with(&folder, &keyring);
          monitor.add_host(nas("nas", &server.address), stand_in::KEY).unwrap();
          wait("no name", || {
            monitor.hosts()[0].host().key_owner().as_deref() == Some(stand_in::OWNER)
          });
          // Mako takes one event after the other, and a reading comes after the owner that it could not save.
          wait("no reading", || monitor.hosts()[0].snapshot().is_some());
          std::fs::remove_dir(&path).unwrap();
          std::fs::rename(&aside, &path).unwrap();
          assert_eq!(saved_owner(&monitor).0.as_deref(), Some(""));
          monitor.set_color("nas", Gem::Teal).unwrap();
          hide_and_show(&monitor);
          wait("no second login", || server.calls("auth.login_ex") == 2);
          if renames {
            monitor.edit_host("nas", nas("tank", &server.address), "").unwrap();
            wait("no third login", || server.calls("auth.login_ex") == 4);
            assert_eq!(saved_owner(&monitor).0.as_deref(), Some(stand_in::OWNER));
          } else {
            drop(monitor);
            let monitor = open_with(&folder, &keyring);
            assert_stops(&monitor, "owns this key");
            monitor.edit_host("nas", nas("nas", &server.address), "9-new").unwrap();
            assert_ne!(saved_owner(&monitor).0.as_deref(), Some(""));
          }
          assert_eq!(
            server
              .script()
              .received
              .iter()
              .filter(|(_, sent)| sent[0] == stand_in::KEY)
              .count(),
            1
          );
        }
      }

      #[test]
      fn it_replaces_the_mark_with_the_name_of_the_owner() {
        let runtime = Runtime::new().unwrap();
        let server = runtime.block_on(Server::start(stand_in::NEWEST));
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.toml");
        let marks = Arc::new(Mutex::new(Vec::new()));
        let seen = marks.clone();
        server.on("auth.login_with_api_key", move |_| {
          lock(&seen).push(std::fs::read_to_string(&path).unwrap().contains("key_owner = \"\""));
          Answer::Usual
        });
        let keyring = Arc::default();
        let monitor = open_with(&folder, &keyring);
        monitor.add_host(nas("nas", &server.address), stand_in::KEY).unwrap();
        wait("no name", || {
          monitor.settings().hosts()[0].key_owner().as_deref() == Some(stand_in::OWNER)
        });
        assert_eq!(*lock(&marks), [true]);
        hide_and_show(&monitor);
        wait("no second login", || server.calls("auth.login_ex") == 2);
        drop(monitor);
        let monitor = open_with(&folder, &keyring);
        wait("no third login", || server.calls("auth.login_ex") == 4);
        assert_eq!((old_logins(&server), server.calls("auth.me")), (1, 1));
        drop(monitor);
      }

      #[test]
      fn it_sends_a_key_the_old_way_once_when_nobody_can_name_the_owner() {
        let runtime = Runtime::new().unwrap();
        for is_lost in [false, true] {
          let server = runtime.block_on(Server::start(stand_in::NEWEST));
          if is_lost {
            server.on("auth.login_with_api_key", |_| Answer::HangUp);
          } else {
            server.on("auth.me", |_| Answer::HangUp);
          }
          let folder = tempfile::tempdir().unwrap();
          let keyring = Arc::default();
          let monitor = open_with(&folder, &keyring);
          let host = nas("nas", &server.address);
          monitor.add_host(host.clone(), stand_in::KEY).unwrap();
          assert_stops(&monitor, "owns this key");
          assert_eq!(saved_owner(&monitor).0.as_deref(), Some(""));
          hide_and_show(&monitor);
          drop(monitor);
          let monitor = open_with(&folder, &keyring);
          assert_stops(&monitor, "owns this key");

          let renewed = Certificate::self_signed();
          server.script().certificate = Some(renewed.clone());
          hide_and_show(&monitor);
          wait("no other certificate", || {
            matches!(monitor.hosts()[0].status(), Status::CertificateChanged { .. })
          });
          monitor.trust_certificate("nas", &renewed.fingerprint()).unwrap();
          assert_stops(&monitor, "owns this key");
          assert_eq!(old_logins(&server), 1);
          assert_eq!(server.calls("auth.login_ex"), 0);

          let owned = host.with_key_owner(Some(stand_in::OWNER.into()));
          monitor.edit_host("nas", owned, "").unwrap();
          wait("no login", || monitor.hosts()[0].is_online());
          assert_eq!(old_logins(&server), 1);
          assert_eq!(server.calls("auth.login_ex"), 2);
        }
      }

      #[test]
      fn it_sends_no_key_when_the_mark_cannot_be_saved() {
        let runtime = Runtime::new().unwrap();
        let server = runtime.block_on(Server::start(stand_in::NEWEST));
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        monitor.set_collecting(false);
        monitor.add_host(nas("nas", &server.address), stand_in::KEY).unwrap();
        block_settings(&folder);
        monitor.set_collecting(true);
        assert_stops(&monitor, "did not send the key");
        assert!(server.script().received.is_empty());
      }

      #[test]
      fn it_takes_an_approval_back_when_the_old_agent_answers_again() {
        let lab = Lab::new();
        let (agent, known) = lab.add("box");
        let old = agent.script().certificate.clone();
        let presented = agent.change_certificate();
        agent.script().offer = None;
        agent.hang_up();
        let changed = LostApproval::CertificateChanged {
          known: known.certificate.to_string(),
          presented,
        };
        lab.until_lost("box", changed.clone());
        assert_eq!(lab.state("box").offering(), Offering::OldAgent);
        agent.script().offer = Some(Offer::Unavailable);
        agent.hang_up();
        wait("the offer did not change", || {
          lab.state("box").offering() == Offering::Unavailable
        });
        lab.until_lost("box", changed);
        {
          let mut script = agent.script();
          script.certificate = old;
          script.offer = Some(Offer::Offered);
        }
        agent.hang_up();
        lab.until_approved("box", &known);
      }

      #[test]
      fn it_watches_a_host_whose_history_cannot_be_read() {
        let folder = tempfile::tempdir().unwrap();
        let monitor = open(&folder);
        sql(&folder, "DROP TABLE readings");
        let watch = monitor.watch(Host::new("pi", "127.0.0.1:1", SourceType::Ssh).unwrap());
        assert!(lock(&watch.state).live().is_empty());
      }
    }
  }
}
