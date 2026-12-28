use std::{path::PathBuf, time::Duration};

use getset::WithSetters;
use mako_model::{SourceType, Target};
use tokio::sync::mpsc::UnboundedSender;
use zeroize::Zeroizing;

use crate::{Error, Event, agent, local, ssh, truenas};

pub struct Reporter {
  connected: bool,
  latest: Option<i64>,
  sender: UnboundedSender<Event>,
}

impl Reporter {
  pub const fn new(sender: UnboundedSender<Event>, latest: Option<i64>) -> Self {
    Self {
      connected: false,
      latest,
      sender,
    }
  }

  pub fn latest(&self) -> Option<i64> {
    self.latest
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
      ssh: "ssh".into(),
      token: None,
    }
  }

  pub async fn run(mut self, sender: UnboundedSender<Event>) {
    let mut reporter = Reporter::new(sender, self.latest);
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
      tokio::time::sleep(Duration::from_secs(delay)).await;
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
