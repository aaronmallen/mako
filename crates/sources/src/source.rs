use std::{path::PathBuf, time::Duration};

use getset::WithSetters;
use mako_model::{Inventory, Look, SourceType, Target};
use tokio::{
  sync::mpsc::UnboundedSender,
  time::{Instant, sleep},
};
use zeroize::Zeroizing;

use crate::{Error, Event, agent, local, ssh, truenas};

/// How long Mako waits after a look that failed.
const LOOK_AGAIN: Duration = Duration::from_secs(600);

/// When a host needs its next look. It outlives a connection, so that a host that comes and goes is not read each time.
///
/// The default never looks, for one who watches only the load of a host.
#[derive(Clone, Copy, Default)]
pub struct Looks {
  is_on: bool,
  last: Option<i64>,
  not_before: Option<Instant>,
}

impl Looks {
  /// Looks when the last look is an hour old or there is none.
  pub const fn after(last: Option<i64>) -> Self {
    Self {
      is_on: true,
      last,
      not_before: None,
    }
  }

  /// Returns when the next look is due. It checks the clock each minute, since a timer stands still while a computer
  /// sleeps.
  pub async fn due(self) {
    while !self.is_due() {
      sleep(Duration::from_secs(60)).await;
    }
  }

  pub fn is_due(self) -> bool {
    let may_try = self.not_before.is_none_or(|not_before| not_before <= Instant::now());
    self.is_on && may_try && Look::is_due(self.last, mako_model::now())
  }
}

pub struct Reporter {
  connected: bool,
  latest: Option<i64>,
  looks: Looks,
  sender: UnboundedSender<Event>,
}

impl Reporter {
  pub fn new(sender: UnboundedSender<Event>, latest: Option<i64>) -> Self {
    Self {
      connected: false,
      latest,
      looks: Looks::default(),
      sender,
    }
  }

  pub fn latest(&self) -> Option<i64> {
    self.latest
  }

  pub fn look(&mut self, result: Result<Inventory, String>) {
    let at = mako_model::now();
    self.looks = match result {
      Ok(_) => Looks::after(Some(at)),
      Err(_) => Looks {
        not_before: Some(Instant::now() + LOOK_AGAIN),
        ..self.looks
      },
    };
    self.send(Event::Look(result.map(|inventory| Box::new(Look::new(at, inventory)))));
  }

  pub const fn looks(&self) -> Looks {
    self.looks
  }

  pub fn send(&mut self, event: Event) {
    match &event {
      Event::Connected(_) => self.connected = true,
      Event::Snapshot(snapshot) => self.latest = Some(snapshot.at()),
      _ => {}
    }
    if self.sender.send(event).is_err() {
      log::debug!("nobody is listening to this host");
    }
  }
}

#[derive(WithSetters)]
#[getset(set_with = "pub")]
pub struct Source {
  certificate: Option<String>,
  #[getset(skip)]
  host: Target,
  /// How long to wait between two snapshots of an agent, for a caller that needs fewer than one each second.
  interval: Option<Duration>,
  latest: Option<i64>,
  looks: Looks,
  /// The `ssh` program, which only tests change.
  ssh: PathBuf,
  token: Option<Zeroizing<String>>,
}

impl Source {
  pub fn new(host: Target) -> Self {
    Self {
      certificate: None,
      host,
      interval: None,
      latest: None,
      looks: Looks {
        is_on: false,
        last: None,
        not_before: None,
      },
      ssh: "ssh".into(),
      token: None,
    }
  }

  pub async fn run(mut self, sender: UnboundedSender<Event>) {
    let mut reporter = Reporter::new(sender, self.latest);
    reporter.looks = self.looks;
    let mut delay = 2;
    loop {
      let result = match self.host.source() {
        SourceType::Agent => agent::run(&self.host, self.token.as_deref(), self.interval, &mut reporter).await,
        SourceType::Local => local::run(&mut reporter).await,
        SourceType::Ssh => ssh::run(&self.ssh, &self.host, &mut reporter).await,
        SourceType::TrueNas => {
          truenas::run(
            &mut self.host,
            self.token.as_deref(),
            &mut self.certificate,
            &mut reporter,
          )
          .await
        }
      };
      let error = result.err().unwrap_or(Error::Closed);
      log::warn!("{}: {error}", self.host.name());
      if let Error::CertificateChanged {
        known,
        presented,
      } = error
      {
        reporter.send(Event::CertificateChanged {
          known,
          presented,
        });
        return;
      }
      let stop = error.stop();
      reporter.send(Event::Disconnected {
        cause: error.cause(),
        reason: error.to_string(),
        stop,
      });
      if stop.is_some() || reporter.sender.is_closed() {
        return;
      }
      if std::mem::take(&mut reporter.connected) {
        delay = 2;
      }
      sleep(Duration::from_secs(delay)).await;
      delay = (delay * 2).min(30);
    }
  }
}

#[cfg(test)]
mod tests {
  use mako_model::Cause;
  use tokio::{sync::mpsc, time::timeout};

  use super::*;
  use crate::{
    agent::stand_in::StandIn as Agent,
    truenas::stand_in::{Answer, KEY, NEWEST, OLDER, OWNER, StandIn as Nas},
  };

  mod source {
    use super::*;

    mod run {
      use pretty_assertions::assert_eq;
      use serde_json::json;

      use super::*;

      /// Runs a source until it loses the host, and returns the cause and whether it stopped.
      async fn lose(source: Source) -> (Cause, bool) {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let task = tokio::spawn(source.run(sender));
        loop {
          let event = timeout(Duration::from_secs(20), receiver.recv())
            .await
            .unwrap()
            .unwrap();
          let Some(cause) = event.cause() else {
            continue;
          };
          let is_stopped = matches!(
            event,
            Event::CertificateChanged { .. }
              | Event::Disconnected {
                stop: Some(_),
                ..
              }
          );
          task.abort();
          return (cause, is_stopped);
        }
      }

      #[tokio::test]
      async fn it_gives_the_cause_of_a_lost_agent() {
        let agent = Agent::start("26.12.1", None).await;
        let source = || Source::new(Target::new("box", &agent.address, SourceType::Agent));
        agent.script().secret = Some("0".repeat(64));
        assert_eq!(lose(source()).await, (Cause::OldAgent, false));
        agent.leave();
        assert_eq!(lose(source()).await, (Cause::NoAnswer, false));
        let wrong = Source::new(Target::new("box", "box.lan/path", SourceType::Agent));
        assert_eq!(lose(wrong).await, (Cause::CannotRead, true));
      }

      #[tokio::test]
      async fn it_gives_the_cause_of_a_lost_truenas() {
        for version in [OLDER, NEWEST] {
          let nas = Nas::start(version).await;
          let source = |scheme: &str, owner: Option<&str>, key: &str| {
            let address = format!("{scheme}://{}", nas.address);
            let host = Target::new("nas", &address, SourceType::TrueNas).with_key_owner(owner.map(Into::into));
            Source::new(host).with_token((!key.is_empty()).then(|| Zeroizing::new(key.into())))
          };
          let owned = || source("https", Some(OWNER), KEY);
          assert_eq!(lose(source("http", None, KEY)).await, (Cause::PlainHttp, true));
          assert_eq!(lose(source("https", Some(OWNER), "")).await, (Cause::KeyMissing, true));
          let other = owned().with_certificate(Some("another".into()));
          assert_eq!(lose(other).await, (Cause::CertificateChanged, true));
          if version == NEWEST {
            let unowned = source("https", Some(""), KEY);
            assert_eq!(lose(unowned).await, (Cause::KeyOwnerMissing, true));
          }
          nas.on("core.subscribe", |_| Answer::Error(json!({"code":-32001})));
          assert_eq!(lose(owned()).await, (Cause::CannotRead, false));
          nas.on("core.subscribe", |_| Answer::HangUp);
          assert_eq!(lose(owned()).await, (Cause::NoAnswer, false));
          nas.on("auth.login_with_api_key", |_| Answer::Result(json!(false)));
          assert_eq!(
            lose(source("https", Some(OWNER), "7-another")).await,
            (Cause::KeyRefused, true)
          );
        }
      }

      #[cfg(unix)]
      #[tokio::test]
      async fn it_gives_the_cause_of_a_lost_ssh_login() {
        let folder = tempfile::tempdir().unwrap();
        let ssh = crate::ssh::stand_in::StandIn::new(folder.path());
        let source = |ssh| Source::new(Target::new("pi", "pi.lan", SourceType::Ssh)).with_ssh(ssh);
        for (complaint, code, cause) in [
          ("me@pi.lan: Permission denied (publickey).", 255, Cause::SshLoginRefused),
          ("Host key verification failed.", 255, Cause::SshHostKeyChanged),
          (
            "ssh: connect to host pi.lan port 22: No route to host",
            255,
            Cause::NoAnswer,
          ),
          ("sh: not found", 127, Cause::CannotRead),
        ] {
          ssh.fail(complaint, code);
          assert_eq!(lose(source(ssh.path())).await, (cause, false), "{complaint}");
        }
        let missing = source(folder.path().join("missing"));
        assert_eq!(lose(missing).await, (Cause::CannotRead, false));
      }
    }
  }
}
