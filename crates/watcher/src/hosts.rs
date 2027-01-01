use std::{collections::HashMap, future::Future, time::Duration};

use mako_model::{Cause, HostSource, Item, ItemId, Target, UpdateState, WatchedHost};
use mako_sources::{Event, MOST_EVENTS, Source};
use tokio::{
  sync::mpsc::{self, Sender, UnboundedReceiver, UnboundedSender},
  task::{AbortHandle, JoinSet},
  time::sleep,
};
use zeroize::Zeroizing;

use crate::alerts::Report;

/// How long to wait before a host starts again that stopped until somebody helps, such as after a refused login. The
/// help can come at the host, where the watcher does not see it.
const PATIENCE: Duration = Duration::from_secs(300);
/// How long to wait before a host starts again whose code failed.
const REST: Duration = Duration::from_secs(10);

/// What a host said, with the start that it belongs to.
struct Heard {
  host: ItemId,
  number: u64,
  /// Nothing for an event that no alert needs.
  report: Option<Report>,
}

/// Reads the hosts of a setup, each in a task of its own, so that none holds up another.
pub struct Hosts {
  events: UnboundedReceiver<Heard>,
  /// Goes up with each start. What comes with the number of an older start counts for nothing.
  number: u64,
  running: HashMap<ItemId, Running>,
  sender: UnboundedSender<Heard>,
  /// The `ssh` program, which only tests change.
  #[cfg(test)]
  ssh: Option<std::path::PathBuf>,
}

impl Hosts {
  /// Waits for what the next host says. It is safe to drop this and call it again.
  pub async fn next(&mut self) -> (ItemId, Report) {
    loop {
      // This never ends, since `self` holds a sender.
      let Some(heard) = self.events.recv().await else {
        continue;
      };
      let is_current = self
        .running
        .get(&heard.host)
        .is_some_and(|running| running.number == heard.number);
      if let Some(report) = heard.report.filter(|_| is_current) {
        return (heard.host, report);
      }
    }
  }

  /// Reads these hosts from now on. One that is gone stops at once, and one that is read in another way starts again. A
  /// new name changes nothing, and a host that needs a key and has none is not read. It has to run inside a runtime.
  pub fn set(&mut self, hosts: &[Item<WatchedHost>]) {
    self.running.retain(|id, running| {
      hosts
        .iter()
        .any(|host| host.id() == *id && running.is_for(host.value()))
    });
    // A host whose key Mako cannot read now waits for it.
    for host in hosts.iter().filter(|host| host.value().check_secrets().is_ok()) {
      if self.running.contains_key(&host.id()) {
        continue;
      }
      self.number += 1;
      let (id, number, sender) = (host.id(), self.number, self.sender.clone());
      let tell = move |event| {
        let _ = sender.send(Heard {
          host: id,
          number,
          report: report(event),
        });
      };
      let value = host.value().clone();
      #[cfg(test)]
      let ssh = self.ssh.clone();
      let run = move |events| {
        let source = source(id, &value);
        #[cfg(test)]
        let source = match &ssh {
          Some(ssh) => source.with_ssh(ssh.clone()),
          None => source,
        };
        source.run(events)
      };
      let running = Running {
        number,
        task: tokio::spawn(keep(id, run, tell)).abort_handle(),
        value: host.value().clone(),
      };
      self.running.insert(id, running);
    }
  }
}

impl Default for Hosts {
  fn default() -> Self {
    let (sender, events) = mpsc::unbounded_channel();
    Self {
      events,
      number: 0,
      running: HashMap::new(),
      sender,
      #[cfg(test)]
      ssh: None,
    }
  }
}

/// A host that is read now. It stops when this is dropped.
struct Running {
  number: u64,
  task: AbortHandle,
  value: WatchedHost,
}

impl Running {
  /// Whether it reads this host in the same way.
  fn is_for(&self, host: &WatchedHost) -> bool {
    self.value.address() == host.address() && self.value.source() == host.source()
  }
}

impl Drop for Running {
  fn drop(&mut self) {
    self.task.abort();
  }
}

/// Reads one host for as long as it is wanted, and starts again when that ends in any way.
async fn keep<F>(id: ItemId, run: impl Fn(Sender<Event>) -> F, tell: impl Fn(Event))
where
  F: Future<Output = ()> + Send + 'static,
{
  loop {
    let (sender, mut events) = mpsc::channel(MOST_EVENTS);
    // The set stops its task when this function is dropped.
    let mut tasks = JoinSet::new();
    tasks.spawn(run(sender));
    while let Some(event) = events.recv().await {
      tell(event);
    }
    if tasks.join_next().await.is_some_and(|result| result.is_err()) {
      log::error!("{id}: the code that reads this host failed, and starts again");
      tell(Event::Disconnected {
        cause: Cause::CannotRead,
        reason: String::new(),
        stop: None,
      });
      sleep(REST).await;
    } else {
      sleep(PATIENCE).await;
    }
  }
}

/// What an event means for alerts. The text of an error ends here.
fn report(event: Event) -> Option<Report> {
  if let Some(cause) = event.cause() {
    return Some(Report::Lost(cause));
  }
  match event {
    Event::Agent {
      orders,
      version,
      ..
    } => Some(Report::Agent {
      orders,
      version,
    }),
    Event::Slow => Some(Report::Slow),
    Event::Snapshot(snapshot) => Some(Report::Reading(snapshot)),
    Event::Update(update) => Some(Report::Installing(update.state == UpdateState::Installing)),
    _ => None,
  }
}

/// The log of a source names the host as its target does. So the target gets the ID.
fn source(id: ItemId, host: &WatchedHost) -> Source {
  let target = host.target();
  let target =
    Target::new(&id.to_string(), target.address(), target.source()).with_key_owner(target.key_owner().clone());
  let source = Source::for_watcher(target);
  #[cfg(any(test, feature = "stand-in"))]
  let source = match SSH.get() {
    Some(program) => source.with_ssh(program.clone()),
    None => source,
  };
  match host.source() {
    HostSource::TrueNas {
      certificate,
      key,
      ..
    } => source
      .with_certificate(Some(certificate.clone()))
      .with_token(key.as_ref().map(|key| Zeroizing::new(key.expose().to_owned()))),
    HostSource::Agent | HostSource::Local | HostSource::Ssh => source,
  }
}

/// The program that a test puts in the place of `ssh`, for every watcher in the process.
#[cfg(any(test, feature = "stand-in"))]
static SSH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Puts this program in the place of `ssh`, for every watcher in the process from now on. A second call changes
/// nothing.
#[cfg(any(test, feature = "stand-in"))]
pub fn use_ssh(program: std::path::PathBuf) {
  let _ = SSH.set(program);
}

#[cfg(test)]
mod tests {
  use mako_model::UpdateOrders;
  use tokio::time::timeout;

  use super::*;

  fn id(number: u8) -> ItemId {
    format!("{number:016x}").try_into().unwrap()
  }

  /// Waits for the next report, but not forever.
  async fn next(hosts: &mut Hosts) -> (ItemId, Report) {
    timeout(Duration::from_secs(20), hosts.next()).await.unwrap()
  }

  mod hosts {
    use mako_sources::agent_stand_in::StandIn as Agent;

    use super::*;

    fn agent(name: &str, address: &str) -> WatchedHost {
      WatchedHost::new(name, address, HostSource::Agent)
    }

    fn item(number: u8, host: WatchedHost) -> Item<WatchedHost> {
      Item::new(id(number), host)
    }

    /// Waits for a reading of this host.
    async fn read(hosts: &mut Hosts, number: u8) {
      loop {
        if let (host, Report::Reading(_)) = next(hosts).await
          && host == id(number)
        {
          return;
        }
      }
    }

    mod next {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_drops_what_an_old_connection_still_says() {
        let mut hosts = Hosts::default();
        // Nobody reads these addresses, since the test never waits.
        hosts.set(&[item(1, agent("nas", "127.0.0.1:1"))]);
        let old = hosts.running[&id(1)].number;
        hosts.set(&[
          item(1, agent("nas", "127.0.0.1:2")),
          item(2, agent("pi", "127.0.0.1:3")),
        ]);
        for host in [id(1), id(3)] {
          for event in [
            Event::Snapshot(Box::default()),
            Event::Disconnected {
              cause: Cause::KeyRefused,
              reason: String::new(),
              stop: None,
            },
            Event::CertificateChanged {
              known: String::new(),
              presented: String::new(),
            },
          ] {
            let late = Heard {
              host,
              number: old,
              report: report(event),
            };
            assert!(late.report.is_some());
            hosts.sender.send(late).unwrap();
          }
        }
        for host in [id(1), id(2)] {
          let current = Heard {
            host,
            number: hosts.running[&host].number,
            report: Some(Report::Lost(Cause::NoAnswer)),
          };
          hosts.sender.send(current).unwrap();
        }
        for expected in [id(1), id(2)] {
          let (host, report) = next(&mut hosts).await;
          assert_eq!(host, expected);
          assert!(matches!(report, Report::Lost(Cause::NoAnswer)));
        }
      }

      #[cfg(unix)]
      #[tokio::test]
      async fn it_reads_an_agent_a_truenas_host_and_one_over_ssh_beside_one_that_hangs() {
        use mako_model::{Condition, Contact, Reported, Rule, RuleHosts, Secret, Setup};
        use mako_sources::{ssh_stand_in::StandIn as Ssh, stand_in};

        use crate::{Alerts, Now};

        let agent_host = Agent::start("26.12.2", Some(UpdateOrders::Accepted)).await;
        let nas = stand_in::StandIn::start(stand_in::NEWEST).await;
        let older = stand_in::StandIn::start(stand_in::OLDER).await;
        let folder = tempfile::tempdir().unwrap();
        // It asks nobody for a password.
        let ssh = Ssh::new(folder.path());
        // It takes connections and never says a word.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let condition = Condition::HostDown {
          minutes: 5,
        };
        let source = |nas: &stand_in::StandIn| HostSource::TrueNas {
          certificate: nas.script().certificate.as_ref().unwrap().fingerprint(),
          key: Some(Secret::new(stand_in::KEY)),
          key_owner: stand_in::OWNER.into(),
        };
        let mut hosts = Hosts {
          ssh: Some(ssh.path()),
          ..Hosts::default()
        };
        let setup = Setup {
          hosts: vec![
            item(1, agent("silent", &silent.local_addr().unwrap().to_string())),
            item(2, agent("agent", &agent_host.address)),
            item(3, WatchedHost::new("nas", &nas.address, source(&nas))),
            item(4, WatchedHost::new("pi", "sam@pi.lan", HostSource::Ssh)),
            item(5, WatchedHost::new("older", &older.address, source(&older))),
          ],
          rules: vec![Item::new(
            id(9),
            Rule::new("All", condition, RuleHosts::Every, Vec::new(), None),
          )],
          ..Setup::default()
        };
        hosts.set(&setup.hosts);
        let mut alerts = Alerts::default();
        alerts.set_setup(Now::default(), setup);
        let health = |alerts: &Alerts| {
          let health: Vec<_> = alerts.health(Now::default()).map(|(_, health)| health).collect();
          health
        };
        // All of them are connected, and both app lists have arrived.
        while !(1..5).all(|at| health(&alerts)[at].contact == Contact::Connected)
          || [2, 4]
            .iter()
            .any(|at| health(&alerts)[*at].reports.apps != Reported::Yes)
        {
          let (host, report) = next(&mut hosts).await;
          alerts.report(Now::default(), host, report);
        }
        let needs_action = health(&alerts)
          .iter()
          .map(|health| health.reports.needs_action)
          .collect::<Vec<_>>();
        assert_eq!(
          needs_action,
          [
            Reported::Unknown,
            Reported::No,
            Reported::Yes,
            Reported::No,
            Reported::No
          ]
        );
        // From here on nothing moves but the clock, until Mako has waited long enough for the silent host.
        tokio::time::pause();
        while health(&alerts)[0].contact == Contact::Waiting {
          let (host, report) = hosts.next().await;
          alerts.report(Now::default(), host, report);
        }
        assert_eq!(health(&alerts)[0].contact, Contact::NoAnswer);
      }
    }

    mod set {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_connects_again_only_for_what_changes_the_way_to_a_host() {
        let first = Agent::start("26.12.2", Some(UpdateOrders::Accepted)).await;
        let second = Agent::start("26.12.2", Some(UpdateOrders::Accepted)).await;
        let connections = |agent: &Agent| agent.script().histories.len();
        let mut hosts = Hosts::default();
        hosts.set(&[item(1, agent("nas", &first.address))]);
        read(&mut hosts, 1).await;
        hosts.set(&[item(1, agent("other", &first.address))]);
        assert_eq!((hosts.number, connections(&first)), (1, 1));
        hosts.set(&[item(1, agent("other", &second.address))]);
        read(&mut hosts, 1).await;
        assert_eq!((connections(&first), connections(&second)), (1, 1));
        hosts.set(&[item(2, agent("late", &first.address))]);
        read(&mut hosts, 2).await;
        assert!(!hosts.running.contains_key(&id(1)));
        let way = |owner: &str, certificate: &str, key: &str| {
          let source = HostSource::TrueNas {
            certificate: certificate.into(),
            key: Some(mako_model::Secret::new(key)),
            key_owner: owner.into(),
          };
          item(3, WatchedHost::new("nas", "127.0.0.1:1", source))
        };
        let before = hosts.number;
        for (host, starts) in [
          (way("sam", "00", "0"), 1),
          (way("sam", "00", "0"), 1),
          (way("root", "00", "0"), 2),
          (way("root", "01", "0"), 3),
          (way("root", "01", "1"), 4),
          (item(3, WatchedHost::new("nas", "127.0.0.1:1", HostSource::Ssh)), 5),
        ] {
          hosts.set(&[host]);
          assert_eq!(hosts.number - before, starts);
        }
      }

      #[tokio::test]
      async fn it_reads_no_host_that_lacks_its_key() {
        let source = HostSource::TrueNas {
          certificate: "0".repeat(64),
          key: None,
          key_owner: "root".into(),
        };
        let mut hosts = Hosts::default();
        hosts.set(&[item(1, WatchedHost::new("nas", "127.0.0.1:1", source))]);
        assert!(hosts.running.is_empty());
      }
    }
  }

  mod keep {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn it_starts_again_after_a_failure_and_after_a_stop() {
      let starts = AtomicUsize::new(0);
      let run = |events: Sender<Event>| {
        let start = starts.fetch_add(1, Ordering::Relaxed);
        async move {
          assert!(start > 0, "nobody planned this");
          events.send(Event::Snapshot(Box::default())).await.unwrap();
        }
      };
      let told = std::cell::RefCell::new(Vec::new());
      let tell = |event| {
        told.borrow_mut().push(match report(event).unwrap() {
          Report::Lost(cause) => format!("{cause:?}"),
          _ => "reading".into(),
        });
      };
      let _ = timeout(REST + PATIENCE + Duration::from_secs(1), keep(id(1), run, tell)).await;
      assert_eq!(*told.borrow(), ["CannotRead", "reading", "reading"]);
    }
  }
}
