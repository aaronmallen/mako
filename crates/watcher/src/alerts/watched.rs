use std::time::Duration;

use mako_model::{Cause, Contact, DownReason, HostHealth};

use super::{Now, Report, minutes_long, reported::Counts, sight::Agent};

/// How long an agent may be gone while it restarts after an update.
///
/// `RESTART_PATIENCE` in `mako-monitor` is the same time. The rule here differs from the one there, since it counts
/// readings and shows nothing, and an agent cannot use that crate.
const RESTART: Duration = Duration::from_secs(120);

/// What is known about a host, whatever the rules say.
#[derive(Clone)]
pub(super) struct Watched {
  pub(super) agent: Option<Agent>,
  /// Why it is lost, until the next reading.
  cause: Option<Cause>,
  counts: Counts,
  /// When it last answered with a reading or without one, or when the watcher began to watch it.
  heard: Duration,
  is_installing: bool,
  /// Whether nothing came since the watcher began to connect.
  is_waiting: bool,
  /// When the last reading came, by the clock of the system.
  last_reading: Option<i64>,
  /// When its agent went away to restart after an update, until the next reading.
  left: Option<Duration>,
  /// When it was lost, by the clock of the system, until the next reading.
  lost: Option<i64>,
}

impl Watched {
  pub(super) fn new(now: Now) -> Self {
    Self {
      agent: None,
      cause: None,
      counts: Counts::default(),
      heard: now.steady,
      is_installing: false,
      is_waiting: true,
      last_reading: None,
      left: None,
      lost: None,
    }
  }

  /// Why the host counts as down for a rule that waits so many minutes and covers it since then, or nothing while it
  /// does not.
  pub(super) fn down(&self, now: Now, covered: Duration, minutes: u32) -> Option<DownReason> {
    if let Some(cause) = self.cause.filter(|cause| cause.needs_user()) {
      return Some(cause.into());
    }
    if self.is_restarting(now) {
      return None;
    }
    let silent = now.steady.saturating_sub(self.left.unwrap_or(self.heard).max(covered));
    (silent >= minutes_long(minutes)).then(|| self.cause.unwrap_or(Cause::NoAnswer).into())
  }

  pub(super) fn forget_time(&mut self, now: Now) {
    self.heard = now.steady;
    self.left = self.left.map(|_| now.steady);
  }

  pub(super) fn health(&self, now: Now) -> HostHealth {
    let contact = match self.cause {
      _ if self.is_waiting => Contact::Waiting,
      None => Contact::Connected,
      Some(cause) if !cause.needs_user() && self.is_restarting(now) => Contact::Restarting,
      Some(cause) => match cause {
        Cause::CannotRead | Cause::PlainHttp => Contact::CannotRead,
        Cause::CertificateChanged => Contact::CertificateChanged,
        Cause::KeyMissing | Cause::KeyRefused => Contact::KeyRefused,
        Cause::KeyOwnerMissing => Contact::KeyOwnerMissing,
        Cause::NoAnswer => Contact::NoAnswer,
        Cause::OldAgent => Contact::OldAgent,
        Cause::SshHostKeyChanged => Contact::SshHostKeyChanged,
        Cause::SshLoginRefused => Contact::SshLoginRefused,
      },
    };
    HostHealth {
      contact,
      last_reading: self.last_reading,
      lost_since: self.lost,
      reports: self.counts.reports(self.agent.as_ref()),
    }
  }

  /// Forgets why the host is lost, since the watcher connects in another way now.
  pub(super) const fn start_again(&mut self) {
    self.cause = None;
    self.is_waiting = true;
    self.lost = None;
  }

  pub(super) fn take(&mut self, now: Now, report: &Report) {
    match report {
      Report::Agent {
        orders,
        version,
      } => {
        self.agent = Some(Agent {
          orders: *orders,
          version: version.clone(),
        });
      }
      Report::Installing(is_installing) => self.is_installing = *is_installing,
      Report::Lost(cause) => {
        self.cause = Some(*cause);
        self.is_waiting = false;
        self.lost.get_or_insert(now.wall);
        if std::mem::take(&mut self.is_installing) {
          self.left = Some(now.steady);
        }
      }
      Report::Reading(snapshot) => {
        self.counts.take(snapshot, self.agent.as_ref());
        self.last_reading = Some(now.wall);
        self.hear(now);
      }
      Report::Slow => self.hear(now),
    }
  }

  /// Notes that the host is there.
  const fn hear(&mut self, now: Now) {
    self.cause = None;
    self.heard = now.steady;
    self.is_waiting = false;
    self.left = None;
    self.lost = None;
  }

  fn is_restarting(&self, now: Now) -> bool {
    self.left.is_some_and(|left| now.steady.saturating_sub(left) < RESTART)
  }
}
