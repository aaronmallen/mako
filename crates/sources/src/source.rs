use std::{path::PathBuf, time::Duration};

use getset::WithSetters;
use mako_model::{Inventory, KnownAgent, Look, Reading, SourceType, Target};
use tokio::{
  sync::{
    mpsc::{self, Sender},
    watch,
  },
  time::{Instant, sleep},
};
use zeroize::Zeroizing;

use crate::{AskKey, Error, Event, agent, local, pace::Pace, ssh, truenas};

/// How long Mako waits after a look that failed.
const LOOK_AGAIN: Duration = Duration::from_secs(600);
/// How many events may wait for whoever listens to a source. Then the source reads no more from its host.
pub const MOST_EVENTS: usize = 64;
/// How many characters Mako shows of why a connection ended.
const REASON_LIMIT: usize = 1000;
/// How long a connection has to last before its end counts as new trouble.
const STEADY: Duration = Duration::from_secs(60);
const WATCHER_INTERVAL: Duration = Duration::from_secs(10);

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

  pub const fn is_on(self) -> bool {
    self.is_on
  }
}

/// How long Mako waits before it connects again, in seconds. Each wait is twice as long as the one before.
struct Pause {
  /// The wait after the next connection that ends early. It grows apart from `next`, so that a host that was away for
  /// long and drops its first connection is back soon.
  early: u64,
  next: u64,
}

impl Pause {
  const LONGEST: u64 = 30;
  const SHORTEST: u64 = 2;

  const fn new() -> Self {
    Self {
      early: Self::SHORTEST,
      next: Self::SHORTEST,
    }
  }

  /// Returns the wait after a connection that lasted this long, or after a try that made none.
  fn after(&mut self, lasted: Option<Duration>) -> Duration {
    if let Some(lasted) = lasted {
      if lasted >= STEADY {
        self.early = Self::SHORTEST;
      }
      self.next = self.early;
      self.early = (self.early * 2).min(Self::LONGEST);
    }
    let pause = self.next;
    self.next = (pause * 2).min(Self::LONGEST);
    Duration::from_secs(pause)
  }
}

pub struct Reporter {
  connected: bool,
  is_watcher: bool,
  /// The newest reading that is saved with all before it, as far as Mako knows.
  latest: Option<i64>,
  looks: Looks,
  sender: Sender<Event>,
  /// The newest reading that came since `latest` was set.
  sent: Option<i64>,
  /// How far the clock of this computer was ahead of the one of the agent, each time that this grew, and what `latest`
  /// was then. The gap grows from one to the next.
  starts: Vec<(i64, Option<i64>)>,
}

impl Reporter {
  pub fn new(sender: Sender<Event>, latest: Option<i64>) -> Self {
    Self {
      connected: false,
      is_watcher: false,
      latest,
      looks: Looks::default(),
      sender,
      sent: None,
      starts: Vec::new(),
    }
  }

  /// The error as the log may show it. The log of a watcher holds no error text, since that can name an address or
  /// repeat what a host sent.
  pub fn explain(&self, error: &Error) -> String {
    if self.is_watcher {
      format!("{:?}", error.cause())
    } else {
      error.to_string()
    }
  }

  /// Whether this source runs for a watcher, which asks for no history and learns nothing about keys by itself.
  pub const fn is_watcher(&self) -> bool {
    self.is_watcher
  }

  pub fn latest(&self) -> Option<i64> {
    self.latest
  }

  pub async fn look(&mut self, result: Result<Inventory, String>) {
    let at = mako_model::now();
    self.looks = match result {
      Ok(_) => Looks::after(Some(at)),
      Err(_) => Looks {
        not_before: Some(Instant::now() + LOOK_AGAIN),
        ..self.looks
      },
    };
    self
      .send(Event::Look(result.map(|inventory| Box::new(Look::new(at, inventory)))))
      .await;
  }

  pub const fn looks(&self) -> Looks {
    self.looks
  }

  /// Waits for room in the channel. It drops the event when nobody listens any more.
  pub async fn send(&mut self, event: Event) {
    match &event {
      Event::Connected(_) => self.connected = true,
      Event::History(readings) => self.sent = self.sent.max(readings.iter().map(Reading::at).max()),
      Event::Snapshot(snapshot) => self.sent = self.sent.max(Some(snapshot.at())),
      _ => {}
    }
    if self.sender.send(event).await.is_err() {
      log::debug!("nobody is listening to this host");
    }
  }

  /// From when on an agent has to send its history, by the clock of this computer. That clock is ahead of the one of the
  /// agent by `gap`, in milliseconds.
  ///
  /// When the gap is smaller than before, somebody set one of the two clocks. The readings since the gap grew can have
  /// wrong times then, and hide that the true ones are missing. So this starts from before them.
  pub fn since(&mut self, gap: i64) -> Option<i64> {
    let far = mako_model::FARTHEST_AHEAD;
    while let Some((_, start)) = self.starts.pop_if(|(before, _)| gap < before.saturating_sub(far)) {
      self.latest = self.latest.min(start);
    }
    if self
      .starts
      .last()
      .is_none_or(|(before, _)| gap > before.saturating_add(far))
    {
      self.starts.push((gap, self.latest));
    }
    self.latest.min(Some(mako_model::now()))
  }

  /// Moves `latest` to the newest reading that came, if all of them are saved. Else it stays, and the next connection
  /// asks for the same time again. A time from the future came from a wrong clock, so the newest saved one before it
  /// takes its place.
  async fn settle(&mut self) {
    let is_possible = |at: &i64| agent::is_possible(*at);
    if self.is_watcher || self.sent.is_none() && self.latest.as_ref().is_none_or(is_possible) {
      return;
    }
    let (answer, mut answers) = mpsc::unbounded_channel();
    self.send(Event::AskingSaved(answer)).await;
    let sent = self.sent.take();
    if let Some(saved) = answers.recv().await {
      // An old reading would ask for history that is here already.
      let newest = self.latest.max(sent);
      self.latest = if newest.as_ref().is_none_or(is_possible) {
        newest
      } else {
        saved
      };
    }
    self.latest = self.latest.filter(is_possible);
  }
}

#[derive(WithSetters)]
#[getset(set_with = "pub")]
pub struct Source {
  /// The agent that approved this Mako, for a host that has one.
  approval: Option<KnownAgent>,
  certificate: Option<String>,
  #[getset(skip)]
  host: Target,
  /// How long to wait between two snapshots of an agent, for a caller that needs fewer than one each second.
  interval: Option<Duration>,
  #[getset(skip)]
  is_watcher: bool,
  /// Gives the key that proves which Mako this is. Mako asks for it anew on each connection with the agent in
  /// `approval`, and at no other time.
  key: AskKey,
  latest: Option<i64>,
  looks: Looks,
  #[getset(skip)]
  pace: Option<watch::Receiver<Option<Duration>>>,
  /// The `ssh` program, which only tests change.
  ssh: PathBuf,
  token: Option<Zeroizing<String>>,
}

impl Source {
  /// Reads a host for a watcher, which runs alone for months. It asks for few snapshots and no history, and guesses
  /// nothing: a TrueNAS host needs a key, its owner and a trusted certificate. The log names the host as the target
  /// does, so give that the ID from the setup as its name.
  pub fn for_watcher(host: Target) -> Self {
    Self {
      interval: Some(WATCHER_INTERVAL),
      is_watcher: true,
      ..Self::new(host)
    }
  }

  pub fn new(host: Target) -> Self {
    Self {
      approval: None,
      certificate: None,
      host,
      interval: None,
      is_watcher: false,
      key: AskKey::default(),
      latest: None,
      looks: Looks {
        is_on: false,
        last: None,
        not_before: None,
      },
      pace: None,
      ssh: "ssh".into(),
      token: None,
    }
  }

  /// Reads the host until it cannot, or nobody listens. It waits while the channel is full, so make one for
  /// `MOST_EVENTS`.
  pub async fn run(mut self, sender: Sender<Event>) {
    let mut reporter = Reporter::new(sender, self.latest);
    reporter.is_watcher = self.is_watcher;
    reporter.looks = self.looks;
    let mut pace = Pace::new(self.pace.take());
    let mut pause = Pause::new();
    let mut ping_failures = 0;
    loop {
      reporter.settle().await;
      pace.catch_up();
      let (started, started_at) = (Instant::now(), mako_model::now());
      let result = match self.host.source() {
        SourceType::Agent => {
          let approval = (self.approval.as_ref(), &self.key);
          agent::run(
            &self.host,
            self.token.as_deref(),
            approval,
            self.interval,
            &mut pace,
            &mut reporter,
          )
          .await
        }
        SourceType::Local => local::run(&mut pace, &mut reporter).await,
        SourceType::Ssh => ssh::run(&self.ssh, &self.host, &mut pace, &mut reporter).await,
        SourceType::TrueNas => {
          truenas::run(
            &mut self.host,
            self.token.as_deref(),
            &mut self.certificate,
            &mut ping_failures,
            &mut reporter,
          )
          .await
        }
      };
      let error = result.err().unwrap_or(Error::Closed);
      log::warn!("{}: {}", self.host.name(), reporter.explain(&error));
      if let Error::CertificateChanged {
        known,
        presented,
      } = error
      {
        reporter
          .send(Event::CertificateChanged {
            known,
            presented,
          })
          .await;
        return;
      }
      let stop = error.stop();
      reporter
        .send(Event::Disconnected {
          cause: error.cause(),
          // An error can repeat what a host sent.
          reason: mako_model::clean(&error.to_string(), REASON_LIMIT),
          stop,
        })
        .await;
      if stop.is_some() || reporter.sender.is_closed() {
        return;
      }
      // `Instant` can stand still while this computer sleeps, and a connection that a sleep ended is no trouble.
      let by_clock = Duration::from_millis(mako_model::now().saturating_sub(started_at).max(0) as u64);
      let lasted = match self.host.source() {
        // These have no history that Mako could ask for again and again, or that could fill a longer gap.
        SourceType::Local | SourceType::Ssh => STEADY,
        _ => started.elapsed().max(by_clock),
      };
      let was_connected = std::mem::take(&mut reporter.connected);
      sleep(pause.after(was_connected.then_some(lasted))).await;
    }
  }

  /// Follows how often Mako draws this host while it shows, and reads the host as if it did not show while there is
  /// nothing. A watcher keeps its own pace.
  pub fn with_pace(mut self, pace: watch::Receiver<Option<Duration>>) -> Self {
    if !self.is_watcher {
      self.pace = Some(pace);
    }
    self
  }
}

#[cfg(test)]
mod tests {
  use mako_model::Cause;
  use tokio::{sync::mpsc, time::timeout};

  use super::*;
  use crate::{
    agent::stand_in::StandIn as Agent,
    clock::LONG,
    truenas::stand_in::{Answer, KEY, NEWEST, OLDER, OWNER, StandIn as Nas},
  };

  mod pause {
    use super::*;

    mod after {
      use pretty_assertions::assert_eq;

      use super::*;

      const EARLY: Option<Duration> = Some(Duration::from_secs(59));

      fn seconds<const N: usize>(pause: &mut Pause, ends: [Option<Duration>; N]) -> [u64; N] {
        ends.map(|lasted| pause.after(lasted).as_secs())
      }

      #[test]
      fn it_grows_while_connections_end_early_and_starts_anew_after_a_steady_one() {
        let mut pause = Pause::new();
        assert_eq!(seconds(&mut pause, [EARLY; 6]), [2, 4, 8, 16, 30, 30]);
        assert_eq!(seconds(&mut pause, [Some(STEADY), EARLY, EARLY]), [2, 4, 8]);
      }

      #[test]
      fn it_is_short_for_a_host_that_was_away_and_drops_its_first_connection() {
        let mut pause = Pause::new();
        let ends = [Some(STEADY), None, None, None, None, EARLY, EARLY];
        assert_eq!(seconds(&mut pause, ends), [2, 4, 8, 16, 30, 4, 8]);
      }
    }
  }

  mod reporter {
    use super::*;

    const HOUR: i64 = 3_600_000;

    /// Takes a reading from this time, and settles with this answer of whoever keeps the history.
    async fn take(reporter: &mut Reporter, receiver: &mut mpsc::Receiver<Event>, at: i64, answer: Option<Option<i64>>) {
      let snapshot = mako_model::Snapshot::default().with_at(at);
      reporter.send(Event::Snapshot(Box::new(snapshot))).await;
      let listen = async {
        loop {
          if let Event::AskingSaved(asked) = receiver.recv().await.unwrap() {
            if let Some(saved) = answer {
              asked.send(saved).unwrap();
            }
            break;
          }
        }
      };
      tokio::join!(reporter.settle(), listen);
    }

    mod send {
      use super::*;

      #[tokio::test(start_paused = true)]
      async fn it_waits_while_the_channel_is_full_and_not_when_nobody_listens() {
        let (sender, mut receiver) = mpsc::channel(1);
        let mut reporter = Reporter::new(sender, None);
        reporter.send(Event::Looked(1)).await;
        {
          let second = reporter.send(Event::Looked(2));
          tokio::pin!(second);
          assert!(timeout(Duration::from_secs(60), &mut second).await.is_err());
          assert!(matches!(receiver.recv().await, Some(Event::Looked(1))));
          second.await;
        }
        assert!(matches!(receiver.recv().await, Some(Event::Looked(2))));
        drop(receiver);
        for at in 3..6 {
          reporter.send(Event::Looked(at)).await;
        }
      }
    }

    mod settle {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_keeps_no_time_from_the_future() {
        let now = mako_model::now();
        for (answer, expected) in [(Some(Some(now - HOUR)), Some(now - HOUR)), (None, None)] {
          let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
          let mut reporter = Reporter::new(sender, Some(now + HOUR));
          take(&mut reporter, &mut receiver, now + 2 * HOUR, answer).await;
          assert_eq!(reporter.latest, expected);
        }
      }
    }

    mod since {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_starts_at_the_last_true_reading_after_a_clock_that_was_an_hour_ahead() {
        let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
        let now = mako_model::now();
        let (first, last_true) = (now - 9 * HOUR, now - 3 * HOUR);
        let mut reporter = Reporter::new(sender, Some(first));
        assert_eq!(reporter.since(0), Some(first));
        take(&mut reporter, &mut receiver, last_true, Some(Some(last_true))).await;
        assert_eq!(reporter.since(HOUR), Some(last_true));
        // The newest saved reading before the future also has a wrong time.
        take(&mut reporter, &mut receiver, now + HOUR, Some(Some(now - 1000))).await;
        for _ in 0..2 {
          // The second time no reading came on the connection before.
          assert_eq!(reporter.since(0), Some(last_true));
        }
        take(&mut reporter, &mut receiver, now, Some(Some(now))).await;
        assert_eq!(reporter.since(0), Some(now));
        // A reading can be a little ahead, and the next request still asks for nothing from the future.
        take(&mut reporter, &mut receiver, now + 200_000, Some(Some(now))).await;
        assert!(reporter.since(0) <= Some(mako_model::now()));
      }
    }
  }

  mod source {
    use super::*;

    mod for_watcher {
      use mako_model::{Snapshot, Tasks};
      use pretty_assertions::assert_eq;
      use serde_json::json;

      use super::*;
      use crate::{recorder, truenas::stand_in::Certificate};

      /// The ID of the host in the setup of a watcher.
      const ID: &str = "00000000000000000000000000000001";
      const MARK: &str = "marked-text";

      struct Watch {
        receiver: mpsc::Receiver<Event>,
        task: tokio::task::JoinHandle<()>,
      }

      impl Watch {
        fn start(source: Source) -> Self {
          let (sender, receiver) = mpsc::channel(MOST_EVENTS);
          Self {
            receiver,
            task: tokio::spawn(source.run(sender)),
          }
        }

        /// Waits for a snapshot that has the list of apps.
        async fn apps(&mut self) -> Box<Snapshot> {
          loop {
            let snapshot = self.snapshot().await;
            if snapshot.apps().is_some() {
              return snapshot;
            }
          }
        }

        /// Waits until the host is lost, and fails on an event that a watcher has no use for.
        async fn lose(&mut self) -> Cause {
          loop {
            let event = self.next().await;
            if let Some(cause) = event.cause() {
              return cause;
            }
          }
        }

        async fn next(&mut self) -> Event {
          let event = timeout(LONG, self.receiver.recv()).await.unwrap().unwrap();
          assert!(
            !matches!(
              event,
              Event::AskingKeyOwner(_) | Event::History(_) | Event::KeyOwner(_) | Event::Trusted(_)
            ),
            "{event:?}"
          );
          event
        }

        async fn snapshot(&mut self) -> Box<Snapshot> {
          loop {
            if let Event::Snapshot(snapshot) = self.next().await {
              return snapshot;
            }
          }
        }
      }

      impl Drop for Watch {
        fn drop(&mut self) {
          self.task.abort();
        }
      }

      /// A source with all that a TrueNAS host needs.
      fn trusted(nas: &Nas) -> Source {
        let host = Target::new(ID, &nas.address, SourceType::TrueNas).with_key_owner(Some(OWNER.into()));
        let certificate = nas.script().certificate.as_ref().map(Certificate::fingerprint);
        Source::for_watcher(host)
          .with_certificate(certificate)
          .with_token(Some(Zeroizing::new(KEY.into())))
      }

      #[tokio::test]
      async fn it_asks_for_no_history_at_any_connection() {
        for version in [OLDER, NEWEST] {
          let nas = Nas::start(version).await;
          let mut watch = Watch::start(trusted(&nas));
          for _ in 0..2 {
            watch.snapshot().await;
            nas.hang_up().await;
            assert_eq!(watch.lose().await, Cause::NoAnswer);
          }
          assert_eq!(nas.calls("reporting.graphs") + nas.calls("reporting.get_data"), 0);
          assert_eq!(nas.calls("auth.me"), 0);
        }
        let agent = Agent::start("26.12.2", None).await;
        let mut watch = Watch::start(Source::for_watcher(Target::new(ID, &agent.address, SourceType::Agent)));
        for _ in 0..2 {
          watch.snapshot().await;
          agent.hang_up();
          assert_eq!(watch.lose().await, Cause::NoAnswer);
        }
        assert_eq!(agent.script().histories, [Some(i64::MAX); 2]);
      }

      #[tokio::test]
      async fn it_asks_truenas_for_no_live_app_or_container_data() {
        for version in [OLDER, NEWEST] {
          let nas = Nas::start(version).await;
          let snapshot = Watch::start(trusted(&nas)).apps().await;
          assert_eq!(snapshot.apps().unwrap().len(), 2);
          assert_eq!(nas.calls("container.query"), 0);
          let script = nas.script();
          let subscribed: Vec<_> = script
            .received
            .iter()
            .filter(|(method, _)| method == "core.subscribe")
            .map(|(_, sent)| sent[0].as_str().unwrap())
            .collect();
          assert_eq!(subscribed, [r#"reporting.realtime:{"interval":2}"#]);
        }
      }

      #[test]
      fn it_keeps_its_own_pace() {
        let pace = || watch::channel(Some(Duration::from_millis(100))).1;
        let target = || Target::new(ID, "", SourceType::Local);
        assert!(Source::for_watcher(target()).with_pace(pace()).pace.is_none());
        assert!(Source::new(target()).with_pace(pace()).pace.is_some());
      }

      #[tokio::test]
      async fn it_logs_an_id_and_a_cause_and_no_word_of_an_error() {
        recorder::start();
        let refusal = || Answer::Error(json!({"code":-32001,"message":MARK,"data":{"reason":MARK}}));
        for version in [OLDER, NEWEST] {
          let nas = Nas::start(version).await;
          let source = trusted(&nas);
          nas.script().certificate = Some(Certificate::self_signed());
          assert_eq!(Watch::start(source).lose().await, Cause::CertificateChanged);

          for method in ["auth.login_with_api_key", "auth.login_ex"] {
            nas.on(method, move |_| refusal());
          }
          assert_eq!(Watch::start(trusted(&nas)).lose().await, Cause::CannotRead);
          for method in ["auth.login_with_api_key", "auth.login_ex"] {
            nas.on(method, |_| Answer::Usual);
          }

          nas.on("privilege.become_readonly", move |_| refusal());
          for method in ["app.query", "system.info"] {
            nas.on(method, |_| Answer::Result(json!({MARK:[MARK]})));
          }
          Watch::start(trusted(&nas)).snapshot().await;
          nas.on("core.subscribe", move |_| refusal());
          assert_eq!(Watch::start(trusted(&nas)).lose().await, Cause::CannotRead);
        }
        let agent = Agent::start("26.12.1", None).await;
        agent.script().secret = Some(MARK.into());
        let target = || Target::new(ID, &agent.address, SourceType::Agent);
        assert_eq!(
          Watch::start(Source::for_watcher(target())).lose().await,
          Cause::OldAgent
        );
        agent.leave();
        assert_eq!(
          Watch::start(Source::for_watcher(target())).lose().await,
          Cause::NoAnswer
        );
        #[cfg(unix)]
        {
          let folder = tempfile::tempdir().unwrap();
          let ssh = crate::ssh::stand_in::StandIn::new(folder.path());
          ssh.fail(&format!("{MARK}@127.0.0.1: Permission denied (publickey)."), 255);
          let source = Source::for_watcher(Target::new(ID, "127.0.0.1", SourceType::Ssh)).with_ssh(ssh.path());
          assert_eq!(Watch::start(source).lose().await, Cause::SshLoginRefused);
        }
        let log = recorder::text();
        let lines: Vec<&str> = log.lines().filter(|line| line.contains(ID)).collect();
        for cause in [
          "CertificateChanged",
          "OldAgent",
          "NoAnswer",
          "no read-only login: CannotRead",
        ] {
          assert!(lines.contains(&format!("{ID}: {cause}").as_str()), "{log}");
        }
        for secret in [MARK, "127.0.0.1", KEY, OWNER] {
          assert!(lines.iter().all(|line| !line.contains(secret)), "{secret} is in {log}");
        }
        assert!(!log.contains(MARK), "{log}");
      }

      #[tokio::test]
      async fn it_reads_an_agent_from_the_second_release_on() {
        let agent = Agent::start("26.12.2", None).await;
        let source = || Source::for_watcher(Target::new(ID, &agent.address, SourceType::Agent));
        Watch::start(source()).snapshot().await;
        agent.script().secret = Some("0".repeat(64));
        assert_eq!(Watch::start(source()).lose().await, Cause::OldAgent);
      }

      #[tokio::test]
      async fn it_reads_no_process_of_this_computer() {
        let target = || Target::new(ID, "", SourceType::Local);
        for (source, has_processes) in [(Source::for_watcher(target()), false), (Source::new(target()), true)] {
          let snapshot = Watch::start(source).snapshot().await;
          let Tasks::Processes(processes) = snapshot.tasks() else {
            panic!("a host lists processes");
          };
          assert_eq!(!processes.is_empty(), has_processes);
          assert!(snapshot.memory().total() > 0);
        }
      }

      #[cfg(unix)]
      #[tokio::test]
      async fn it_reads_no_process_over_ssh() {
        let folder = tempfile::tempdir().unwrap();
        let ssh = crate::ssh::stand_in::StandIn::new(folder.path());
        let target = || Target::new(ID, "127.0.0.1", SourceType::Ssh);
        for (source, has_processes) in [(Source::for_watcher(target()), false), (Source::new(target()), true)] {
          let snapshot = Watch::start(source.with_ssh(ssh.path())).snapshot().await;
          let Tasks::Processes(processes) = snapshot.tasks() else {
            panic!("a host lists processes");
          };
          assert_eq!(!processes.is_empty(), has_processes);
          assert!(snapshot.memory().total() > 0);
        }
      }

      #[tokio::test]
      async fn it_sends_a_truenas_host_nothing_until_all_is_known() {
        for version in [OLDER, NEWEST] {
          let nas = Nas::start(version).await;
          let unowned = |owner: Option<&str>| {
            let mut source = trusted(&nas);
            source.host = source.host.with_key_owner(owner.map(Into::into));
            source
          };
          for (source, cause) in [
            (trusted(&nas).with_token(None), Cause::KeyMissing),
            (unowned(None), Cause::KeyOwnerMissing),
            (unowned(Some("")), Cause::KeyOwnerMissing),
            (trusted(&nas).with_certificate(None), Cause::CertificateChanged),
          ] {
            assert_eq!(Watch::start(source).lose().await, cause);
          }
          assert!(nas.script().paths.is_empty());

          let other = trusted(&nas).with_certificate(Some("another".into()));
          assert_eq!(Watch::start(other).lose().await, Cause::CertificateChanged);
          let mut plain = trusted(&nas);
          plain.host =
            Target::new(ID, &format!("http://{}", nas.address), SourceType::TrueNas).with_key_owner(Some(OWNER.into()));
          assert_eq!(Watch::start(plain).lose().await, Cause::PlainHttp);
          assert!(nas.script().received.is_empty());
        }
      }

      #[tokio::test]
      async fn it_takes_a_certificate_that_this_computer_trusts_and_remembers_none() {
        let nas = Nas::start(NEWEST).await;
        let source = trusted(&nas);
        let first = nas.script().certificate.clone();
        let trusted_here = crate::truenas::stand_in::Authority::generate().sign();
        nas.script().certificate = Some(trusted_here);
        let mut watch = Watch::start(source);
        watch.snapshot().await;
        nas.hang_up().await;
        assert_eq!(watch.lose().await, Cause::NoAnswer);
        // The one from the setup still counts.
        nas.script().certificate = first;
        watch.snapshot().await;
        // The key went out in no login.
        assert_eq!(nas.calls("auth.login_with_api_key"), 0);
      }
    }

    mod run {
      use futures_util::FutureExt;
      use mako_model::Response;
      use pretty_assertions::assert_eq;
      use serde_json::json;

      use super::*;
      use crate::clock;

      /// Runs a source until it loses the host, and returns the cause and whether it stopped.
      async fn lose(source: Source) -> (Cause, bool) {
        let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
        let task = tokio::spawn(source.run(sender));
        loop {
          let event = timeout(LONG, receiver.recv()).await.unwrap().unwrap();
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

      #[tokio::test(start_paused = true)]
      async fn it_asks_for_saved_history_once_and_waits_longer_each_time() {
        const HOUR: i64 = 3_600_000;
        let _clock = clock::stop();
        let agent = Agent::start("26.12.4", None).await;
        // Its readings are older than its history, so only the history can move the start.
        agent.script().lag = 2 * HOUR;
        let first = mako_model::now() - 3 * HOUR;
        let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
        let source = Source::new(Target::new("box", &agent.address, SourceType::Agent)).with_latest(Some(first));
        let task = tokio::spawn(source.run(sender));
        let mut next = async || timeout(LONG, receiver.recv()).await.unwrap().unwrap();
        let mut expected = vec![Some(first)];
        for (round, (pause, is_saved)) in [(2, true), (4, false), (8, true), (16, true), (30, true), (30, true)]
          .into_iter()
          .enumerate()
        {
          while !matches!(next().await, Event::Snapshot(_)) {}
          assert_eq!(agent.script().histories, expected);
          let at = first + HOUR + (round as i64 + 1) * 60_000;
          agent.whisper(&Response::History {
            readings: vec![Reading::default().with_at(at - 1), Reading::default().with_at(at)],
          });
          agent.whisper_text("no message".into());
          while !matches!(next().await, Event::Disconnected { .. }) {}
          let ended = Instant::now();
          tokio::time::advance(Duration::from_secs(pause - 1)).await;
          assert!(next().now_or_never().is_none(), "it waits less than {pause} seconds");
          tokio::time::advance(Duration::from_secs(1)).await;
          let Event::AskingSaved(answer) = next().await else {
            panic!("it does not ask what is saved");
          };
          assert_eq!(ended.elapsed().as_secs(), pause);
          if is_saved {
            answer.send(None).unwrap();
          }
          expected.push(if is_saved { Some(at) } else { expected[round] });
        }
        task.abort();
      }

      #[tokio::test]
      async fn it_asks_for_all_since_a_clock_went_ahead_once_it_is_right() {
        const HOUR: i64 = 3_600_000;
        let agent = Agent::start("26.12.4", None).await;
        // As an agent looks to a computer whose clock is an hour ahead.
        agent.script().clock = -HOUR;
        let first = mako_model::now() - 3 * HOUR;
        let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
        let source = Source::new(Target::new("box", &agent.address, SourceType::Agent)).with_latest(Some(first));
        let task = tokio::spawn(source.run(sender));
        for connections in 1..=3 {
          loop {
            match timeout(LONG, receiver.recv()).await.unwrap().unwrap() {
              Event::AskingSaved(answer) => answer.send(Some(mako_model::now())).unwrap(),
              Event::Snapshot(_) => break,
              _ => {}
            }
          }
          assert_eq!(agent.script().histories.len(), connections);
          agent.script().clock = 0;
          agent.hang_up();
        }
        task.abort();
        let histories = agent.script().histories.clone();
        // The two clocks are read a moment apart.
        assert!((histories[0].unwrap() - (first - HOUR)).abs() < 60_000, "{histories:?}");
        assert_eq!(histories[1], Some(first));
        assert!(histories[2] > Some(first + 2 * HOUR), "{histories:?}");
      }

      #[tokio::test]
      async fn it_asks_truenas_for_no_interval_under_two_seconds() {
        for version in [OLDER, NEWEST] {
          let nas = Nas::start(version).await;
          let host = Target::new("nas", &nas.address, SourceType::TrueNas).with_key_owner(Some(OWNER.into()));
          let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
          let source = Source::new(host)
            .with_pace(watch::channel(Some(Duration::from_millis(100))).1)
            .with_token(Some(Zeroizing::new(KEY.into())));
          let task = tokio::spawn(source.run(sender));
          let mut next = async || while !matches!(receiver.recv().await, Some(Event::Snapshot(_))) {};
          timeout(LONG, next()).await.unwrap();
          let script = nas.script();
          let subscribed = script.received.iter().filter(|(method, _)| method == "core.subscribe");
          let realtime: Vec<&str> = subscribed
            .filter_map(|(_, sent)| sent[0].as_str())
            .filter(|name| name.contains("interval"))
            .collect();
          assert!(!realtime.is_empty());
          assert!(
            realtime.iter().all(|name| name.contains(r#""interval":2"#)),
            "{realtime:?}"
          );
          task.abort();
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
    }
  }
}
