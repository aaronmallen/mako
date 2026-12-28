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
