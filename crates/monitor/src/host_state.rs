use std::collections::{BTreeMap, VecDeque};

use getset::{CopyGetters, Getters};
use mako_config::{Host, SourceType};
use mako_model::{Interface, Reading, Snapshot};
use mako_sources::{Event, Stop};

pub const LIVE_WINDOW_MS: i64 = 120_000;

/// Counts a rate for at most this long, so a gap does not add traffic nobody measured.
const LONGEST_STEP_MS: i64 = 15_000;

#[derive(Clone, CopyGetters, Debug, Getters)]
pub struct HostState {
  #[getset(get = "pub")]
  detail: String,
  #[getset(get = "pub")]
  pub(crate) host: Host,
  #[getset(get_copy = "pub")]
  last_seen: Option<i64>,
  #[getset(get = "pub")]
  live: VecDeque<Reading>,
  #[getset(get = "pub")]
  snapshot: Option<Snapshot>,
  #[getset(get = "pub")]
  status: Status,
  #[getset(get = "pub")]
  totals: BTreeMap<String, (f64, f64)>,
  #[getset(get = "pub")]
  samples: VecDeque<Sample>,
}

impl HostState {
  pub fn new(host: Host, last_seen: Option<i64>, recent: Vec<Reading>) -> Self {
    Self {
      detail: match host.source() {
        SourceType::Local => "waiting for first reading".into(),
        SourceType::Agent | SourceType::Ssh | SourceType::TrueNas => "waiting for first contact".into(),
      },
      host,
      last_seen,
      live: recent.into(),
      snapshot: None,
      status: Status::Pending,
      totals: BTreeMap::new(),
      samples: VecDeque::new(),
    }
  }

  pub fn apply(&mut self, event: &Event) {
    match event {
      Event::CertificateChanged {
        known,
        presented,
      } => {
        self.snapshot = None;
        self.status = Status::CertificateChanged {
          known: known.clone(),
          presented: presented.clone(),
        };
      }
      Event::Connected(detail) => {
        self.detail.clone_from(detail);
        self.status = Status::Connected;
      }
      Event::Disconnected {
        reason,
        stop,
      } => {
        self.snapshot = None;
        self.status = match *stop {
          Some(stop) => Status::Stopped {
            reason: reason.clone(),
            stop,
          },
          None => Status::Offline(reason.clone()),
        };
      }
      Event::History(readings) => {
        let oldest = mako_model::now() - LIVE_WINDOW_MS;
        self
          .live
          .extend(readings.iter().filter(|reading| reading.at() >= oldest));
        self.live.make_contiguous().sort_by_key(Reading::at);
      }
      Event::Snapshot(snapshot) => self.record(snapshot),
      Event::KeyOwner(owner) => self.host = self.host.clone().with_key_owner(Some(owner.clone())),
      Event::AskingKeyOwner(_) | Event::Trusted(_) => {}
    }
  }

  pub fn is_online(&self) -> bool {
    self.status == Status::Connected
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

  fn record(&mut self, snapshot: &Snapshot) {
    let at = snapshot.at();
    if let Some(before) = self.samples.back() {
      let seconds = (at - before.at).clamp(0, LONGEST_STEP_MS) as f64 / 1000.0;
      for interface in snapshot.interfaces() {
        let (down, up) = self.totals.entry(interface.name().clone()).or_default();
        *down += interface.download() * seconds;
        *up += interface.upload() * seconds;
      }
    }
    self.live.push_back(snapshot.reading());
    self.samples.push_back(Sample {
      at,
      cores: snapshot.cores().clone(),
      disk_read: snapshot.disk_read(),
      disk_write: snapshot.disk_write(),
      interfaces: snapshot.interfaces().clone(),
    });
    let oldest = at - LIVE_WINDOW_MS - LONGEST_STEP_MS;
    while self.live.front().is_some_and(|reading| reading.at() < oldest) {
      self.live.pop_front();
    }
    while self.samples.front().is_some_and(|sample| sample.at < oldest) {
      self.samples.pop_front();
    }
    self.last_seen = Some(at);
    self.snapshot = Some(snapshot.clone());
  }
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
  /// Mako does not try this host again until the user changes something.
  Stopped {
    reason: String,
    stop: Stop,
  },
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

#[cfg(test)]
mod tests {
  use super::*;

  mod host_state {
    use super::*;

    fn state() -> HostState {
      HostState::new(Host::new("pi", "pi.lan", SourceType::Ssh).unwrap(), None, Vec::new())
    }

    fn snapshot(at: i64, download: f64) -> Event {
      Event::Snapshot(Box::new(
        Snapshot::default()
          .with_at(at)
          .with_interfaces(vec![Interface::new("eth0", download, 1.0)]),
      ))
    }

    mod apply {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_up_traffic_but_not_across_a_gap() {
        let mut state = state();
        for event in [snapshot(0, 5.0), snapshot(2000, 10.0), snapshot(3_602_000, 1.0)] {
          state.apply(&event);
        }
        assert_eq!(state.totals()["eth0"], (35.0, 17.0));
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
          reason: "no route".into(),
          stop: None,
        });
        assert_eq!(state.status(), &Status::Offline("no route".into()));
        state.apply(&Event::Disconnected {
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
  }
}
