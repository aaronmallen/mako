mod client;
mod history;
mod model;

use std::{collections::HashMap, time::Duration};

use client::{Client, NEWEST};
use mako_config::Host;
use mako_model::{CacheType, Interface, Memory, Reading, Snapshot, Tasks, Volume};
use model::{AppStats, Application, Container, ContainerStats, Metrics, SystemInfo};
use serde_json::{Value, json};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep_until};

use crate::{Error, Event, source::Reporter};

#[derive(Default)]
struct State {
  applications: Vec<Application>,
  container_stats: HashMap<String, ContainerStats>,
  /// Absent on a version that has none, or for a key that may not list them.
  containers: Option<Vec<Container>>,
  info: Option<SystemInfo>,
  stats: Vec<AppStats>,
}

impl State {
  fn snapshot(&self, metrics: &Metrics) -> Snapshot {
    let total = metrics.memory.physical_memory_total;
    let arc = metrics.memory.arc_size;
    let used = total
      .saturating_sub(metrics.memory.physical_memory_available)
      .saturating_sub(arc);
    let cores: Vec<_> = (0..)
      .map_while(|index| metrics.cpu.get(&format!("cpu{index}")))
      .collect();
    let temperature = metrics
      .cpu
      .get("cpu")
      .and_then(|cpu| cpu.temp)
      .or_else(|| cores.iter().filter_map(|core| core.temp).max_by(f64::total_cmp));
    Snapshot::default()
      .with_at(mako_model::now())
      .with_containers(self.containers.as_ref().map(|containers| {
        containers
          .iter()
          .map(|container| container.app(self.container_stats.get(&container.id.to_string()), cores.len()))
          .collect()
      }))
      .with_core_count(cores.len())
      .with_cores(cores.iter().map(|core| core.usage.clamp(0.0, 100.0)).collect())
      .with_cpu(metrics.cpu.get("cpu").map_or(0.0, |cpu| cpu.usage.clamp(0.0, 100.0)))
      .with_cpu_temperature(temperature)
      .with_disk_read(metrics.disks.as_ref().map(|disks| disks.read_bytes))
      .with_disk_write(metrics.disks.as_ref().map(|disks| disks.write_bytes))
      .with_interfaces(mako_collector::interfaces(
        metrics
          .interfaces
          .iter()
          .map(|(name, interface)| Interface::new(name, interface.received_bytes_rate, interface.sent_bytes_rate))
          .collect(),
      ))
      .with_load(self.info.as_ref().map(|info| info.loadavg))
      .with_memory(
        Memory::default()
          .with_arc_free(metrics.memory.arc_free_memory)
          .with_cache(CacheType::Arc)
          .with_cached(arc)
          .with_total(total)
          .with_used(used),
      )
      .with_tasks(Tasks::Apps(
        self
          .applications
          .iter()
          .map(|application| {
            let stats = self.stats.iter().find(|stats| stats.app_name == application.name);
            application.app(stats)
          })
          .collect(),
      ))
      .with_uptime(self.info.as_ref().map_or(0, |info| info.uptime_seconds as u64))
      .with_volumes(
        metrics
          .pools
          .iter()
          .filter_map(|(name, pool)| Some(Volume::new(name, pool.used? as u64, pool.total? as u64)))
          .collect(),
      )
  }
}

pub async fn run(
  host: &Host,
  token: Option<&String>,
  certificate: &mut Option<String>,
  reporter: &mut Reporter,
) -> Result<(), Error> {
  let token = token.ok_or(Error::MissingToken)?;
  let (mut client, version) = Client::connect(&host.url()?, certificate.clone()).await?;
  if client.call("auth.login_with_api_key", json!([token])).await? != Value::Bool(true) {
    return Err(Error::Refused);
  }
  if certificate.is_none()
    && let Some(presented) = client.certificate()
  {
    *certificate = Some(presented.clone());
    reporter.send(Event::Trusted(presented));
  }
  let read_only = client.call("privilege.become_readonly", json!([])).await.is_ok();
  let mut state = State {
    info: decode("system.info", client.call("system.info", json!([])).await),
    ..State::default()
  };
  reporter.send(Event::Connected(format!(
    "API {version}{}",
    if read_only { " · read-only login" } else { "" }
  )));
  match history::load(&mut client, reporter.latest()).await {
    Ok(readings) => reporter.send(Event::History(readings)),
    Err(error) => log::warn!("{}: no history: {error}", host.name()),
  }
  client
    .call("core.subscribe", json!(["reporting.realtime:{\"interval\":2}"]))
    .await?;
  if let Err(error) = client
    .call("core.subscribe", json!(["app.stats:{\"interval\":2}"]))
    .await
  {
    log::warn!("{}: no app stats: {error}", host.name());
  }
  let mut methods = vec!["system.info", "app.query"];
  if version == NEWEST {
    state.containers = decode("container.query", client.call("container.query", json!([])).await);
  }
  if state.containers.is_some() {
    methods.push("container.query");
    if let Err(error) = client
      .call("core.subscribe", json!(["container.metrics:{\"interval\":2}"]))
      .await
    {
      log::warn!("{}: no container stats: {error}", host.name());
    }
  }
  let mut refresh = interval(Duration::from_secs(10));
  refresh.set_missed_tick_behavior(MissedTickBehavior::Skip);
  let mut updated = Instant::now();
  let mut requests: Vec<(u64, &str)> = Vec::new();
  loop {
    tokio::select! {
      _ = refresh.tick() => {
        requests.clear();
        for &method in &methods {
          requests.push((client.request(method, json!([])).await?, method));
        }
      }
      message = client.next() => {
        let message = message?;
        if let Some(index) = requests.iter().position(|(id, _)| message["id"].as_u64() == Some(*id)) {
          let (_, method) = requests.swap_remove(index);
          let result = client::result(message, method);
          match method {
            "app.query" => state.applications = decode(method, result).unwrap_or(state.applications),
            "container.query" => state.containers = decode(method, result).or(state.containers),
            _ => state.info = decode(method, result).or(state.info),
          }
          continue;
        }
        let collection = message["params"]["collection"].as_str().unwrap_or_default();
        match message["method"].as_str() {
          Some("collection_update") if collection.starts_with("reporting.realtime") => {
            let metrics: Metrics = serde_json::from_value(message["params"]["fields"].clone())?;
            updated = Instant::now();
            reporter.send(Event::Snapshot(Box::new(state.snapshot(&metrics))));
          }
          Some("collection_update") if collection.starts_with("app.stats") => {
            if let Some(stats) = decode("app.stats", Ok(message["params"]["fields"].clone())) {
              state.stats = stats;
            }
          }
          Some("collection_update") if collection.starts_with("container.metrics") => {
            if let Some(stats) = decode("container.metrics", Ok(message["params"]["fields"].clone())) {
              state.container_stats = stats;
            }
          }
          Some("notify_unsubscribed") if collection.starts_with("reporting.realtime") => {
            return Err(Error::Protocol("TrueNAS ended the live stats; check the REPORTING_READ role".into()));
          }
          _ => {}
        }
      }
      () = sleep_until(updated + Duration::from_secs(20)) => {
        return Err(Error::Protocol("TrueNAS stopped sending live stats".into()));
      }
    }
  }
}

fn decode<T: serde::de::DeserializeOwned>(method: &str, result: Result<Value, Error>) -> Option<T> {
  result
    .and_then(|value| Ok(serde_json::from_value(value)?))
    .inspect_err(|error| log::warn!("{method}: {error}"))
    .ok()
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use futures_util::{SinkExt, StreamExt};
  use mako_config::SourceType;
  use mako_model::{AppState, DiskUse};
  use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
  use tokio::{net::TcpListener, sync::mpsc, time::timeout};
  use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{ErrorResponse, Request, Response},
    http::StatusCode,
  };
  use zeroize::Zeroizing;

  use super::*;
  use crate::Source;

  mod run {
    use pretty_assertions::assert_eq;

    use super::*;

    fn reply(method: &str) -> Value {
      match method {
        "app.query" => json!([
          {"name":"photos","state":"RUNNING","version":"1.0.1","latest_version":"1.0.2","upgrade_available":true,
           "image_updates_available":false,"metadata":{"app_version":"0.9.0"},"latest_app_version":"0.9.1"},
          {"name":"files","state":"RUNNING","version":"3.1.5","latest_version":null,"upgrade_available":false,
           "image_updates_available":false,"metadata":{},"action_required":true}
        ]),
        "container.query" => json!([
          {"id":15,"name":"dev-shell","description":"Debian 13","status":{"state":"RUNNING","pid":1}},
          {"id":16,"name":"sandbox","description":"","status":{"state":"SUSPENDED","pid":null}}
        ]),
        "auth.login_with_api_key" | "core.subscribe" => json!(true),
        "reporting.graphs" => json!([{"name":"interface","identifiers":["eno1","br-1"]}]),
        "reporting.get_data" => json!([
          {"name":"cpu","identifier":"cpu","legend":["time","cpu","cpu0"],"data":[[1000,25,50]]},
          {"name":"memory","identifier":"memory","legend":["time","available"],"data":[[1000,500]]},
          {"name":"arcsize","identifier":"arcsize","legend":["time","size"],"data":[[1000,250]]},
          {"name":"interface","identifier":"eno1","legend":["time","received","sent"],"data":[[1000,8,16]]}
        ]),
        "system.info" => json!({"loadavg":[1.5,1.0,0.5],"uptime_seconds":120.5,"physmem":1000}),
        _ => Value::Null,
      }
    }

    async fn serve(listener: TcpListener, connections: usize, version: &str) -> usize {
      let certificate = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
      #[expect(deprecated, reason = "the same provider as the client")]
      let provider = rustls::crypto::ring::default_provider();
      let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
          vec![certificate.cert.der().clone()],
          PrivatePkcs8KeyDer::from(certificate.signing_key.serialize_der()).into(),
        )
        .unwrap();
      let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
      let mut logins = 0;
      for _ in 0..connections {
        let (stream, _) = listener.accept().await.unwrap();
        let Ok(stream) = acceptor.accept(stream).await else {
          continue;
        };
        let path = format!("/api/{version}");
        let one_api = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
          if request.uri().path() == path {
            return Ok(response);
          }
          let mut refusal = ErrorResponse::new(None);
          *refusal.status_mut() = StatusCode::NOT_FOUND;
          Err(refusal)
        };
        let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, one_api).await else {
          continue;
        };
        while let Some(Ok(Message::Text(text))) = socket.next().await {
          let request: Value = serde_json::from_str(&text).unwrap();
          let method = request["method"].as_str().unwrap();
          logins += usize::from(method == "auth.login_with_api_key");
          let answer = if method == "privilege.become_readonly" {
            json!({"id":request["id"],"error":{"code":-32601,"message":"unknown"}})
          } else {
            json!({"id":request["id"],"result":reply(method)})
          };
          if socket.send(Message::text(answer.to_string())).await.is_err() {
            break;
          }
          if method == "app.query" {
            let fields = json!({
              "cpu":{"cpu":{"usage":30},"cpu0":{"usage":20,"temp":40},"cpu1":{"usage":40,"temp":45}},
              "disks":{"busy":1,"read_bytes":10,"read_ops":1,"write_bytes":20,"write_ops":1},
              "interfaces":{"eno1":{"link_state":"LINK_STATE_UP","received_bytes_rate":7,"sent_bytes_rate":3},
                "br-1":{"link_state":"LINK_STATE_UP","received_bytes_rate":7,"sent_bytes_rate":3}},
              "memory":{"arc_free_memory":125,"arc_size":250,"physical_memory_available":500,"physical_memory_total":1000},
              "pools":{"tank":{"available":60,"total":100,"used":40},"empty":{}}
            });
            for (collection, fields) in [
              (
                "app.stats",
                json!([{"app_name":"photos","cpu_usage":2.5,"memory":64,"blkio":{"read":9,"write":4},
                "networks":[{"rx_bytes":100,"tx_bytes":20},{"rx_bytes":50,"tx_bytes":30}]}]),
              ),
              (
                "container.metrics",
                json!({"15":{"cpu":{"cpu_user_percentage":30.0,"cpu_system_percentage":10.0},
                "mem_usage":{"mem_usage_ram_mib":2.0},"io":{"io_read_kib_s":1.0,"io_write_kib_s":-2.0}}}),
              ),
              ("reporting.realtime", fields),
            ] {
              let update = json!({"method":"collection_update","params":{"collection":collection,"fields":fields}});
              let _ = socket.send(Message::text(update.to_string())).await;
            }
          }
        }
      }
      logins
    }

    async fn collect(address: String, certificate: Option<String>) -> Vec<Event> {
      let host = Host::new("nas", &address, SourceType::TrueNas).unwrap();
      let (sender, mut receiver) = mpsc::unbounded_channel();
      let task = tokio::spawn(
        Source::new(host)
          .with_certificate(certificate)
          .with_token(Some(Zeroizing::new("key".into())))
          .run(sender),
      );
      let mut events = Vec::new();
      while let Some(event) = timeout(Duration::from_secs(10), receiver.recv()).await.unwrap() {
        let last = matches!(
          event,
          Event::Snapshot(_) | Event::CertificateChanged { .. } | Event::Disconnected { .. }
        );
        events.push(event);
        if last {
          break;
        }
      }
      task.abort();
      events
    }

    #[tokio::test]
    async fn it_falls_back_to_the_older_api_and_reports_the_host() {
      let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
      let address = listener.local_addr().unwrap().to_string();
      let server = tokio::spawn(serve(listener, 2, "v25.10.0"));
      let events = collect(address, None).await;
      let [
        Event::Trusted(certificate),
        Event::Connected(detail),
        Event::History(history),
        Event::Snapshot(snapshot),
      ] = &events[..]
      else {
        panic!("{events:?}");
      };
      assert_eq!(certificate.len(), 64);
      assert_eq!(detail, "API v25.10.0");
      assert_eq!(history[0].cpu(), Some(25.0));
      assert_eq!(history[0].memory(), Some(25.0));
      assert_eq!(history[0].download(), Some(1000.0));
      assert_eq!(snapshot.cores(), &[20.0, 40.0]);
      assert_eq!(snapshot.cpu_temperature(), Some(45.0));
      assert_eq!(snapshot.memory().used(), 250);
      assert_eq!(snapshot.memory().free(), 500);
      assert_eq!(snapshot.memory().arc_free(), Some(125));
      assert!(snapshot.containers().is_none());
      assert_eq!(snapshot.interfaces().len(), 1);
      assert_eq!(snapshot.volumes(), &[Volume::new("tank", 40, 100)]);
      assert_eq!(snapshot.load(), Some([1.5, 1.0, 0.5]));
      let Tasks::Apps(apps) = snapshot.tasks() else {
        panic!("TrueNAS lists apps");
      };
      assert_eq!(apps[0].cpu(), 2.5);
      assert_eq!(apps[0].disk(), Some(DiskUse::Total(9.0, 4.0)));
      assert_eq!(apps[0].network(), Some((150.0, 50.0)));
      assert_eq!(apps[0].version(), "0.9.0");
      assert_eq!(apps[0].update().as_deref(), Some("0.9.1"));
      assert!(apps[1].action_required());
      assert_eq!(server.await.unwrap(), 1);
    }

    #[tokio::test]
    async fn it_lists_containers_on_the_newest_api() {
      let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
      let address = listener.local_addr().unwrap().to_string();
      tokio::spawn(serve(listener, 1, NEWEST));
      let events = collect(address, None).await;
      let Some(Event::Snapshot(snapshot)) = events.last() else {
        panic!("{events:?}");
      };
      let containers = snapshot.containers().as_ref().unwrap();
      assert_eq!((containers[0].cpu(), containers[0].memory()), (20.0, 2 * 1024 * 1024));
      assert_eq!(containers[0].disk(), Some(DiskUse::Rate(1024.0, 2048.0)));
      assert_eq!(containers[0].version(), "Debian 13");
      assert_eq!(containers[1].state(), AppState::Suspended);
    }

    #[tokio::test]
    async fn it_sends_no_token_when_the_certificate_changed() {
      let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
      let address = listener.local_addr().unwrap().to_string();
      let server = tokio::spawn(serve(listener, 1, "v25.10.0"));
      let events = collect(address, Some("0".repeat(64))).await;
      let [
        Event::CertificateChanged {
          known,
          presented,
        },
      ] = &events[..]
      else {
        panic!("{events:?}");
      };
      assert_eq!((known.as_str(), presented.len()), ("0".repeat(64).as_str(), 64));
      assert_eq!(server.await.unwrap(), 0);
    }
  }
}
