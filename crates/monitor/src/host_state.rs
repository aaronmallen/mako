use std::{
  collections::{BTreeMap, VecDeque},
  sync::Arc,
  time::{Duration, Instant},
};

use getset::{CopyGetters, Getters};
use mako_config::{Host, SourceType};
use mako_model::{
  ApprovalId, Bytes, Interface, KnownAgent, Look, Reading, Snapshot, Update, UpdateOrders, UpdateState,
};
use mako_sources::{Approval as Heard, Event, ProtectedRequests, Stop};
use tokio::sync::mpsc::UnboundedSender;

use crate::approval::{Approval, Details, Link, LostApproval, Offering};

/// How long an agent may take to confirm an order.
const ANSWER_PATIENCE: Duration = Duration::from_secs(10);

/// How many interfaces that are gone keep their totals, in case they come back. Containers bring a new name each time.
const KEPT_INTERFACES: usize = 64;

pub const LIVE_WINDOW_MS: i64 = 120_000;

/// Counts a rate for at most this long, so a gap does not add traffic nobody measured.
const LONGEST_STEP_MS: i64 = 15_000;

/// How long an agent may be gone while it restarts.
const RESTART_PATIENCE: Duration = Duration::from_secs(120);

/// What Mako knows about the agent of a host, also while that agent is away.
#[derive(Clone, CopyGetters, Debug, Getters)]
pub struct Agent {
  /// The last thing it said about an update. It says that again to each new connection.
  heard: Option<Update>,
  /// Whether it came back as another version than the one Mako knew.
  #[getset(get_copy = "pub")]
  is_updated: bool,
  /// Whether it looks at what its host is, or nothing when it is too old for that.
  #[getset(get_copy = "pub")]
  looks: Option<bool>,
  order: UnboundedSender<()>,
  /// What it does with the order to update, or nothing when it is at 26.12.1 and takes none.
  #[getset(get_copy = "pub")]
  orders: Option<UpdateOrders>,
  /// When it was told to update, or went away to restart.
  pub(crate) since: Instant,
  #[getset(get = "pub")]
  update: AgentUpdate,
  #[getset(get = "pub")]
  version: String,
}

impl Agent {
  /// Whether an update runs, as far as Mako knows.
  pub const fn is_updating(&self) -> bool {
    matches!(
      self.update,
      AgentUpdate::Installing | AgentUpdate::Restarting | AgentUpdate::Sent
    )
  }

  /// Takes in what the agent says. `is_first` is set for the first words on a connection, which can be old.
  fn hear(&mut self, update: &Update, is_first: bool) {
    let is_known = self.heard.as_ref() == Some(update);
    // The reason can differ, since only an approved Mako hears it. A new try has a new number.
    let is_same_failure = self.heard.as_ref().is_some_and(|heard| {
      let have_failed = [heard, update].map(|update| matches!(update.state, UpdateState::Failed(_)));
      heard.attempt == update.attempt && have_failed == [true; 2]
    });
    self.heard = Some(update.clone());
    if self.update == AgentUpdate::NoAnswer && (is_first && is_known || is_same_failure) {
      return;
    }
    self.update = match &update.state {
      UpdateState::Failed(reason) => AgentUpdate::Failed(reason.clone()),
      UpdateState::Installing => AgentUpdate::Installing,
      // Another release may be out since then.
      UpdateState::Newest if !is_first || self.update == AgentUpdate::NoAnswer => AgentUpdate::Newest,
      UpdateState::Idle | UpdateState::Newest => AgentUpdate::None,
    };
  }
}

/// How the update of an agent goes, as Mako sees it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentUpdate {
  /// The reason, as the agent gave it. It is empty while Mako does not know whether the agent will tell it.
  Failed(String),
  Installing,
  /// The agent found nothing newer.
  Newest,
  /// The agent did not confirm the order. It may still have taken it.
  NoAnswer,
  None,
  /// The agent went away to restart and is still gone.
  NotBack,
  /// The approval ended before the order went out, so the agent has not had it.
  NotSent,
  Restarting,
  /// The order is on its way.
  Sent,
}

#[derive(Clone, CopyGetters, Debug, Getters)]
pub struct HostState {
  /// Absent until an agent greets Mako, and for every other source.
  #[getset(get = "pub")]
  pub(crate) agent: Option<Agent>,
  #[getset(get = "pub")]
  detail: String,
  /// The interfaces with a total that are gone now, the one that went first at the front.
  gone: VecDeque<String>,
  #[getset(get = "pub")]
  pub(crate) host: Host,
  /// Whether the agent answered last and had no reading.
  is_slow: bool,
  /// Whether this connection has not yet said anything about an update.
  is_update_awaited: bool,
  #[getset(get_copy = "pub")]
  last_seen: Option<i64>,
  /// What the agent said about approval on this connection.
  link: Link,
  #[getset(get = "pub")]
  live: Arc<VecDeque<Reading>>,
  /// What the host is and what runs on it, as the last look that worked saw it.
  #[getset(get = "pub")]
  pub(crate) look: Option<Arc<Look>>,
  /// Why the newest look failed, if it did.
  #[getset(get = "pub")]
  look_failure: Option<String>,
  #[getset(get = "pub")]
  samples: Arc<VecDeque<Arc<Sample>>>,
  snapshot: Arc<Option<Snapshot>>,
  #[getset(get = "pub")]
  status: Status,
  #[getset(get = "pub")]
  totals: BTreeMap<String, (f64, f64)>,
  /// The approval that the agent took off its list and could not save. It is still in the file of the agent.
  unsaved: Option<ApprovalId>,
}

impl HostState {
  pub fn new(host: Host, last_seen: Option<i64>, recent: Vec<Reading>) -> Self {
    Self {
      agent: None,
      detail: match host.source() {
        SourceType::Local => "waiting for first reading".into(),
        SourceType::Agent | SourceType::Ssh | SourceType::TrueNas => "waiting for first contact".into(),
      },
      gone: VecDeque::new(),
      host,
      is_slow: false,
      is_update_awaited: false,
      last_seen,
      link: Link::default(),
      live: Arc::new(recent.into()),
      look: None,
      look_failure: None,
      samples: Arc::default(),
      snapshot: Arc::default(),
      status: Status::Pending,
      totals: BTreeMap::new(),
      unsaved: None,
    }
  }

  pub fn apply(&mut self, event: &Event) {
    self.apply_at(event, Instant::now());
  }

  /// How the approval of the agent stands. Every other source has none.
  pub fn approval(&self) -> Option<Approval> {
    let is_agent = self.host.source() == SourceType::Agent;
    is_agent.then(|| match self.host.approval() {
      Some(_) => self.link.state(),
      None => Approval::Never,
    })
  }

  /// Notes that Mako has this key now. An approval of another one is of no more use.
  pub(crate) fn compare_key(&mut self, key: &Bytes<32>) {
    if self.host.approval().is_some_and(|known| known.key != *key) {
      self.link.lose_key();
    }
  }

  /// Where more than the basics of this host stand. Every other source than an agent has no such state. This is the one
  /// place that decides it, for the screens, the docs and the order to update.
  pub fn details(&self) -> Option<Details> {
    Some(self.link.details(&self.approval()?))
  }

  /// Takes over how the agent of this host does from a newer state of it, and leaves the readings as they are. It
  /// returns whether that changed anything.
  pub(crate) fn follow_agent(&mut self, newer: &Self) -> bool {
    // A host that goes away takes its readings off the screen, so that waits until those may change.
    let is_same_status = self.is_online() || self.status == newer.status;
    let is_same_agent = match (&self.agent, &newer.agent) {
      (_, None) => return false,
      (None, Some(_)) => false,
      (Some(shown), Some(newer)) => {
        (&shown.update, &shown.version, shown.orders, shown.looks)
          == (&newer.update, &newer.version, newer.orders, newer.looks)
      }
    };
    if is_same_agent && is_same_status {
      return false;
    }
    self.agent.clone_from(&newer.agent);
    self.detail.clone_from(&newer.detail);
    self.is_slow = newer.is_slow;
    self.last_seen = newer.last_seen;
    self.status = newer.status.clone();
    true
  }

  /// Takes over how the approval of this host stands from a newer state of it, also while its readings must not change.
  /// It returns whether that changed anything.
  pub(crate) fn follow_approval(&mut self, newer: &Self) -> bool {
    let shown = |state: &Self| {
      let approval = state.host.approval().cloned();
      let details = state.details();
      (approval, state.approval(), details, state.offering(), state.unsaved)
    };
    if self.host.source() != newer.host.source() || shown(self) == shown(newer) {
      return false;
    }
    self.host = self.host.clone().with_approval(newer.host.approval().cloned());
    self.link = newer.link.clone();
    self.unsaved = newer.unsaved;
    true
  }

  /// Takes over the last look from a newer state of this host. What a host is does not stand still with the readings.
  pub(crate) fn follow_look(&mut self, newer: &Self) -> bool {
    let is_same = match (&self.look, &newer.look) {
      (Some(shown), Some(newer)) => Arc::ptr_eq(shown, newer),
      (shown, newer) => shown.is_none() && newer.is_none(),
    };
    if is_same && self.look_failure == newer.look_failure {
      return false;
    }
    self.look.clone_from(&newer.look);
    self.look_failure.clone_from(&newer.look_failure);
    true
  }

  /// Whether the approval is `NotKnown` because the agent did not answer the proof on this connection. Then the user can
  /// ask for a new approval or forget this one, as for a lost one.
  pub const fn gave_no_answer(&self) -> bool {
    self.link.gave_no_answer()
  }

  /// Forgets what the agent said about approval, since the connection has ended.
  pub(crate) fn hang_up(&mut self) {
    self.link = Link::default();
  }

  pub fn is_online(&self) -> bool {
    self.status == Status::Connected
  }

  /// Whether the agent of this host answers and has sent no reading for a while.
  pub fn is_slow(&self) -> bool {
    self.is_online() && self.is_slow
  }

  /// Whether the approval that the agent does not list any more is still in its file.
  pub fn is_unsaved(&self) -> bool {
    self.unsaved.is_some() && self.unsaved == self.host.approval().map(|known| known.id)
  }

  /// Whether this host works as far as Mako knows. An agent that restarts comes back in a moment.
  pub fn is_up(&self) -> bool {
    matches!(self.status, Status::Connected | Status::Restarting(_))
  }

  /// Gives an agent that restarts its whole time again, once Mako looks at hosts after a pause.
  pub(crate) fn look_again(&mut self, now: Instant) {
    if let Some(agent) = &mut self.agent
      && agent.update == AgentUpdate::Restarting
    {
      agent.since = now;
    }
  }

  /// Takes in that the agent has just taken this approval off its list, and whether it could not save that.
  pub(crate) fn lose_approval(&mut self, id: ApprovalId, is_unsaved: bool) {
    if self.host.approval().is_some_and(|known| known.id == id) {
      self.link.lose();
      self.unsaved = is_unsaved.then_some(id);
    }
  }

  /// Whether the agent of this host can approve a Mako, as far as this connection says.
  pub const fn offering(&self) -> Offering {
    self.link.offering()
  }

  /// Sends the order to update, or says why this host cannot take it now.
  pub(crate) fn order_update(&mut self, now: Instant) -> Result<(), NoOrder> {
    self.settle(now);
    let (details, is_online) = (self.details(), self.is_online());
    let agent = self.agent.as_mut().filter(|_| is_online).ok_or(NoOrder::NotConnected)?;
    // An approval does not help an agent that takes no order, so that goes first.
    if agent.orders != Some(UpdateOrders::Accepted) {
      return Err(NoOrder::NotTaken);
    }
    if agent.is_updating() {
      return Err(NoOrder::Updating);
    }
    match details {
      Some(Details::Open | Details::Unguarded) => {}
      Some(Details::HeldBack) => return Err(NoOrder::NotApproved),
      Some(Details::NotDecided) | None => return Err(NoOrder::NotDecided),
    }
    agent.order.send(()).map_err(|_| NoOrder::NotConnected)?;
    agent.since = now;
    agent.update = AgentUpdate::Sent;
    Ok(())
  }

  /// The way to ask the agent for something that needs approval, while the approval holds.
  pub fn protected(&self) -> Option<&ProtectedRequests> {
    let is_approved = self.approval() == Some(Approval::Approved);
    is_approved.then(|| self.link.requests())
  }

  /// Takes in a new reading, as `apply` does, with no copy of it.
  pub(crate) fn record(&mut self, snapshot: Snapshot) {
    let at = snapshot.at();
    if let Some(before) = self.samples.back() {
      let seconds = (at - before.at).clamp(0, LONGEST_STEP_MS) as f64 / 1000.0;
      for interface in snapshot.interfaces() {
        let (down, up) = (interface.download() * seconds, interface.upload() * seconds);
        if let Some(total) = self.totals.get_mut(interface.name()) {
          *total = (total.0 + down, total.1 + up);
        } else {
          self.totals.insert(interface.name().clone(), (down, up));
        }
      }
      let is_here = |name: &String| snapshot.interfaces().iter().any(|interface| interface.name() == name);
      self.gone.retain(|name| !is_here(name));
      let left = before
        .interfaces
        .iter()
        .map(Interface::name)
        .filter(|name| !is_here(name));
      self.gone.extend(left.cloned());
      let surplus = self.gone.len().saturating_sub(KEPT_INTERFACES);
      for name in self.gone.drain(..surplus) {
        self.totals.remove(&name);
      }
    }
    let live = Arc::make_mut(&mut self.live);
    let samples = Arc::make_mut(&mut self.samples);
    live.push_back(snapshot.reading());
    samples.push_back(Arc::new(Sample {
      at,
      cores: snapshot.cores().clone(),
      disk_read: snapshot.disk_read(),
      disk_write: snapshot.disk_write(),
      interfaces: snapshot.interfaces().clone(),
    }));
    let oldest = at - LIVE_WINDOW_MS - LONGEST_STEP_MS;
    while live.front().is_some_and(|reading| reading.at() < oldest) {
      live.pop_front();
    }
    while samples.front().is_some_and(|sample| sample.at < oldest) {
      samples.pop_front();
    }
    self.is_slow = false;
    self.last_seen = Some(at);
    self.snapshot = Arc::new(Some(snapshot));
  }

  /// The way to give up the approval. It is open also when the agent does not list it any more, for another try to save.
  pub(crate) fn requests_to_give_up(&self) -> Option<&ProtectedRequests> {
    let is_known = matches!(
      self.approval(),
      Some(Approval::Approved | Approval::Lost(LostApproval::NotListed))
    );
    is_known.then(|| self.link.requests())
  }

  /// Gives up on what took too long.
  pub fn settle(&mut self, now: Instant) {
    let Some(agent) = &mut self.agent else {
      return;
    };
    let waited = now.saturating_duration_since(agent.since);
    match agent.update {
      AgentUpdate::Restarting if waited >= RESTART_PATIENCE => {
        agent.update = AgentUpdate::NotBack;
        if let Status::Restarting(reason) = &self.status {
          self.status = Status::Offline(reason.clone());
        }
      }
      AgentUpdate::Sent if waited >= ANSWER_PATIENCE => agent.update = AgentUpdate::NoAnswer,
      _ => {}
    }
  }

  pub fn snapshot(&self) -> &Option<Snapshot> {
    &self.snapshot
  }

  /// Why Mako does not try this host again, if it does not.
  pub fn stop(&self) -> Option<Stop> {
    match self.status {
      Status::Stopped {
        stop, ..
      } => Some(stop),
      _ => None,
    }
  }

  fn apply_at(&mut self, event: &Event, now: Instant) {
    match event {
      Event::Agent {
        guards,
        looks,
        offer,
        order,
        orders,
        protected,
        version,
        ..
      } => {
        self.greet(order, *orders, version, now);
        self.link.greet(*guards, *offer, protected);
        if let Some(agent) = &mut self.agent {
          agent.looks = *looks;
        }
        if *looks == Some(false) {
          self.look = None;
        }
        self.look_failure = None;
      }
      Event::Approval(approval) => {
        self.link.hear(approval);
        // The agent approved this Mako again, as another host in the list.
        if let (Heard::Approved(id), Some(known)) = (approval, self.host.approval()) {
          let known = KnownAgent {
            id: *id,
            ..known.clone()
          };
          self.host = self.host.clone().with_approval(Some(known));
        }
        let details = self.details();
        if let Some(agent) = &mut self.agent {
          match (details, &agent.update) {
            (Some(Details::HeldBack), AgentUpdate::Failed(reason)) if reason.is_empty() => {
              agent.update = AgentUpdate::Failed(Update::KEPT_BACK.into());
            }
            (Some(Details::Open), AgentUpdate::NotSent) => agent.update = AgentUpdate::None,
            _ => {}
          }
        }
      }
      Event::CertificateChanged {
        known,
        presented,
      } => {
        self.snapshot = Arc::default();
        self.status = Status::CertificateChanged {
          known: known.clone(),
          presented: presented.clone(),
        };
      }
      Event::Connected(detail) => {
        self.detail.clone_from(detail);
        self.is_slow = false;
        self.status = Status::Connected;
      }
      Event::Disconnected {
        reason,
        stop,
        ..
      } => {
        self.hang_up();
        self.snapshot = Arc::default();
        let is_restarting = self.agent.as_mut().is_some_and(|agent| {
          agent.update = match std::mem::replace(&mut agent.update, AgentUpdate::None) {
            AgentUpdate::Installing => {
              agent.since = now;
              AgentUpdate::Restarting
            }
            AgentUpdate::Sent => AgentUpdate::NoAnswer,
            update @ (AgentUpdate::NoAnswer | AgentUpdate::NotBack | AgentUpdate::Restarting) => update,
            // The agent says this again when it is back.
            AgentUpdate::Failed(_) | AgentUpdate::Newest | AgentUpdate::None | AgentUpdate::NotSent => {
              AgentUpdate::None
            }
          };
          agent.update == AgentUpdate::Restarting
        });
        self.status = match *stop {
          Some(stop) => Status::Stopped {
            reason: reason.clone(),
            stop,
          },
          None if is_restarting => Status::Restarting(reason.clone()),
          None => Status::Offline(reason.clone()),
        };
        self.settle(now);
      }
      Event::History(readings) => {
        let oldest = mako_model::now() - LIVE_WINDOW_MS;
        let live = Arc::make_mut(&mut self.live);
        live.extend(readings.iter().filter(|reading| reading.at() >= oldest));
        live.make_contiguous().sort_by_key(Reading::at);
      }
      Event::Look(Ok(look)) => {
        self.look = Some(Arc::new(look.as_ref().clone()));
        self.look_failure = None;
      }
      Event::Look(Err(reason)) => self.look_failure = Some(reason.clone()),
      Event::Looked(at) => {
        self.look = self
          .look
          .take()
          .map(|look| Arc::new(Arc::unwrap_or_clone(look).with_at(*at)));
        self.look_failure = None;
      }
      Event::OrderDropped => {
        // The agent can update all the same, by the order of another Mako.
        if let Some(agent) = &mut self.agent
          && matches!(agent.update, AgentUpdate::NoAnswer | AgentUpdate::Sent)
        {
          agent.update = AgentUpdate::NotSent;
        }
      }
      Event::Slow => {
        self.is_slow = true;
        // Nobody knows whether the old numbers still hold.
        self.snapshot = Arc::default();
      }
      Event::Snapshot(snapshot) => self.record(snapshot.as_ref().clone()),
      Event::KeyOwner(owner) => self.host = self.host.clone().with_key_owner(Some(owner.clone())),
      Event::Update(update) => {
        let is_kept_back = matches!(&update.state, UpdateState::Failed(reason) if reason == Update::KEPT_BACK);
        let mut update = update.clone();
        // An approved Mako hears the reason next.
        if is_kept_back && self.details() == Some(Details::NotDecided) {
          update.state = UpdateState::Failed(String::new());
        }
        let is_first = std::mem::take(&mut self.is_update_awaited);
        if let Some(agent) = &mut self.agent {
          agent.hear(&update, is_first);
        }
      }
      Event::AskingKeyOwner(_)
      | Event::AskingSaved(_)
      | Event::Changes {
        ..
      }
      | Event::Newest(_)
      | Event::Trusted(_) => {}
    }
  }

  fn greet(&mut self, order: &UnboundedSender<()>, orders: Option<UpdateOrders>, version: &str, now: Instant) {
    let is_updated = self
      .agent
      .as_ref()
      .is_some_and(|before| before.version != version || before.is_updated);
    let before = self.agent.take().filter(|before| {
      // Another version is a new start. So is one that never says how an update goes.
      before.version == version && orders.is_some()
    });
    self.is_update_awaited = true;
    self.agent = Some(Agent {
      heard: before.as_ref().and_then(|before| before.heard.clone()),
      is_updated,
      looks: None,
      order: order.clone(),
      orders,
      since: before.as_ref().map_or(now, |before| before.since),
      update: match before.map(|before| before.update) {
        // The order was for the connection before this one.
        Some(AgentUpdate::Sent) => AgentUpdate::NoAnswer,
        // The agent says next where it is.
        Some(update) => update,
        None => AgentUpdate::None,
      },
      version: version.to_owned(),
    });
  }
}

/// Why Mako sent no order to update.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum NoOrder {
  #[error("The agent takes this order only from a Mako that somebody approved on its host.")]
  NotApproved,
  /// There is no connection, or no agent at all.
  #[error("Mako is not connected to an agent on this host.")]
  NotConnected,
  /// It can work in a moment.
  #[error("The agent has not said yet whether it approves this Mako.")]
  NotDecided,
  /// Updates are off, or the agent can take no order.
  #[error("The agent takes no order to update.")]
  NotTaken,
  #[error("The agent updates already.")]
  Updating,
}

/// The parts of a snapshot that a host view graphs and the history does not keep.
#[derive(Clone, CopyGetters, Debug, Getters)]
pub struct Sample {
  #[getset(get_copy = "pub")]
  at: i64,
  #[getset(get = "pub")]
  cores: Vec<f64>,
  #[getset(get_copy = "pub")]
  disk_read: Option<f64>,
  #[getset(get_copy = "pub")]
  disk_write: Option<f64>,
  #[getset(get = "pub")]
  interfaces: Vec<Interface>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Status {
  /// Mako stopped talking to this host until the user trusts what it shows now.
  CertificateChanged {
    known: String,
    presented: String,
  },
  Connected,
  Offline(String),
  Pending,
  /// The agent went away to start its new version.
  Restarting(String),
  /// Mako does not try this host again until the user changes something.
  Stopped {
    reason: String,
    stop: Stop,
  },
}

#[cfg(test)]
mod tests {
  use mako_model::{Cause, Offer};

  use super::*;

  mod host_state {
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;

    fn approved() -> Event {
      Event::Approval(Heard::Approved(known().id))
    }

    fn gone() -> Event {
      Event::Disconnected {
        cause: Cause::NoAnswer,
        reason: "closed".into(),
        stop: None,
      }
    }

    fn greeting(guards: bool) -> Event {
      Event::Agent {
        changes: unbounded_channel().0,
        guards,
        looks: Some(true),
        offer: Some(Offer::Offered),
        order: unbounded_channel().0,
        orders: Some(UpdateOrders::Accepted),
        protected: ProtectedRequests::default(),
        version: "26.12.5".into(),
      }
    }

    fn host(approval: Option<KnownAgent>) -> HostState {
      let host = Host::new("pi", "pi.lan", SourceType::Agent).unwrap();
      HostState::new(host.with_approval(approval), None, Vec::new())
    }

    fn known() -> KnownAgent {
      KnownAgent {
        certificate: "71".repeat(32).try_into().unwrap(),
        id: "3fa9c21e".parse().unwrap(),
        key: "01".repeat(32).try_into().unwrap(),
      }
    }

    fn lost(why: Heard) -> Event {
      Event::Approval(why)
    }

    fn snapshot(at: i64, download: f64) -> Event {
      Event::Snapshot(Box::new(
        Snapshot::default()
          .with_at(at)
          .with_interfaces(vec![Interface::new("eth0", download, 1.0)]),
      ))
    }

    fn state() -> HostState {
      HostState::new(Host::new("pi", "pi.lan", SourceType::Ssh).unwrap(), None, Vec::new())
    }

    mod apply {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_up_the_same_traffic_at_any_pace() {
        for pace in [100, 1000, 5000] {
          let mut state = HostState::new(Host::new("pi", "pi.lan", SourceType::Agent).unwrap(), None, Vec::new());
          for step in 0..=20_000 / pace {
            state.apply(&snapshot(step * pace, 300.0));
          }
          assert!((state.totals()["eth0"].0 - 6000.0).abs() < 1e-6, "{:?}", state.totals());
        }
      }

      #[test]
      fn it_adds_up_traffic_but_not_across_a_gap() {
        let mut state = state();
        for event in [snapshot(0, 5.0), snapshot(2000, 10.0), snapshot(3_602_000, 1.0)] {
          state.apply(&event);
        }
        assert_eq!(state.totals()["eth0"], (35.0, 17.0));
      }

      #[test]
      fn it_drops_the_totals_of_the_interfaces_that_went_first() {
        let mut state = state();
        let mut second = 0;
        let mut read = |state: &mut HostState, names: &[&str]| {
          second += 1;
          let interfaces = names.iter().map(|name| Interface::new(*name, 1.0, 2.0)).collect();
          let snapshot = Snapshot::default().with_at(second * 1000).with_interfaces(interfaces);
          state.apply(&Event::Snapshot(Box::new(snapshot)));
        };
        read(&mut state, &["eth0", "back"]);
        for number in 0..500 {
          let name = format!("veth{number}");
          // One of them comes and goes, and so is never among those that went first.
          let names = ["eth0", &name, "back"];
          read(&mut state, if number % 50 == 0 { &names } else { &names[..2] });
        }
        assert_eq!(state.totals()["eth0"], (500.0, 1000.0));
        assert_eq!(state.totals()["back"], (10.0, 20.0));
        // Those two, the newest name, and the ones that are gone and not "back".
        assert_eq!(state.totals().len(), KEPT_INTERFACES + 2);
        assert!(state.totals().contains_key("veth499") && !state.totals().contains_key("veth400"));
      }

      #[test]
      fn it_forgets_readings_older_than_the_live_window() {
        let mut state = state();
        for second in 0..600 {
          state.apply(&snapshot(second * 1000, 0.0));
        }
        assert_eq!(state.live().front().unwrap().at(), 464_000);
        assert_eq!(state.last_seen(), Some(599_000));
      }

      #[test]
      fn it_goes_offline_with_the_reason_and_keeps_its_last_readings() {
        let mut state = state();
        state.apply(&Event::Connected("key login".into()));
        state.apply(&snapshot(1000, 5.0));
        assert!(state.is_online());
        state.apply(&Event::Disconnected {
          cause: Cause::NoAnswer,
          reason: "no route".into(),
          stop: None,
        });
        assert_eq!(state.status(), &Status::Offline("no route".into()));
        state.apply(&Event::Disconnected {
          cause: Cause::KeyOwnerMissing,
          reason: "no owner".into(),
          stop: Some(Stop::KeyOwner),
        });
        let stopped = Status::Stopped {
          reason: "no owner".into(),
          stop: Stop::KeyOwner,
        };
        assert_eq!(state.status(), &stopped);
        assert_eq!(state.last_seen(), Some(1000));
        assert!(state.snapshot().is_none());
        assert_eq!(state.live().len(), 1);
      }
    }

    mod clone {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_shares_the_readings_and_keeps_what_was_on_screen() {
        let mut host = state();
        host.apply(&snapshot(0, 5.0));
        let shown = host.clone();
        assert!(Arc::ptr_eq(&host.live, &shown.live));
        assert!(Arc::ptr_eq(&host.samples, &shown.samples));
        assert!(Arc::ptr_eq(&host.snapshot, &shown.snapshot));
        host.apply(&snapshot(100, 10.0));
        assert!(Arc::ptr_eq(&host.samples[0], &shown.samples[0]));
        for step in 2..=2000 {
          host.apply(&snapshot(step * 100, 10.0));
        }
        assert_eq!(host.samples.len(), 1351);
        assert_eq!(host.live.len(), 1351);
        assert_eq!(host.samples[0].at(), 65_000);
        assert_eq!((shown.live.len(), shown.samples.len()), (1, 1));
        assert_eq!(shown.snapshot().as_ref().unwrap().at(), 0);
      }
    }

    mod details {
      use mako_model::{Inventory, Process, Tasks};
      use mako_sources::KeyMissing;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_follows_each_word_of_the_agent_and_starts_anew_with_a_connection() {
        let mut state = host(Some(known()));
        assert_eq!(state.details(), Some(Details::NotDecided));
        for (event, details) in [
          (greeting(true), Details::NotDecided),
          (Event::Connected("agent".into()), Details::NotDecided),
          (approved(), Details::Open),
          (lost(Heard::NotApproved), Details::HeldBack),
          (approved(), Details::Open),
          (gone(), Details::NotDecided),
          // An older agent, and then a newer one, in its place.
          (greeting(false), Details::Unguarded),
          (lost(Heard::NotApproved), Details::Unguarded),
          (gone(), Details::NotDecided),
          (greeting(true), Details::NotDecided),
          (lost(Heard::KeyMissing(KeyMissing::None)), Details::HeldBack),
          (gone(), Details::NotDecided),
          // This word comes before the greeting.
          (
            lost(Heard::CertificateChanged {
              known: String::new(),
              presented: String::new(),
            }),
            Details::NotDecided,
          ),
          (greeting(true), Details::HeldBack),
          (gone(), Details::NotDecided),
          (
            lost(Heard::CertificateChanged {
              known: String::new(),
              presented: String::new(),
            }),
            Details::NotDecided,
          ),
          // Another agent can say what it likes.
          (greeting(false), Details::HeldBack),
          (gone(), Details::NotDecided),
          (greeting(true), Details::NotDecided),
          (lost(Heard::NoAnswer), Details::HeldBack),
          (approved(), Details::Open),
        ] {
          let mut shown = state.clone();
          let before = state.details();
          state.apply(&event);
          assert_eq!(state.details(), Some(details), "{event:?}");
          // A paused window hears of it too.
          assert!(shown.follow_approval(&state) || before == state.details());
          assert_eq!(shown.details(), state.details());
        }
      }

      #[test]
      fn it_is_held_back_at_once_without_an_approval_and_when_the_key_is_another_one() {
        let mut state = host(None);
        assert_eq!(state.details(), Some(Details::NotDecided));
        state.apply(&greeting(true));
        assert_eq!(state.details(), Some(Details::HeldBack));
        let mut state = host(Some(known()));
        [greeting(true), approved()].iter().for_each(|event| state.apply(event));
        state.compare_key(&"02".repeat(32).try_into().unwrap());
        assert_eq!(state.details(), Some(Details::HeldBack));
      }

      #[test]
      fn it_is_nothing_for_a_host_without_an_agent() {
        assert_eq!(state().details(), None);
      }

      #[test]
      fn it_takes_late_data_for_no_approval() {
        let mut state = host(Some(known()));
        let process = Process::new(7, "sshd", "sam", 1.0, 2);
        let snapshot = Snapshot::default()
          .with_at(1000)
          .with_tasks(Tasks::Processes(vec![process]));
        for event in [
          greeting(true),
          Event::Connected("agent".into()),
          approved(),
          lost(Heard::NotApproved),
          Event::Snapshot(Box::new(snapshot)),
          Event::Look(Ok(Box::new(Look::new(1, Inventory::default())))),
          Event::Looked(2),
        ] {
          state.apply(&event);
        }
        assert_eq!(state.details(), Some(Details::HeldBack));
        // What came stays on the screen, also through a reading without the rest.
        state.apply(&Event::Snapshot(Box::new(Snapshot::default().with_at(2000).basics())));
        assert_eq!(state.look().as_ref().unwrap().at(), 2);
        assert!(state.is_online() && !state.is_slow());
      }
    }

    mod hear_update {
      use pretty_assertions::assert_eq;

      use super::*;

      fn failed(attempt: u64, reason: &str) -> Event {
        Event::Update(Update {
          attempt,
          state: UpdateState::Failed(reason.into()),
        })
      }

      fn update(state: &HostState) -> AgentUpdate {
        state.agent().as_ref().unwrap().update().clone()
      }

      /// The agent says how its update went before Mako can prove its key.
      #[test]
      fn it_shows_a_failure_at_once_and_its_reason_when_that_is_known() {
        let begin = || {
          let mut state = host(Some(known()));
          let installing = Event::Update(Update {
            attempt: 1,
            state: UpdateState::Installing,
          });
          [greeting(true), installing, failed(1, Update::KEPT_BACK)]
            .iter()
            .for_each(|event| state.apply(event));
          assert_eq!(update(&state), AgentUpdate::Failed(String::new()));
          state
        };
        let mut state = begin();
        [approved(), failed(1, "no space")]
          .iter()
          .for_each(|event| state.apply(event));
        assert_eq!(update(&state), AgentUpdate::Failed("no space".into()));
        let mut state = begin();
        state.apply(&lost(Heard::NotApproved));
        assert_eq!(update(&state), AgentUpdate::Failed(Update::KEPT_BACK.into()));
        let mut state = begin();
        [gone(), greeting(true), lost(Heard::NotApproved)]
          .iter()
          .for_each(|event| state.apply(event));
        assert_eq!(update(&state), AgentUpdate::None);
      }

      /// The order went out after that failure, and the connection broke before an answer.
      #[test]
      fn it_takes_an_old_failure_for_no_answer_with_or_without_its_reason() {
        for word in [approved(), lost(Heard::NotApproved)] {
          let mut state = host(Some(known()));
          for event in [
            greeting(true),
            Event::Connected("agent".into()),
            approved(),
            failed(1, "no space"),
          ] {
            state.apply(&event);
          }
          state.agent.as_mut().unwrap().update = AgentUpdate::Sent;
          for event in [gone(), greeting(true), failed(1, Update::KEPT_BACK), word] {
            state.apply(&event);
          }
          assert_eq!(update(&state), AgentUpdate::NoAnswer);
          state.apply(&failed(1, "no space"));
          assert_eq!(update(&state), AgentUpdate::NoAnswer);
          state.apply(&failed(2, "no space"));
          assert_eq!(update(&state), AgentUpdate::Failed("no space".into()));
        }
      }
    }

    mod is_slow {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_stays_online_without_old_numbers_until_the_next_reading() {
        let connected = || Event::Connected("agent".into());
        for end in [connected(), snapshot(90_000, 1.0)] {
          let mut state = state();
          state.apply(&connected());
          state.apply(&snapshot(1000, 5.0));
          for _ in 0..2 {
            state.apply(&Event::Slow);
            assert!(state.is_slow() && state.is_online());
            assert!(state.snapshot().is_none());
            assert_eq!((state.last_seen(), state.live().len()), (Some(1000), 1));
          }
          state.apply(&end);
          assert!(!state.is_slow() && state.is_online());
        }
      }
    }

    mod order_update {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_says_that_no_order_went_out_when_the_approval_ended_on_its_way() {
        let mut state = host(Some(known()));
        let (order, _orders) = unbounded_channel();
        for event in [greeting(true), Event::Connected("agent".into()), approved()] {
          state.apply(&event);
        }
        state.agent.as_mut().unwrap().order = order;
        let now = Instant::now();
        assert_eq!(state.order_update(now), Ok(()));
        state.apply(&lost(Heard::NotApproved));
        state.apply(&Event::OrderDropped);
        state.settle(now + ANSWER_PATIENCE);
        assert_eq!(state.agent().as_ref().unwrap().update(), &AgentUpdate::NotSent);
        assert_eq!(state.order_update(now), Err(NoOrder::NotApproved));
        state.apply(&approved());
        assert_eq!(state.agent().as_ref().unwrap().update(), &AgentUpdate::None);
        assert_eq!(state.order_update(now), Ok(()));
      }
    }

    mod record {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_does_what_apply_does_and_leaves_an_older_copy_alone() {
        let (mut applied, mut recorded) = (state(), state());
        for (at, download) in [(0, 5.0), (2000, 10.0), (4000, 1.0)] {
          let shown = recorded.clone();
          let event = snapshot(at, download);
          applied.apply(&event);
          let Event::Snapshot(snapshot) = event else {
            unreachable!();
          };
          recorded.record(*snapshot);
          assert_eq!(shown.samples().len() + 1, recorded.samples().len());
          assert_ne!(shown.snapshot(), recorded.snapshot());
        }
        let samples = |state: &HostState| format!("{:?}", state.samples());
        assert_eq!(recorded.snapshot(), applied.snapshot());
        assert_eq!(recorded.live(), applied.live());
        assert_eq!(recorded.totals(), applied.totals());
        assert_eq!(recorded.last_seen(), applied.last_seen());
        assert_eq!(samples(&recorded), samples(&applied));
      }
    }

    mod settle {
      use pretty_assertions::assert_eq;
      use tokio::sync::mpsc::UnboundedReceiver;

      use super::*;

      /// A host whose agent takes orders, at a moment that a test moves on from.
      fn connected() -> (HostState, UnboundedReceiver<()>, Instant) {
        let host = Host::new("pi", "pi.lan", SourceType::Agent).unwrap();
        let (mut state, now) = (HostState::new(host, None, Vec::new()), Instant::now());
        let (order, orders) = unbounded_channel();
        state.apply_at(&greeting(order), now);
        state.apply_at(&Event::Connected("agent".into()), now);
        state.apply_at(&Event::Update(Update::default()), now);
        (state, orders, now)
      }

      fn gone() -> Event {
        Event::Disconnected {
          cause: Cause::NoAnswer,
          reason: "closed".into(),
          stop: None,
        }
      }

      fn greeting(order: UnboundedSender<()>) -> Event {
        Event::Agent {
          changes: tokio::sync::mpsc::unbounded_channel().0,
          guards: false,
          looks: None,
          offer: None,
          order,
          orders: Some(UpdateOrders::Accepted),
          protected: ProtectedRequests::default(),
          version: "26.12.2".into(),
        }
      }

      fn says(attempt: u64, state: UpdateState) -> Event {
        Event::Update(Update {
          attempt,
          state,
        })
      }

      fn update(state: &HostState) -> &AgentUpdate {
        state.agent().as_ref().unwrap().update()
      }

      #[test]
      fn it_gives_up_on_a_restart_after_two_minutes() {
        let (mut state, _orders, start) = connected();
        let after = |seconds| start + Duration::from_secs(seconds);
        state.apply_at(&says(1, UpdateState::Installing), start);
        state.apply_at(&gone(), after(5));
        // Each try to connect again fails too, which does not start the time anew.
        state.apply_at(&gone(), after(60));
        assert_eq!(state.status(), &Status::Restarting("closed".into()));
        state.settle(after(124));
        assert_eq!(update(&state), &AgentUpdate::Restarting);
        state.settle(after(125));
        assert_eq!(update(&state), &AgentUpdate::NotBack);
        assert_eq!(state.status(), &Status::Offline("closed".into()));
        state.apply_at(&gone(), after(130));
        assert_eq!(update(&state), &AgentUpdate::NotBack);
        assert_eq!(state.status(), &Status::Offline("closed".into()));
        state.apply_at(&greeting(unbounded_channel().0), after(200));
        state.apply_at(&says(0, UpdateState::Idle), after(200));
        assert_eq!(update(&state), &AgentUpdate::None);
      }

      #[test]
      fn it_gives_up_on_an_order_after_ten_seconds_until_the_agent_speaks() {
        let (mut state, mut orders, start) = connected();
        assert_eq!(state.order_update(start), Ok(()));
        assert_eq!(state.order_update(start), Err(NoOrder::Updating));
        assert_eq!(orders.len(), 1);
        orders.try_recv().unwrap();
        state.settle(start + Duration::from_millis(9_900));
        assert_eq!(update(&state), &AgentUpdate::Sent);
        state.settle(start + Duration::from_secs(10));
        assert_eq!(update(&state), &AgentUpdate::NoAnswer);
        state.apply(&says(1, UpdateState::Installing));
        assert_eq!(update(&state), &AgentUpdate::Installing);
      }

      #[test]
      fn it_waits_the_whole_time_again_after_a_pause() {
        let (mut state, _orders, start) = connected();
        state.apply_at(&says(1, UpdateState::Installing), start);
        state.apply_at(&gone(), start);
        let shown = start + Duration::from_secs(3600);
        state.look_again(shown);
        state.settle(shown + Duration::from_secs(119));
        assert_eq!(update(&state), &AgentUpdate::Restarting);
        state.settle(shown + Duration::from_secs(120));
        assert_eq!(update(&state), &AgentUpdate::NotBack);
      }
    }
  }
}
