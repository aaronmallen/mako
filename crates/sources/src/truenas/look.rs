//! What a TrueNAS host is and what runs on it, from answers that come between the live stats.

use std::{collections::HashMap, time::Duration};

use mako_collector::inventory::{addresses, computer_name, cpu_name};
use mako_model::{Disk, Facts, Inventory, Part, Source};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep_until};

use super::{
  client::{self, Client, NEWEST},
  model::{Application, Container},
};
use crate::Error;

/// How long TrueNAS may take for all of the answers.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
struct Address {
  address: String,
}

/// A disk, without the serial number that TrueNAS has too.
#[derive(Deserialize)]
struct Drive {
  #[serde(default)]
  model: Option<String>,
  name: String,
  #[serde(default)]
  size: Option<u64>,
}

/// One look, from its first question to its last answer.
pub struct Look {
  answers: HashMap<&'static str, Result<Value, Error>>,
  ends: Instant,
  /// Why Mako could not use the first bad answer.
  failure: Option<String>,
  has_containers: bool,
  /// Whether Mako could read one of the answers.
  has_read: bool,
  /// The number of each question that has no answer yet.
  open: Vec<(u64, &'static str)>,
}

impl Look {
  /// Asks for all at once and waits for no answer.
  pub async fn start(client: &mut Client) -> Result<Self, Error> {
    let has_containers = client.version() == NEWEST;
    let mut look = Self {
      answers: HashMap::new(),
      ends: Instant::now() + PATIENCE,
      failure: None,
      has_containers,
      has_read: false,
      open: Vec::new(),
    };
    let questions = [
      ("app.query", json!([])),
      // The rest of what TrueNAS knows about a disk, such as its serial number, stays there.
      ("disk.query", json!([[], {"select":["model","name","size"]}])),
      ("interface.ip_in_use", json!([])),
      ("system.info", json!([])),
    ];
    let containers = has_containers.then(|| ("container.query", json!([])));
    for (method, params) in questions.into_iter().chain(containers) {
      look.open.push((client.request(method, params).await?, method));
    }
    Ok(look)
  }

  /// Waits until TrueNAS had its time.
  pub async fn end(&self) {
    sleep_until(self.ends).await;
  }

  /// Gives the inventory. A question with no good answer marks its own part as failed, and a look with none at all
  /// fails.
  pub fn finish(mut self) -> Result<Inventory, String> {
    let system = self.take::<System>("system.info");
    let fact = |read: fn(&System) -> Option<String>| match &system {
      Ok(system) => read(system).map_or(Part::Missing, Part::Read),
      Err(reason) => Part::Failed(reason.clone()),
    };
    let facts = Facts::default()
      .with_addresses(list(
        self
          .take::<Vec<Address>>("interface.ip_in_use")
          .map(|found| addresses(found.iter().map(|address| address.address.as_str()))),
      ))
      .with_computer(fact(|system| {
        let field = |field: &Option<String>| field.clone().unwrap_or_default();
        computer_name(&field(&system.system_manufacturer), &field(&system.system_product))
      }))
      .with_cpu(fact(|system| Some(cpu_name(&system.model, system.cores))))
      .with_disks(list(self.take::<Vec<Drive>>("disk.query").map(|drives| {
        let disks = drives.into_iter().map(|drive| {
          let model = drive.model.filter(|model| !model.trim().is_empty());
          Disk::new(model.unwrap_or(drive.name), drive.size.filter(|size| *size > 0))
        });
        let mut disks: Vec<Disk> = disks.collect();
        disks.sort();
        disks
      })))
      .with_memory(match &system {
        Ok(system) => Part::Read(system.physmem),
        Err(reason) => Part::Failed(reason.clone()),
      })
      .with_system(fact(|system| {
        let version = system
          .version
          .trim_start_matches("TrueNAS-")
          .trim_start_matches("SCALE-");
        Some(format!("TrueNAS {version}"))
      }));
    let mut inventory = Inventory::default().with_facts(facts);
    let apps = self.take::<Vec<Application>>("app.query");
    inventory = inventory.with_apps(list(apps.map(|apps| sorted(apps.iter().map(Application::installed)))));
    if self.has_containers {
      let containers = self.take::<Vec<Container>>("container.query");
      let containers = list(containers.map(|containers| sorted(containers.iter().map(Container::installed))));
      inventory = inventory.with_containers(vec![Source::new("TrueNAS", containers)]);
    }
    if self.has_read {
      Ok(inventory)
    } else {
      Err(self.failure.unwrap_or_else(late))
    }
  }

  /// Takes a message if it answers one of the questions, and gives it back if not.
  pub fn hear(&mut self, message: Value) -> Option<Value> {
    let id = message["id"].as_u64();
    let Some(index) = self.open.iter().position(|(asked, _)| Some(*asked) == id) else {
      return Some(message);
    };
    let (_, method) = self.open.swap_remove(index);
    self.answers.insert(method, client::result(message, method));
    None
  }

  pub const fn is_done(&self) -> bool {
    self.open.is_empty()
  }

  fn take<T: DeserializeOwned>(&mut self, method: &str) -> Result<T, String> {
    let answer = self.answers.remove(method).ok_or_else(late)?;
    let read = answer
      .and_then(|value| Ok(serde_json::from_value(value)?))
      .map_err(|error| error.to_string());
    match &read {
      Ok(_) => self.has_read = true,
      Err(reason) => {
        self.failure.get_or_insert_with(|| reason.clone());
      }
    }
    read
  }
}

#[derive(Deserialize)]
struct System {
  #[serde(default)]
  cores: usize,
  #[serde(default)]
  model: String,
  physmem: u64,
  #[serde(default)]
  system_manufacturer: Option<String>,
  #[serde(default)]
  system_product: Option<String>,
  version: String,
}

fn late() -> String {
  "TrueNAS did not answer in time".into()
}

fn list<T>(items: Result<Vec<T>, String>) -> Part<Vec<T>> {
  match items {
    Ok(items) if items.is_empty() => Part::Missing,
    Ok(items) => Part::Read(items),
    Err(reason) => Part::Failed(reason),
  }
}

fn sorted(items: impl Iterator<Item = mako_model::Container>) -> Vec<mako_model::Container> {
  let mut items: Vec<_> = items.collect();
  items.sort_by(|left, right| left.name().cmp(right.name()));
  items
}

#[cfg(test)]
mod tests {
  use mako_model::{Port, Protocol, Reach, SourceType, Target};
  use tokio::{sync::mpsc, time::timeout};
  use zeroize::Zeroizing;

  use super::{
    super::stand_in::{Answer, KEY, OLDER, OWNER, StandIn},
    *,
  };
  use crate::{Event, Looks, MOST_EVENTS, clock::LONG};

  /// Fills in the answers as the documents of the API show them.
  fn answer(nas: &StandIn) {
    nas.on("system.info", |_| {
      Answer::Result(
        json!({"loadavg":[1.5,1.0,0.5],"uptime_seconds":120.5,"physmem":33_554_432_000_u64,
        "version":"TrueNAS-25.10.0","model":"Intel(R) Xeon(R) E-2314 CPU @ 2.80GHz","cores":4,
        "system_manufacturer":"iXsystems","system_product":"MINI-R","system_serial":"SERIAL-1"}),
      )
    });
    nas.on("disk.query", |_| {
      Answer::Result(json!([
        {"name":"sdb","model":"WDC WD80EFZX","size":8_001_563_222_016_u64,"serial":"SERIAL-2","lunid":"SERIAL-3"},
        {"name":"sda","model":null,"size":null,"serial":"SERIAL-4"}
      ]))
    });
    nas.on("interface.ip_in_use", |_| {
      Answer::Result(json!([
        {"type":"INET6","address":"fe80::5054:ff:fe16:4aac","netmask":64},
        {"type":"INET","address":"192.0.2.20","netmask":24,"broadcast":"192.0.2.255"}
      ]))
    });
    nas.on("app.query", |_| {
      let ports = json!([
        {"container_port":2283,"protocol":"tcp","host_ports":[
          {"host_port":30041,"host_ip":"0.0.0.0"},{"host_port":30041,"host_ip":"::"}]},
        {"container_port":53,"protocol":"udp","host_ports":[{"host_port":53,"host_ip":"192.0.2.20"}]},
        {"container_port":9000,"protocol":"tcp","host_ports":[]}
      ]);
      Answer::Result(json!([
        {"name":"photos","state":"RUNNING","version":"1.0.1","metadata":{"app_version":"0.9.0"},
          "active_workloads":{"containers":1,"used_ports":ports,"images":["photos:0.9"]}},
        {"name":"files","state":"STOPPED","version":"3.1.5","metadata":{},
          "active_workloads":{"containers":0,"used_ports":[]}}
      ]))
    });
  }

  /// Runs a source until it looked.
  async fn look(nas: &StandIn) -> Result<Inventory, String> {
    look_until(nas, None, usize::MAX).await.0
  }

  /// Runs a source until it looked, or until it sent so many snapshots and did all that was due. It counts them.
  async fn look_until(nas: &StandIn, looked: Option<i64>, most: usize) -> (Result<Inventory, String>, usize) {
    let host = Target::new("nas", &nas.address, SourceType::TrueNas).with_key_owner(Some(OWNER.into()));
    let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
    let source = crate::Source::new(host)
      .with_looks(Looks::after(looked))
      .with_token(Some(Zeroizing::new(KEY.into())));
    let task = tokio::spawn(source.run(sender));
    let mut snapshots = 0;
    let result = loop {
      if snapshots == most {
        nas.settle().await;
        break Err("no look".into());
      }
      match timeout(LONG, receiver.recv()).await {
        Ok(Some(Event::Look(result))) => break result.map(|look| look.inventory().clone()),
        Ok(Some(Event::Snapshot(_))) => snapshots += 1,
        Ok(Some(_)) => {}
        Ok(None) | Err(_) => break Err("no look".into()),
      }
    };
    task.abort();
    (result, snapshots)
  }

  mod look {
    use super::*;

    mod finish {
      use pretty_assertions::assert_eq;

      use super::*;

      fn look(answers: HashMap<&'static str, Result<Value, Error>>) -> Look {
        Look {
          answers,
          ends: Instant::now(),
          failure: None,
          has_containers: false,
          has_read: false,
          open: Vec::new(),
        }
      }

      #[test]
      fn it_fails_when_mako_can_read_no_answer() {
        let refused = || {
          Err(Error::Rpc {
            code: -32001,
            method: "app.query".into(),
          })
        };
        let all = ["app.query", "disk.query", "interface.ip_in_use", "system.info"];
        let nulls = || HashMap::from(all.map(|method| (method, Ok(Value::Null))));
        let reason = look(nulls()).finish().unwrap_err();
        assert!(reason.starts_with("unexpected reply"), "{reason}");
        let mut mixed = nulls();
        mixed.insert("app.query", refused());
        mixed.remove("system.info");
        assert!(look(mixed).finish().is_err());
        let refusal = look(HashMap::from([("app.query", refused())])).finish().unwrap_err();
        assert!(refusal.contains("app.query failed"), "{refusal}");

        let mut empty = nulls();
        empty.insert("app.query", Ok(json!([])));
        assert_eq!(look(empty).finish().unwrap().apps(), &Part::Missing);
      }

      #[test]
      fn it_marks_a_late_answer_and_fails_with_none() {
        let system = json!({"physmem":1,"version":"27.0"});
        let inventory = look(HashMap::from([("system.info", Ok(system))])).finish().unwrap();
        assert_eq!(inventory.apps(), &Part::Failed(late()));
        assert_eq!(inventory.facts().system(), &Part::Read("TrueNAS 27.0".into()));
        assert_eq!(look(HashMap::new()).finish(), Err(late()));
      }
    }
  }

  mod source {
    use super::*;

    mod run {
      use pretty_assertions::assert_eq;

      use super::*;

      #[tokio::test]
      async fn it_does_not_look_again_within_the_hour() {
        let nas = StandIn::start(OLDER).await;
        let (result, _) = look_until(&nas, Some(mako_model::now()), 1).await;
        assert_eq!(result, Err("no look".into()));
        assert_eq!(nas.calls("disk.query"), 0);
      }

      #[tokio::test]
      async fn it_keeps_the_live_stats_coming_while_an_answer_is_late() {
        let nas = StandIn::start(OLDER).await;
        answer(&nas);
        nas.on("disk.query", |_| Answer::Silence);
        let (result, snapshots) = look_until(&nas, None, 2).await;
        assert_eq!(result, Err("no look".into()));
        assert_eq!(snapshots, 2);
        // A second connection would bring a snapshot too.
        assert_eq!(nas.calls("auth.login_with_api_key"), 1);
      }

      #[tokio::test]
      async fn it_marks_what_the_key_may_not_read() {
        let nas = StandIn::start(NEWEST).await;
        answer(&nas);
        for method in ["container.query", "disk.query"] {
          nas.on(method, |_| Answer::Error(json!({"code":-32001})));
        }
        let inventory = look(&nas).await.unwrap();
        let reason = "disk.query failed (RPC -32001); check the roles of this API key";
        assert_eq!(inventory.facts().disks(), &Part::Failed(reason.into()));
        assert!(matches!(inventory.containers()[0].items(), Part::Failed(_)));
        assert!(inventory.apps().read().is_some());
      }

      #[tokio::test]
      async fn it_reads_25_10_with_no_serial_number() {
        let nas = StandIn::start(OLDER).await;
        answer(&nas);
        let inventory = look(&nas).await.unwrap();
        assert_eq!(
          inventory.facts(),
          &Facts::default()
            .with_addresses(Part::Read(vec!["192.0.2.20".into()]))
            .with_computer(Part::Read("iXsystems MINI-R".into()))
            .with_cpu(Part::Read("Intel Xeon E-2314, 4 threads".into()))
            .with_disks(Part::Read(vec![
              Disk::new("WDC WD80EFZX", Some(8_001_563_222_016)),
              Disk::new("sda", None),
            ]))
            .with_memory(Part::Read(33_554_432_000))
            .with_system(Part::Read("TrueNAS 25.10.0".into()))
        );
        let app = |name: &str, version: &str| {
          let app = mako_model::Container::default();
          app.with_name(name.into()).with_version(Some(version.into()))
        };
        let photos = app("photos", "0.9.0")
          .with_is_running(true)
          .with_ports(vec![
            Port::new(53, Protocol::Udp, Reach::Addresses(vec!["192.0.2.20".into()])),
            Port::new(30041, Protocol::Tcp, Reach::Any),
          ])
          .with_revision(Some("1.0.1".into()));
        assert_eq!(inventory.apps(), &Part::Read(vec![app("files", "3.1.5"), photos]));
        assert_eq!(
          (inventory.ports(), inventory.facts().kernel()),
          (&Part::NotOffered, &Part::NotOffered)
        );
        assert!(inventory.software().is_empty() && inventory.containers().is_empty());
        assert!(!format!("{inventory:?}").contains("SERIAL"));
        assert_eq!(nas.calls("container.query"), 0);
      }

      #[tokio::test]
      async fn it_reads_the_containers_of_27() {
        let nas = StandIn::start(NEWEST).await;
        answer(&nas);
        let inventory = look(&nas).await.unwrap();
        let containers = inventory.containers()[0].items().read().unwrap();
        assert_eq!(
          (containers[0].name().as_str(), containers[0].is_running()),
          ("dev-shell", true)
        );
        assert_eq!(containers[0].description().as_deref(), Some("Debian 13"));
        assert_eq!((containers[1].image_name(), containers[1].description()), (None, &None));
      }
    }
  }
}
