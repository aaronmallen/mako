mod client;
mod history;
mod look;
mod model;
pub mod new_key;
mod scram;
pub mod sign_in;

use std::{collections::HashMap, time::Duration};

use client::{Client, NEWEST};
use look::Look;
use mako_model::{CacheType, Interface, Inventory, Latency, Memory, Reading, Snapshot, Target, Tasks, Volume};
use model::{AppStats, Application, Container, ContainerStats, Cpu, Metrics, SystemInfo};
use serde_json::{Value, json};
use tokio::{
  sync::mpsc,
  time::{Instant, MissedTickBehavior, interval, sleep_until},
};

use crate::{Error, Event, ping::Ping, source::Reporter, tls::Trust};

/// How long Mako waits for the answer to a request that it repeats, before it asks again.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Default)]
struct State {
  /// Absent until the first answer that Mako can read.
  applications: Option<Vec<Application>>,
  can_need_action: bool,
  container_stats: HashMap<String, ContainerStats>,
  /// Absent on a version that has none, or for a key that may not list them.
  containers: Option<Vec<Container>>,
  info: Option<SystemInfo>,
  /// By the name of the app.
  stats: HashMap<String, AppStats>,
}

impl State {
  /// Takes the answer to one of the requests that Mako repeats. What it knew stays when that holds nothing to read.
  fn learn(&mut self, reporter: &Reporter, method: &str, result: Result<Value, Error>) {
    match method {
      "app.query" => self.applications = decode(reporter, method, result).or(self.applications.take()),
      "container.query" => self.containers = decode(reporter, method, result).or(self.containers.take()),
      _ => self.info = decode(reporter, method, result).or(self.info.take()),
    }
  }

  fn snapshot(&self, metrics: &Metrics) -> Snapshot {
    let total = metrics.memory.physical_memory_total;
    let arc = metrics.memory.arc_size;
    let used = total
      .saturating_sub(metrics.memory.physical_memory_available)
      .saturating_sub(arc);
    let cores: Vec<_> = (0..)
      .map_while(|index| metrics.cpu.get(&format!("cpu{index}")))
      .collect();
    let snapshot = Snapshot::default().with_temperatures(
      metrics.cpu.get("cpu").and_then(Cpu::temperature),
      cores.iter().map(|core| core.temperature()).collect(),
    );
    // An AMD CPU has no sensor for each core. TrueNAS gives each one the temperature of the whole CPU or of its part.
    let model = self.info.as_ref().and_then(|info| info.model.as_deref());
    let snapshot = if model.is_some_and(|model| model.contains("AMD")) {
      snapshot.with_core_temperatures(Vec::new())
    } else {
      snapshot
    };
    snapshot
      .with_apps_known(self.applications.is_some())
      .with_at(mako_model::now())
      .with_can_need_action(self.can_need_action)
      .with_containers(self.containers.as_ref().map(|containers| {
        containers
          .iter()
          .map(|container| container.app(self.container_stats.get(&container.id.to_string()), cores.len()))
          .collect()
      }))
      .with_core_count(cores.len())
      .with_cores(cores.iter().map(|core| core.usage.clamp(0.0, 100.0)).collect())
      .with_cpu(metrics.cpu.get("cpu").map_or(0.0, |cpu| cpu.usage.clamp(0.0, 100.0)))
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
          .flatten()
          .map(|application| application.app(self.stats.get(&application.name)))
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
  host: &mut Target,
  token: Option<&String>,
  certificate: &mut Option<String>,
  ping_failures: &mut u8,
  reporter: &mut Reporter,
) -> Result<(), Error> {
  let token = token.ok_or(Error::MissingKey)?;
  let url = host.url()?;
  // Anyone on the way can read a key that goes over http, so only the login that sends none may use it.
  let is_plain = url.scheme() == "http";
  let owner = host.key_owner().clone().filter(|owner| !owner.is_empty());
  if is_plain && (owner.is_none() || reporter.is_watcher()) {
    return Err(Error::PlainHttp);
  }
  if reporter.is_watcher() {
    if owner.is_none() {
      return Err(Error::MissingKeyOwner);
    }
    if certificate.is_none() {
      return Err(Error::MissingCertificate);
    }
  }
  let mut client = Client::connect(&url, Trust::Remembered(certificate.clone())).await?;
  let version = client.version();
  let owner = owner.filter(|_| version == NEWEST);
  if is_plain && owner.is_none() {
    return Err(Error::PlainHttp);
  }
  // Remembered before the login, so that no other certificate can get the key after this.
  if !reporter.is_watcher()
    && let Some(presented) = client.certificate()
    && certificate.as_ref() != Some(&presented)
  {
    *certificate = Some(presented.clone());
    reporter.send(Event::Trusted(presented)).await;
  }
  if let Some(owner) = &owner {
    scram::login(&mut client, owner, token).await?;
  } else if version == NEWEST {
    ask_once(&mut client, host, token, reporter).await?;
  } else if client.call("auth.login_with_api_key", [token]).await? != Value::Bool(true) {
    return Err(Error::RefusedKey);
  }
  if *ping_failures < 2 {
    client.ping = Some(Ping::new(Instant::now()));
  }
  let result = stream(&mut client, host, owner.is_none(), reporter).await;
  if let Some(ping) = client.ping {
    *ping_failures = if ping.first_pending() { *ping_failures + 1 } else { 0 };
  }
  result
}

/// Sends the key to TrueNAS 27 the old way, for the one login that can tell who owns it. The empty owner is saved first,
/// so that no failure after this makes Mako send the key again.
async fn ask_once(client: &mut Client, host: &mut Target, token: &str, reporter: &mut Reporter) -> Result<(), Error> {
  if host.key_owner().is_some() {
    return Err(Error::MissingKeyOwner);
  }
  let (saved, mut is_saved) = mpsc::unbounded_channel();
  reporter.send(Event::AskingKeyOwner(saved)).await;
  is_saved.recv().await.ok_or(Error::NotSaved)?;
  *host = host.clone().with_key_owner(Some(String::new()));
  if client.call("auth.login_with_api_key", [token]).await? != Value::Bool(true) {
    return Err(Error::RefusedKey);
  }
  Ok(())
}

/// Asks TrueNAS to let this login change nothing. Only `null` means that it agreed.
async fn become_read_only(client: &mut Client, host: &Target, reporter: &Reporter) -> bool {
  match client.call("privilege.become_readonly", json!([])).await {
    Ok(Value::Null) => true,
    Ok(_) => {
      log::warn!("{}: TrueNAS did not agree to a read-only login", host.name());
      false
    }
    Err(error) => {
      log::warn!("{}: no read-only login: {}", host.name(), reporter.explain(&error));
      false
    }
  }
}

/// Finds the stats of each app by its name. The first ones count when a name comes twice.
fn by_app(stats: Vec<AppStats>) -> HashMap<String, AppStats> {
  let last_first = stats.into_iter().rev();
  last_first.map(|stats| (stats.app_name.clone(), stats)).collect()
}

fn decode<T: serde::de::DeserializeOwned>(
  reporter: &Reporter,
  method: &str,
  result: Result<Value, Error>,
) -> Option<T> {
  result
    .and_then(|value| Ok(serde_json::from_value(value)?))
    .inspect_err(|error| log::warn!("{method}: {}", reporter.explain(error)))
    .ok()
}

/// Takes the news out of an update, or null when there is none.
fn fields(mut message: Value) -> Value {
  let fields = message.get_mut("params").and_then(|params| params.get_mut("fields"));
  fields.map(Value::take).unwrap_or_default()
}

/// Whether TrueNAS does not know a method or does not let this key use it, so that asking again is no use. It sends
/// -32000 when it has too much to do, which passes.
const fn is_refusal(error: &Error) -> bool {
  matches!(error, Error::Rpc { code, .. } if *code != -32000)
}

/// Asks whose key this login used, and answers only when Mako did not know. The login of TrueNAS 27 that sends no key
/// needs that name.
async fn key_owner(client: &mut Client, host: &Target) -> Option<String> {
  let me = match client.call("auth.me", json!([])).await {
    Ok(me) => me,
    Err(error) => {
      log::warn!("{}: cannot ask who owns the key: {error}", host.name());
      return None;
    }
  };
  let owner = owner_name(&me);
  if owner.is_none() {
    log::warn!("{}: TrueNAS gave no usable name for the owner of the key", host.name());
  }
  owner.filter(|owner| host.key_owner().as_ref() != Some(owner))
}

/// The name of the account in an answer of `auth.me`.
fn owner_name(me: &Value) -> Option<String> {
  me["pw_name"]
    .as_str()
    .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
    .map(ToOwned::to_owned)
}

async fn stream(
  client: &mut Client,
  host: &mut Target,
  needs_owner: bool,
  reporter: &mut Reporter,
) -> Result<(), Error> {
  let version = client.version();
  let read_only = become_read_only(client, host, reporter).await;
  let mut state = State {
    can_need_action: version == NEWEST,
    info: decode(reporter, "system.info", client.call("system.info", json!([])).await),
    ..State::default()
  };
  reporter
    .send(Event::Connected(format!(
      "API {version}{}",
      if read_only { " · read-only login" } else { "" }
    )))
    .await;
  if needs_owner
    && !reporter.is_watcher()
    && let Some(owner) = key_owner(client, host).await
  {
    *host = host.clone().with_key_owner(Some(owner.clone()));
    reporter.send(Event::KeyOwner(owner)).await;
  }
  if !reporter.is_watcher() {
    let memory = state.info.as_ref().and_then(|info| info.physmem);
    match history::load(client, reporter.latest(), memory).await {
      Ok(readings) => reporter.send(Event::History(readings)).await,
      Err(error) => log::warn!("{}: no history: {error}", host.name()),
    }
  }
  client
    .call("core.subscribe", json!(["reporting.realtime:{\"interval\":2}"]))
    .await?;
  // Each request that waits for an answer, with its method or the live stats that it asks for.
  let mut requests: Vec<(u64, &str, Instant)> = Vec::new();
  let mut methods = vec!["system.info", "app.query"];
  // No alert reads what an app uses, or any container. The live readings wait for none of these answers.
  if !reporter.is_watcher() {
    let params = json!(["app.stats:{\"interval\":2}"]);
    let id = client.request("core.subscribe", params).await?;
    requests.push((id, "app.stats", Instant::now()));
    if version == NEWEST {
      methods.insert(0, "container.query");
    }
  }
  let mut refresh = interval(Duration::from_secs(10));
  refresh.set_missed_tick_behavior(MissedTickBehavior::Skip);
  let mut updated = Instant::now();
  let mut look: Option<Look> = None;
  let mut has_stats = false;
  let mut asks_for_metrics = false;
  loop {
    // The first list can come late, and there is nothing to measure before it.
    if state.containers.is_some() && !asks_for_metrics {
      asks_for_metrics = true;
      let params = json!(["container.metrics:{\"interval\":2}"]);
      let id = client.request("core.subscribe", params).await?;
      requests.push((id, "container.metrics", Instant::now()));
    }
    if look.as_ref().is_some_and(Look::is_done)
      && let Some(look) = look.take()
    {
      reporter.look(look.finish().map(Inventory::with_clean_names)).await;
    }
    let looks = reporter.looks();
    tokio::select! {
      () = looks.due(), if has_stats && look.is_none() => look = Some(Look::start(client).await?),
      () = async { if let Some(look) = &look { look.end().await } }, if look.is_some() => {
        let result = look.take().map_or_else(|| Err(String::new()), Look::finish);
        reporter.look(result.map(Inventory::with_clean_names)).await;
      }
      now = refresh.tick() => {
        requests.retain(|(_, _, asked)| now - *asked < PATIENCE);
        for &method in &methods {
          if requests.iter().all(|(_, waiting, _)| *waiting != method) {
            requests.push((client.request(method, json!([])).await?, method, now));
          }
        }
      }
      message = client.next() => {
        let message = message?;
        let message = match &mut look {
          Some(look) => match look.hear(message) {
            Some(message) => message,
            None => continue,
          },
          None => message,
        };
        if let Some(index) = requests.iter().position(|(id, ..)| message["id"].as_u64() == Some(*id)) {
          let (_, method, _) = requests.swap_remove(index);
          let answer = client::result(message, method);
          if let "app.stats" | "container.metrics" = method {
            if let Err(error) = answer {
              log::warn!("{}: no {method}: {}", host.name(), reporter.explain(&error));
            }
            continue;
          }
          if method == "container.query" && state.containers.is_none() && answer.as_ref().is_err_and(is_refusal) {
            methods.retain(|other| *other != method);
          }
          state.learn(reporter, method, answer);
          continue;
        }
        let collection = message["params"]["collection"].as_str().unwrap_or_default();
        match message["method"].as_str() {
          Some("collection_update") if collection.starts_with("reporting.realtime") => {
            let metrics: Metrics = serde_json::from_value(fields(message))?;
            has_stats = true;
            let now = Instant::now();
            let latency = client.ping.as_ref().map_or(Latency::NoAnswer, |ping| ping.latency(now));
            let snapshot = state.snapshot(&metrics).with_latency(latency).with_clean_names();
            reporter.send(Event::Snapshot(Box::new(snapshot))).await;
            // Counts from here, since a slow listener is no fault of the host.
            updated = Instant::now();
          }
          Some("collection_update") if collection.starts_with("app.stats") => {
            if let Some(stats) = decode(reporter, "app.stats", Ok(fields(message))) {
              state.stats = by_app(stats);
            }
          }
          Some("collection_update") if collection.starts_with("container.metrics") => {
            if let Some(stats) = decode(reporter, "container.metrics", Ok(fields(message))) {
              state.container_stats = stats;
            }
          }
          Some("notify_unsubscribed") if collection.starts_with("app.stats") => {
            log::warn!("{}: TrueNAS ended the app stats", host.name());
            state.stats.clear();
          }
          Some("notify_unsubscribed") if collection.starts_with("container.metrics") => {
            log::warn!("{}: TrueNAS ended the container stats", host.name());
            state.container_stats.clear();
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

#[cfg(any(test, feature = "stand-in"))]
pub mod stand_in;

#[cfg(test)]
mod tests {
  use mako_model::{AppState, DiskUse, SourceType};
  use tokio::time::timeout;
  use tokio_tungstenite::tungstenite::http::StatusCode;
  use zeroize::Zeroizing;

  use super::{
    stand_in::{Answer, Authority, Certificate, KEY, Nonces, OLDER, OWNER, OnPing, Script, StandIn},
    *,
  };
  use crate::{
    MOST_EVENTS, Source,
    clock::{self, LONG},
  };

  mod fields {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_null_when_there_are_none() {
      assert_eq!(fields(json!({"params":{"fields":[1]}})), json!([1]));
      for message in [json!({"params":{}}), json!({"params":[1]}), json!({}), json!(5)] {
        assert_eq!(fields(message), Value::Null);
      }
    }
  }

  mod run {
    use pretty_assertions::assert_eq;

    use super::*;

    /// How long Mako waits after a ping before it sends the next one.
    const PING: Duration = Duration::from_secs(2);

    /// A server whose clock advances only when the test says so. The test starts with a paused clock.
    struct Link {
      _clock: clock::Stopped,
      events: mpsc::Receiver<Event>,
      nas: StandIn,
      task: tokio::task::JoinHandle<()>,
    }

    impl Link {
      async fn start(version: &'static str) -> Self {
        let stopped = clock::stop();
        let nas = StandIn::start(version).await;
        let host = Target::new("nas", &nas.address, SourceType::TrueNas).with_key_owner(Some(OWNER.into()));
        let source = Source::new(host).with_token(Some(Zeroizing::new(KEY.into())));
        let (sender, mut events) = mpsc::channel(MOST_EVENTS);
        let task = tokio::spawn(source.run(sender));
        let first = loop {
          if let Event::Snapshot(snapshot) = events.recv().await.unwrap() {
            break snapshot.latency();
          }
        };
        // The clock stood still, so Mako has sent no ping.
        assert_eq!(first, Latency::Pending);
        Self {
          _clock: stopped,
          events,
          nas,
          task,
        }
      }

      async fn event(&mut self) -> Event {
        timeout(LONG, self.events.recv()).await.unwrap().unwrap()
      }

      /// Waits until Mako lost the server for this reason and means to try again.
      async fn lose(&mut self, why: &str) {
        let event = self.event().await;
        assert!(
          matches!(&event, Event::Disconnected { reason, stop: None, .. } if reason.contains(why)),
          "{event:?}"
        );
      }

      /// The latency in the next snapshot. The server sends one after each ping that it does not answer as usual.
      async fn sample(&mut self) -> Latency {
        loop {
          if let Event::Snapshot(snapshot) = self.event().await {
            return snapshot.latency();
          }
        }
      }
    }

    impl Drop for Link {
      fn drop(&mut self) {
        self.task.abort();
      }
    }

    fn assert_no_key(nas: &StandIn, events: &[Event]) {
      let all = format!("{:?} {events:?}", nas.script().received);
      assert!(!all.contains(KEY.split_once('-').unwrap().1), "{all}");
      assert_eq!(nas.calls("auth.login_with_api_key"), 0);
      assert!(!all.contains("API_KEY_PLAIN"));
    }

    async fn collect(address: &str, certificate: Option<String>) -> Vec<Event> {
      let host = Target::new("nas", address, SourceType::TrueNas);
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let task = tokio::spawn(
        Source::new(host)
          .with_certificate(certificate)
          .with_token(Some(Zeroizing::new("key".into())))
          .run(sender),
      );
      let mut events = Vec::new();
      while let Some(event) = timeout(LONG, receiver.recv()).await.unwrap() {
        if let Event::AskingKeyOwner(saved) = &event {
          saved.send(()).unwrap();
          continue;
        }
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

    /// Runs a source until a snapshot has apps. It returns how many there are, how often Mako asked and how many
    /// seconds went by.
    async fn collect_apps(nas: &StandIn) -> (usize, usize, u64) {
      let (count, seconds) = collect_until(nas, "app.query", |snapshot| snapshot.apps().map(<[_]>::len)).await;
      (count, nas.calls("app.query"), seconds)
    }

    /// Runs a source with a key that has an owner until it stops, or until a snapshot comes.
    async fn collect_owned(nas: &StandIn, scheme: &str, key: &str) -> Vec<Event> {
      let host = Target::new("nas", &format!("{scheme}://{}", nas.address), SourceType::TrueNas)
        .with_key_owner(Some(OWNER.into()));
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let source = Source::new(host).with_token(Some(Zeroizing::new(key.into())));
      let task = tokio::spawn(source.run(sender));
      let mut events = Vec::new();
      while let Some(event) = timeout(LONG, receiver.recv()).await.unwrap() {
        events.push(event);
        if matches!(events.last(), Some(Event::Snapshot(_))) {
          break;
        }
      }
      task.abort();
      events
    }

    /// Runs a source until `read` finds what it wants in a snapshot, with a clock that runs ahead once Mako called
    /// `method`. It returns that and how many seconds went by.
    async fn collect_until<T>(nas: &StandIn, method: &str, mut read: impl FnMut(&Snapshot) -> Option<T>) -> (T, u64) {
      let host = Target::new("nas", &nas.address, SourceType::TrueNas).with_key_owner(Some(OWNER.into()));
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let source = Source::new(host).with_token(Some(Zeroizing::new(KEY.into())));
      let stopped = clock::stop();
      let task = tokio::spawn(source.run(sender));
      let has_called = |script: &Script| script.received.iter().any(|(received, _)| received == method);
      nas.until(method, has_called).await;
      let start = Instant::now();
      let found = 'found: loop {
        assert!(start.elapsed() < Duration::from_secs(60), "nothing came");
        tokio::time::advance(Duration::from_millis(250)).await;
        nas.settle().await;
        while let Ok(event) = receiver.try_recv() {
          match event {
            Event::Snapshot(snapshot) => {
              if let Some(found) = read(&snapshot) {
                break 'found found;
              }
            }
            Event::Disconnected {
              reason, ..
            } => panic!("{reason}"),
            _ => {}
          }
        }
      };
      task.abort();
      let seconds = start.elapsed().as_secs();
      drop(stopped);
      (found, seconds)
    }

    /// Connects once, for as long as the server lets it, and says why that ended.
    async fn connect_once(nas: &StandIn, certificate: &mut Option<String>) -> Error {
      let mut host = Target::new("nas", &nas.address, SourceType::TrueNas);
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      tokio::spawn(async move {
        while let Some(event) = receiver.recv().await {
          if let Event::AskingKeyOwner(saved) = event {
            saved.send(()).unwrap();
          }
        }
      });
      let mut reporter = Reporter::new(sender, None);
      run(&mut host, Some(&"key".into()), certificate, &mut 0, &mut reporter)
        .await
        .unwrap_err()
    }

    fn hang_up(nas: &StandIn) {
      nas.on("auth.login_with_api_key", |_| Answer::HangUp);
    }

    #[tokio::test(start_paused = true)]
    async fn it_asks_again_for_containers_after_a_failure_that_passes() {
      for failure in [
        Answer::Silence,
        Answer::Result(Value::Null),
        Answer::Error(json!({"code":-32000})),
      ] {
        let nas = StandIn::start(NEWEST).await;
        let mut failure = Some(failure);
        nas.on("container.query", move |_| failure.take().unwrap_or(Answer::Usual));
        let mut lists = 0;
        let (count, _) = collect_until(&nas, "container.query", |snapshot| {
          let containers = snapshot.containers().as_ref()?;
          lists += 1;
          (lists == 2).then_some(containers.len())
        })
        .await;
        assert_eq!(count, 2);
        let script = nas.script();
        let calls = script.received.iter();
        let metrics = calls.filter(|(_, sent)| sent.to_string().contains("container.metrics"));
        assert_eq!(metrics.count(), 1);
      }
    }

    #[tokio::test(start_paused = true)]
    async fn it_asks_again_when_an_answer_never_comes() {
      let nas = StandIn::start(OLDER).await;
      let mut is_first = true;
      nas.on("app.query", move |_| {
        if std::mem::take(&mut is_first) {
          Answer::After(Duration::from_secs(3600), Value::Null)
        } else {
          Answer::Usual
        }
      });
      let (apps, asked, seconds) = collect_apps(&nas).await;
      assert_eq!((apps, asked), (2, 2));
      assert!((29..40).contains(&seconds), "{seconds}");
    }

    #[tokio::test(start_paused = true)]
    async fn it_asks_once_for_containers_that_it_may_not_list() {
      for code in [-32001, -32601] {
        let nas = StandIn::start(NEWEST).await;
        nas.on("container.query", move |_| Answer::Error(json!({"code":code})));
        let mut count = 0;
        collect_until(&nas, "container.query", |snapshot| {
          assert!(snapshot.containers().is_none());
          count += 1;
          (count == 3).then_some(())
        })
        .await;
        assert_eq!(nas.calls("container.query"), 1);
      }
    }

    #[tokio::test]
    async fn it_cleans_the_names_in_a_reading_and_in_a_look() {
      let nas = StandIn::start(OLDER).await;
      nas.on("app.query", |_| {
        let app = |name: &str| json!({"name":name,"state":"RUNNING","version":"1.0"});
        Answer::Result(json!([app("photos"), app("pho\u{202e}tos\n")]))
      });
      let host = Target::new("nas", &nas.address, SourceType::TrueNas).with_key_owner(Some(OWNER.into()));
      let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
      let source = Source::new(host)
        .with_looks(crate::Looks::after(None))
        .with_token(Some(Zeroizing::new(KEY.into())));
      let task = tokio::spawn(source.run(sender));
      let (mut live, mut looked) = (None, None);
      while live.is_none() || looked.is_none() {
        match timeout(LONG, receiver.recv()).await.unwrap().unwrap() {
          Event::Look(look) => {
            let look = look.unwrap();
            let apps = look.inventory().apps().read().unwrap().iter();
            looked = Some(apps.map(|app| app.name().clone()).collect::<Vec<_>>());
          }
          Event::Snapshot(snapshot) => {
            let names = |apps: &[mako_model::App]| apps.iter().map(|app| app.name().clone()).collect::<Vec<_>>();
            live = live.or_else(|| snapshot.apps().map(names));
          }
          _ => {}
        }
      }
      task.abort();
      for mut names in [live.unwrap(), looked.unwrap()] {
        names.sort();
        assert_eq!(names[0], "photos");
        assert!(names[1].starts_with("photos…"), "{names:?}");
      }
    }

    #[tokio::test(start_paused = true)]
    async fn it_drops_a_ping_behind_a_large_reply() {
      let mut link = Link::start(OLDER).await;
      link.nas.script().on_ping = OnPing::Large;
      tokio::time::advance(PING).await;
      assert_eq!(link.sample().await, Latency::Busy);
    }

    #[tokio::test(start_paused = true)]
    async fn it_drops_the_usage_of_apps_and_containers_when_their_stream_ends() {
      for ended in ["app.stats", "container.metrics"] {
        let nas = StandIn::start(NEWEST).await;
        let mut is_ended = false;
        let (apps, containers) = collect_until(&nas, "app.query", |snapshot| {
          let (apps, containers) = (snapshot.apps()?, snapshot.containers().as_ref()?);
          assert_eq!((apps.len(), containers.len()), (2, 2));
          let used = (apps[0].memory() > 0, containers[0].memory() > 0);
          if is_ended {
            return Some(used);
          }
          if used == (true, true) {
            is_ended = true;
            let mut script = nas.script();
            let update = script.updates.iter_mut().find(|(name, _)| *name == ended).unwrap();
            update.1 = Value::Null;
          }
          None
        })
        .await
        .0;
        assert_eq!((apps, containers), (ended != "app.stats", ended != "container.metrics"));
      }
    }

    #[tokio::test]
    async fn it_falls_back_to_the_older_api_and_reports_the_host() {
      let nas = StandIn::start(OLDER).await;
      let events = collect(&nas.address, None).await;
      let [
        Event::Trusted(certificate),
        Event::Connected(detail),
        Event::KeyOwner(owner),
        Event::History(history),
        Event::Snapshot(snapshot),
      ] = &events[..]
      else {
        panic!("{events:?}");
      };
      let shown = nas.script().certificate.as_ref().map(Certificate::fingerprint);
      assert_eq!(Some(certificate), shown.as_ref());
      assert_eq!(detail, "API v25.10.0");
      assert_eq!(owner, OWNER);
      assert_eq!(history[0].cpu(), Some(25.0));
      assert_eq!(history[0].memory(), Some(25.0));
      assert_eq!(history[0].download(), Some(1000.0));
      assert_eq!(snapshot.cores(), &[20.0, 40.0]);
      assert_eq!(snapshot.core_temperatures(), &[Some(40.0), Some(45.0)]);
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
      assert_eq!(nas.calls("auth.login_with_api_key"), 1);
    }

    #[tokio::test]
    async fn it_follows_a_nas_between_versions() {
      let nas = StandIn::start(OLDER).await;
      let events = collect_owned(&nas, "https", KEY).await;
      assert!(matches!(events.last(), Some(Event::Snapshot(_))), "{events:?}");
      assert_eq!(nas.calls("auth.login_with_api_key"), 1);
      nas.hang_up().await;
      nas.script().received.clear();
      nas.script().versions.insert(NEWEST, StatusCode::OK);
      let events = collect_owned(&nas, "https", KEY).await;
      assert!(matches!(events.last(), Some(Event::Snapshot(_))), "{events:?}");
      assert_no_key(&nas, &events);

      nas.hang_up().await;
      nas.script().versions.remove(NEWEST);
      nas.script().received.clear();
      nas.script().certificate = None;
      let events = collect_owned(&nas, "http", KEY).await;
      assert!(
        matches!(events.last(), Some(Event::Disconnected { reason, .. }) if reason.contains("use https://")),
        "{events:?}"
      );
      assert!(nas.script().received.is_empty());
    }

    #[tokio::test]
    async fn it_keeps_a_ping_answer_while_waiting_for_a_call() {
      let nas = StandIn::start(OLDER).await;
      nas.on("system.info", |_| {
        Answer::After(Duration::from_secs(3), json!({"uptime_seconds":123}))
      });
      let host = Target::new("nas", &nas.address, SourceType::TrueNas);
      let mut client = Client::connect(&host.url().unwrap(), Trust::Any).await.unwrap();
      client.call("auth.login_with_api_key", [KEY]).await.unwrap();
      client.ping = Some(Ping::new(Instant::now()));
      let answer = client.call("system.info", json!([])).await.unwrap();
      assert_eq!(answer["uptime_seconds"], 123);
      // On a busy computer Mako throws the time of an answer away, and says so.
      assert!(matches!(
        client.ping.unwrap().latency(Instant::now()),
        Latency::Busy | Latency::Milliseconds(_)
      ));
    }

    #[tokio::test(start_paused = true)]
    async fn it_keeps_stats_when_pings_go_unanswered() {
      let mut link = Link::start(OLDER).await;
      link.nas.script().on_ping = OnPing::Silence;
      tokio::time::advance(PING).await;
      assert_eq!(link.sample().await, Latency::Pending);
      // Mako waits no longer than this for an answer.
      tokio::time::advance(Duration::from_secs(10)).await;
      assert_eq!(link.sample().await, Latency::NoAnswer);
      link.nas.until("a second ping", |script| script.pings == 2).await;
      assert_eq!(link.nas.calls("auth.login_with_api_key"), 1);
    }

    #[tokio::test]
    async fn it_keeps_the_history_when_the_host_does_not_say_its_size() {
      let nas = StandIn::start(OLDER).await;
      nas.on("system.info", |_| Answer::Error(json!({"code":-32001})));
      let events = collect(&nas.address, None).await;
      let history = events.iter().find_map(|event| match event {
        Event::History(history) => Some(history),
        _ => None,
      });
      let first = &history.unwrap()[0];
      assert_eq!((first.cpu(), first.memory()), (Some(25.0), None));
      let script = nas.script();
      let before = script
        .received
        .iter()
        .take_while(|(method, _)| method != "reporting.get_data");
      assert_eq!(before.filter(|(method, _)| method == "system.info").count(), 1);
    }

    #[tokio::test]
    async fn it_learns_who_owns_the_key() {
      for (version, saved, answer, learned) in [
        (OLDER, None, json!({"pw_name":"sam"}), Some("sam")),
        (NEWEST, None, json!({"pw_name":"sam"}), Some("sam")),
        (OLDER, Some("alex"), json!({"pw_name":"sam"}), Some("sam")),
        (OLDER, Some("sam"), json!({"pw_name":"sam"}), None),
        (OLDER, None, json!({"pw_name":"sam\n"}), None),
        (OLDER, None, json!({"pw_name":""}), None),
        (OLDER, None, Value::Null, None),
      ] {
        let nas = StandIn::start(version).await;
        nas.on("auth.me", move |_| match &answer {
          Value::Null => Answer::Error(json!({"code":-32001})),
          answer => Answer::Result(answer.clone()),
        });
        nas.on("core.subscribe", |_| Answer::HangUp);
        let mut host = Target::new("nas", &nas.address, SourceType::TrueNas).with_key_owner(saved.map(Into::into));
        let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
        let mut reporter = Reporter::new(sender, None);
        let connection = async {
          run(&mut host, Some(&"key".into()), &mut None, &mut 0, &mut reporter)
            .await
            .unwrap_err();
          drop(reporter);
        };
        let (mut told, mut is_connected) = (None, false);
        let listen = async {
          while let Some(event) = receiver.recv().await {
            match event {
              Event::AskingKeyOwner(saved) => saved.send(()).unwrap(),
              Event::Connected(_) => is_connected = true,
              Event::KeyOwner(owner) => told = Some(owner),
              _ => {}
            }
          }
        };
        tokio::join!(connection, listen);
        assert!(is_connected);
        assert_eq!(told.as_deref(), learned);
        assert_eq!(host.key_owner().as_deref(), learned.or(saved));
      }
    }

    #[tokio::test]
    async fn it_lists_containers_on_the_newest_api() {
      let nas = StandIn::start(NEWEST).await;
      let events = collect(&nas.address, None).await;
      let Some(Event::Snapshot(snapshot)) = events.last() else {
        panic!("{events:?}");
      };
      let containers = snapshot.containers().as_ref().unwrap();
      assert_eq!((containers[0].cpu(), containers[0].memory()), (20.0, 2 * 1024 * 1024));
      assert_eq!(containers[0].disk(), Some(DiskUse::Rate(1024.0, 2048.0)));
      assert_eq!(containers[0].version(), "Debian 13");
      assert_eq!(containers[1].state(), AppState::Suspended);
    }

    #[tokio::test(start_paused = true)]
    async fn it_measures_both_ways_on_each_version() {
      for version in [OLDER, NEWEST] {
        let mut link = Link::start(version).await;
        link.nas.script().on_ping = OnPing::Hold;
        for (count, round_trip) in [(1, 80), (2, 240)] {
          tokio::time::advance(PING).await;
          link.nas.until("a ping", |script| script.pings == count).await;
          for _ in 0..round_trip / 10 {
            tokio::time::advance(Duration::from_millis(10)).await;
          }
          link.nas.answer_ping();
          let latency = link.sample().await;
          assert_eq!(latency, Latency::Milliseconds(f64::from(round_trip)), "{version}");
        }
      }
    }

    #[tokio::test]
    async fn it_proves_the_key_to_27_and_never_sends_it() {
      for scheme in ["https", "http"] {
        for nonces in [Nonces::JoinedText, Nonces::JoinedBytes] {
          let nas = StandIn::start(NEWEST).await;
          nas.script().nonces = nonces;
          if scheme == "http" {
            nas.script().certificate = None;
          }
          let events = collect_owned(&nas, scheme, KEY).await;
          assert!(matches!(events.last(), Some(Event::Snapshot(_))), "{events:?}");
          assert_no_key(&nas, &events);
          assert_eq!(nas.calls("auth.login_ex"), 2);
          assert_eq!(nas.script().received[2].0, "privilege.become_readonly");
          assert_eq!(nas.calls("auth.me"), 0);
        }
      }
    }

    #[tokio::test]
    async fn it_reads_over_ipv4_while_ipv6_says_nothing() {
      let nas = StandIn::start(OLDER).await;
      let port = nas.address.rsplit(':').next().unwrap();
      let events = collect(&format!("{}:{port}", crate::connect::DUAL_STACK), None).await;
      assert!(matches!(events.last(), Some(Event::Snapshot(_))), "{events:?}");
    }

    #[tokio::test]
    async fn it_refuses_a_certificate_that_changed_after_a_lost_login() {
      let nas = StandIn::start(OLDER).await;
      hang_up(&nas);
      let mut remembered = None;
      connect_once(&nas, &mut remembered).await;
      nas.script().certificate = Some(Certificate::self_signed());
      let error = connect_once(&nas, &mut remembered).await;
      assert!(matches!(error, Error::CertificateChanged { .. }), "{error}");
      assert_eq!(nas.script().received.len(), 1);
    }

    #[tokio::test]
    async fn it_refuses_a_certificate_that_changes_between_two_versions() {
      let nas = StandIn::start(OLDER).await;
      nas.script().next_certificate = Some(Certificate::self_signed());
      let error = connect_once(&nas, &mut None).await;
      assert!(matches!(error, Error::CertificateChanged { .. }), "{error}");
      assert_eq!(nas.script().paths, [format!("/api/{NEWEST}")]);
      assert!(nas.script().received.is_empty());
    }

    #[tokio::test]
    async fn it_remembers_a_certificate_that_this_computer_trusts() {
      let nas = StandIn::start(NEWEST).await;
      hang_up(&nas);
      let authority = Authority::generate();
      let (first, renewed) = (authority.sign(), authority.sign());
      let mut remembered = None;
      nas.script().certificate = Some(first.clone());
      assert!(!connect_once(&nas, &mut remembered).await.stop().is_some());
      assert_eq!(remembered, Some(first.fingerprint()));

      let stranger = Certificate::self_signed();
      nas.script().certificate = Some(stranger.clone());
      let error = connect_once(&nas, &mut remembered).await;
      assert!(
        matches!(&error, Error::CertificateChanged { known, presented }
          if *known == first.fingerprint() && *presented == stranger.fingerprint()),
        "{error}"
      );
      assert_eq!(nas.script().received.len(), 1);

      nas.script().certificate = Some(renewed.clone());
      nas.script().versions.insert(NEWEST, StatusCode::SERVICE_UNAVAILABLE);
      let error = connect_once(&nas, &mut remembered).await;
      assert!(matches!(error, Error::Status(_)), "{error}");
      nas.script().versions.insert(NEWEST, StatusCode::OK);
      connect_once(&nas, &mut remembered).await;
      assert_eq!(remembered, Some(renewed.fingerprint()));
      assert_eq!(nas.script().received.len(), 2);
    }

    #[tokio::test]
    async fn it_says_read_only_only_when_truenas_agreed() {
      let refusal = json!({"code":-32001,"message":"no"});
      for (version, answer, detail) in [
        (NEWEST, Some(Ok(Value::Null)), "API v27.0.0 · read-only login"),
        (NEWEST, Some(Ok(json!(false))), "API v27.0.0"),
        (NEWEST, Some(Ok(json!({"readonly":true}))), "API v27.0.0"),
        (NEWEST, Some(Err(refusal)), "API v27.0.0"),
        (OLDER, None, "API v25.10.0"),
      ] {
        let nas = StandIn::start(version).await;
        if let Some(answer) = answer {
          nas.on("privilege.become_readonly", move |_| match answer.clone() {
            Ok(result) => Answer::Result(result),
            Err(error) => Answer::Error(error),
          });
        }
        let events = collect(&nas.address, None).await;
        assert!(
          matches!(&events[1], Event::Connected(shown) if shown == detail),
          "{events:?}"
        );
        assert!(matches!(events.last(), Some(Event::Snapshot(_))), "{events:?}");
        let script = nas.script();
        let first: Vec<&str> = script
          .received
          .iter()
          .take(2)
          .map(|(method, _)| method.as_str())
          .collect();
        assert_eq!(first, ["auth.login_with_api_key", "privilege.become_readonly"]);
      }
    }

    #[tokio::test]
    async fn it_says_when_the_app_list_has_not_arrived() {
      let app = json!({"name":"photos","state":"RUNNING"});
      type Case = (&'static str, fn(Value) -> Answer, Value, &'static [Option<usize>]);
      let cases: [Case; 4] = [
        (OLDER, Answer::Late, json!([app]), &[None, Some(1)]),
        (NEWEST, Answer::Late, json!([]), &[None, Some(0)]),
        (OLDER, Answer::Result, json!([]), &[Some(0)]),
        (NEWEST, Answer::Error, json!({"code":-32001}), &[None]),
      ];
      for (version, kind, answer, expected) in cases {
        let nas = StandIn::start(version).await;
        nas.on("app.query", move |_| kind(answer.clone()));
        let host = Target::new("nas", &nas.address, SourceType::TrueNas).with_key_owner(Some(OWNER.into()));
        let (sender, mut receiver) = mpsc::channel(MOST_EVENTS);
        let source = Source::new(host).with_token(Some(Zeroizing::new(KEY.into())));
        let task = tokio::spawn(source.run(sender));
        // The second connection starts with no more than the first did.
        for _ in 0..2 {
          let mut lists = Vec::new();
          while lists.len() < expected.len() {
            match timeout(LONG, receiver.recv()).await.unwrap().unwrap() {
              Event::Snapshot(snapshot) => {
                assert_eq!(snapshot.can_need_action(), version == NEWEST);
                assert!(matches!(snapshot.tasks(), Tasks::Apps(_)));
                lists.push(snapshot.apps().map(<[_]>::len));
              }
              Event::Disconnected {
                reason, ..
              } => panic!("{reason}"),
              _ => {}
            }
          }
          assert_eq!(lists, expected);
          nas.hang_up().await;
          let lost = async { while !matches!(receiver.recv().await.unwrap(), Event::Disconnected { .. }) {} };
          timeout(LONG, lost).await.unwrap();
        }
        task.abort();
      }
    }

    #[tokio::test(start_paused = true)]
    async fn it_sends_live_stats_while_apps_and_containers_say_nothing() {
      let nas = StandIn::start(NEWEST).await;
      nas.on("container.query", |_| Answer::Silence);
      nas.on("core.subscribe", |params| {
        if params[0].as_str().unwrap().starts_with("app.stats") {
          Answer::Silence
        } else {
          Answer::Usual
        }
      });
      let (containers, seconds) =
        collect_until(&nas, "app.query", |snapshot| Some(snapshot.containers().clone())).await;
      assert!(containers.is_none());
      assert_eq!(seconds, 0);
    }

    #[tokio::test]
    async fn it_sends_no_key_over_plain_http() {
      for version in [OLDER, NEWEST] {
        let nas = StandIn::start(version).await;
        nas.script().certificate = None;
        let port = nas.address.rsplit(':').next().unwrap();
        for address in [format!("http://{}", nas.address), format!("http://localhost:{port}")] {
          let events = collect(&address, None).await;
          let [
            Event::Disconnected {
              reason,
              stop: Some(_),
              ..
            },
          ] = &events[..]
          else {
            panic!("{events:?}");
          };
          assert!(reason.contains("use https://"), "{reason}");
        }
        assert!(nas.script().received.is_empty());
      }
    }

    #[tokio::test]
    async fn it_sends_no_key_that_27_cannot_check() {
      let nas = StandIn::start(NEWEST).await;
      let events = collect_owned(&nas, "https", "secret").await;
      assert!(
        matches!(events.last(), Some(Event::Disconnected { reason, stop: Some(_), .. }) if reason.contains("no number")),
        "{events:?}"
      );
      assert!(nas.script().received.is_empty());
      let events = collect_owned(&nas, "https", "1-another").await;
      assert!(
        matches!(events.last(), Some(Event::Disconnected { reason, stop: Some(_), .. }) if reason.contains("refused")),
        "{events:?}"
      );
    }

    #[tokio::test]
    async fn it_sends_no_key_to_27_when_that_was_not_saved_first() {
      let nas = StandIn::start(NEWEST).await;
      let mut host = Target::new("nas", &nas.address, SourceType::TrueNas);
      let (sender, receiver) = mpsc::channel(MOST_EVENTS);
      drop(receiver);
      let mut reporter = Reporter::new(sender, None);
      let error = run(&mut host, Some(&KEY.into()), &mut None, &mut 0, &mut reporter)
        .await
        .unwrap_err();
      assert!(matches!(error, Error::NotSaved) && !error.stop().is_some(), "{error}");
      let mut host = host.with_key_owner(Some(String::new()));
      let error = run(&mut host, Some(&KEY.into()), &mut None, &mut 0, &mut reporter)
        .await
        .unwrap_err();
      assert!(
        matches!(error, Error::MissingKeyOwner) && error.stop().is_some(),
        "{error}"
      );
      assert!(nas.script().received.is_empty());
    }

    #[tokio::test]
    async fn it_sends_no_token_when_the_certificate_changed() {
      let nas = StandIn::start(OLDER).await;
      let events = collect(&nas.address, Some("0".repeat(64))).await;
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
      assert!(nas.script().received.is_empty());
    }

    #[tokio::test]
    async fn it_starts_a_dropped_login_over_with_a_new_nonce() {
      let nas = StandIn::start(NEWEST).await;
      let mut is_first = true;
      nas.on("auth.login_ex", move |step| {
        if step[0]["scram_type"] == "CLIENT_FINAL_MESSAGE" && std::mem::take(&mut is_first) {
          Answer::HangUp
        } else {
          Answer::Usual
        }
      });
      let events = collect_owned(&nas, "https", KEY).await;
      assert!(matches!(events.last(), Some(Event::Snapshot(_))), "{events:?}");
      let script = nas.script();
      let first = |index: usize| script.received[index].1[0]["rfc_str"].clone();
      assert_ne!(first(0), first(2));
      assert_eq!(script.received[2].1[0]["scram_type"], "CLIENT_FIRST_MESSAGE");
    }

    #[tokio::test(start_paused = true)]
    async fn it_starts_over_when_only_the_stats_of_apps_still_come() {
      let mut link = Link::start(OLDER).await;
      let start = Instant::now();
      let usual = link.nas.script().updates.clone();
      link.nas.script().updates.retain(|(name, _)| *name == "app.stats");
      for _ in 0..19 {
        // An answer to this brings the stats of the apps again.
        tokio::time::advance(Duration::from_secs(1)).await;
        link.nas.settle().await;
      }
      assert_eq!(link.nas.calls("app.query"), 2);
      assert!(link.events.try_recv().is_err());
      tokio::time::advance(Duration::from_secs(1)).await;
      link.lose("stopped sending live stats").await;
      assert_eq!(start.elapsed(), Duration::from_secs(20));
      link.nas.script().updates = usual;
      tokio::time::advance(Duration::from_secs(2)).await;
      link.sample().await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_starts_over_when_the_live_stats_end() {
      let mut link = Link::start(OLDER).await;
      let usual = std::mem::take(&mut link.nas.script().updates);
      link.nas.script().updates = vec![("reporting.realtime", Value::Null)];
      // With this ping the server tells of the end.
      link.nas.script().on_ping = OnPing::Silence;
      tokio::time::advance(PING).await;
      let start = Instant::now();
      link.lose("ended the live stats").await;
      assert_eq!(start.elapsed(), Duration::ZERO);
      link.nas.script().updates = usual;
      tokio::time::advance(Duration::from_secs(2)).await;
      link.sample().await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_starts_the_stats_of_containers_once_when_their_list_is_late() {
      let nas = StandIn::start(NEWEST).await;
      let list = json!([{"id":15,"name":"dev-shell","status":{"state":"RUNNING"}}]);
      nas.on("container.query", move |_| {
        Answer::After(Duration::from_secs(12), list.clone())
      });
      let (mut without, mut with) = (0, 0);
      collect_until(&nas, "container.query", |snapshot| {
        let count = if snapshot.containers().is_some() {
          &mut with
        } else {
          &mut without
        };
        *count += 1;
        (with == 3).then_some(())
      })
      .await;
      assert!(without > 0);
      let script = nas.script();
      let calls = script.received.iter();
      let metrics = calls.filter(|(_, sent)| sent.to_string().contains("container.metrics"));
      assert_eq!(metrics.count(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn it_stops_pinging_after_two_connections_end_at_the_first_ping() {
      let mut link = Link::start(OLDER).await;
      link.nas.script().on_ping = OnPing::HangUp;
      // Mako tries again after this time.
      for (pause, latency) in [(2, Latency::Pending), (4, Latency::NoAnswer)] {
        tokio::time::advance(PING).await;
        while !matches!(link.event().await, Event::Disconnected { .. }) {}
        tokio::time::advance(Duration::from_secs(pause)).await;
        assert_eq!(link.sample().await, latency);
      }
      // By now it has asked for the apps once more, and the live stats come with them.
      tokio::time::advance(Duration::from_secs(10)).await;
      assert_eq!(link.sample().await, Latency::NoAnswer);
      assert_eq!(link.nas.script().pings, 2);
      assert_eq!(link.nas.calls("auth.login_with_api_key"), 3);
    }

    #[tokio::test]
    async fn it_stops_when_the_login_goes_wrong() {
      type Break = fn(&Value) -> Answer;
      fn at_the_end(step: &Value, result: Value) -> Answer {
        if step[0]["scram_type"] == "CLIENT_FINAL_MESSAGE" {
          Answer::Result(result)
        } else {
          Answer::Usual
        }
      }
      let breaks: [(Break, usize, &str); 9] = [
        (
          |_| Answer::Result(json!({"response_type":"AUTH_ERR"})),
          1,
          "refused this key",
        ),
        (|_| Answer::Result(json!({"response_type":"DENIED"})), 1, "may not use"),
        (|_| Answer::Result(json!(true)), 1, "cannot read"),
        (
          |_| {
            let long = "r".repeat(8193);
            Answer::Result(
              json!({"response_type":"SCRAM_RESPONSE","scram_type":"SERVER_FIRST_RESPONSE","rfc_str":long}),
            )
          },
          1,
          "cannot read",
        ),
        (
          |_| {
            Answer::Result(
              json!({"response_type":"SCRAM_RESPONSE","scram_type":"SERVER_FIRST_RESPONSE","rfc_str":"r=x,s=c2FsdA==,i=1"}),
            )
          },
          1,
          "another login",
        ),
        (
          |step| at_the_end(step, json!({"response_type":"AUTH_ERR"})),
          2,
          "refused this key",
        ),
        (
          |step| {
            at_the_end(
              step,
              json!({"response_type":"SCRAM_RESPONSE","scram_type":"SERVER_FINAL_RESPONSE","rfc_str":"v=AAAA"}),
            )
          },
          2,
          "did not prove",
        ),
        (
          |step| {
            at_the_end(
              step,
              json!({"response_type":"SCRAM_RESPONSE","scram_type":"SERVER_FINAL_RESPONSE"}),
            )
          },
          2,
          "cannot read",
        ),
        (
          |step| at_the_end(step, json!({"response_type":"SUCCESS"})),
          2,
          "cannot read",
        ),
      ];
      for (handler, count, message) in breaks {
        let nas = StandIn::start(NEWEST).await;
        nas.on("auth.login_ex", handler);
        let events = collect_owned(&nas, "https", KEY).await;
        let Some(Event::Disconnected {
          reason,
          stop: Some(_),
          ..
        }) = events.last()
        else {
          panic!("{message}: {events:?}");
        };
        assert!(reason.contains(message), "{reason}");
        assert_eq!(nas.script().received.len(), count, "{message}");
        assert_no_key(&nas, &events);
      }
    }

    #[tokio::test(start_paused = true)]
    async fn it_takes_an_answer_that_comes_after_the_next_requests() {
      let nas = StandIn::start(OLDER).await;
      nas.on("app.query", |_| {
        Answer::After(Duration::from_secs(12), json!([{"name":"photos","state":"RUNNING"}]))
      });
      let (apps, asked, seconds) = collect_apps(&nas).await;
      assert_eq!((apps, asked), (1, 1));
      assert!((11..20).contains(&seconds), "{seconds}");
    }

    #[tokio::test]
    async fn it_tries_the_older_api_only_when_the_newest_is_not_there() {
      let nas = StandIn::start(OLDER).await;
      for status in [401, 403, 500, 502, 503] {
        let status = StatusCode::from_u16(status).unwrap();
        nas.script().versions.insert(NEWEST, status);
        let events = collect(&nas.address, None).await;
        let [
          Event::Disconnected {
            reason,
            stop: None,
            ..
          },
        ] = &events[..]
        else {
          panic!("{events:?}");
        };
        assert!(reason.contains(status.as_str()), "{reason}");
      }
      assert_eq!(nas.script().paths, vec![format!("/api/{NEWEST}"); 5]);
      assert!(nas.script().received.is_empty());
      nas.script().versions.insert(NEWEST, StatusCode::OK);
      let events = collect(&nas.address, None).await;
      assert!(matches!(&events[1], Event::Connected(detail) if detail == "API v27.0.0"));
      nas.script().versions.clear();
      let events = collect(&nas.address, None).await;
      assert!(
        matches!(&events[0], Event::Disconnected { reason, .. } if reason.contains("does not serve the TrueNAS API"))
      );
    }
  }

  mod state {
    use super::*;

    mod learn {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_the_last_app_list_when_the_next_cannot_be_read() {
        let reporter = Reporter::new(mpsc::channel(MOST_EVENTS).0, None);
        let mut state = State::default();
        let count = |state: &State| state.applications.as_ref().map(Vec::len);
        state.learn(&reporter, "app.query", Err(Error::Closed));
        assert_eq!(count(&state), None);
        state.learn(&reporter, "app.query", Ok(json!([{"name":"photos","state":"RUNNING"}])));
        for answer in [
          Err(Error::Closed),
          Ok(Value::Null),
          Ok(json!([{"name":"photos","state":"DREAMING"}])),
        ] {
          state.learn(&reporter, "app.query", answer);
          assert_eq!(count(&state), Some(1));
        }
        state.learn(&reporter, "app.query", Ok(json!([])));
        assert_eq!(count(&state), Some(0));
      }
    }

    mod snapshot {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_each_app_the_first_stats_of_its_name() {
        let apps = ["photos", "files", "music"].map(|name| json!({"name":name,"state":"RUNNING"}));
        let stats = [("gone", 1), ("music", 2), ("photos", 3), ("music", 4)]
          .map(|(name, memory)| json!({"app_name":name,"cpu_usage":0.0,"memory":memory}));
        let metrics = json!({"cpu":{},"interfaces":{},"memory":{
          "arc_size":0,"physical_memory_available":0,"physical_memory_total":0}});
        let mut state = State {
          applications: serde_json::from_value(json!(apps)).unwrap(),
          stats: by_app(serde_json::from_value(json!(stats)).unwrap()),
          ..State::default()
        };
        let metrics = serde_json::from_value(metrics).unwrap();
        let shown = |state: &State| {
          let snapshot = state.snapshot(&metrics);
          let apps = snapshot.apps().unwrap().iter();
          apps
            .map(|app| (app.name().to_owned(), app.memory()))
            .collect::<Vec<_>>()
        };
        let named = |memory: [u64; 3]| ["photos", "files", "music"].map(str::to_owned).into_iter().zip(memory);
        assert_eq!(shown(&state), named([3, 0, 2]).collect::<Vec<_>>());
        state.stats.clear();
        assert_eq!(shown(&state), named([0, 0, 0]).collect::<Vec<_>>());
      }

      #[test]
      fn it_takes_a_temperature_for_each_core_and_the_highest_for_the_cpu() {
        let read = |model: &str, temperatures: [Value; 4]| {
          let names = ["cpu", "cpu0", "cpu1", "cpu2"];
          let cpu: HashMap<_, _> = names
            .into_iter()
            .zip(temperatures)
            .map(|(name, temperature)| (name, json!({"usage":5,"temp":temperature})))
            .collect();
          let metrics = json!({"cpu":cpu,"interfaces":{},"memory":{
            "arc_size":0,"physical_memory_available":0,"physical_memory_total":0}});
          let state = State {
            info: serde_json::from_value(json!({"loadavg":[0,0,0],"uptime_seconds":1,"model":model})).unwrap(),
            ..State::default()
          };
          let snapshot = state.snapshot(&serde_json::from_value(metrics).unwrap());
          (snapshot.cpu_temperature(), snapshot.core_temperatures().clone())
        };
        let cores = || [json!(50), json!(40), json!(60), json!(50)];
        // TrueNAS gives the average for the whole CPU.
        assert_eq!(
          read("Intel(R) Xeon(R)", cores()),
          (Some(60.0), vec![Some(40.0), Some(60.0), Some(50.0)])
        );
        assert_eq!(read("AMD Ryzen 7 5700G", cores()), (Some(60.0), Vec::new()));
        assert_eq!(
          read("Intel(R) Xeon(R)", [Value::Null, json!(0), json!("hot"), json!(50)]),
          (Some(50.0), vec![None, None, Some(50.0)])
        );
        assert_eq!(
          read("Intel(R) Xeon(R)", [json!(45), Value::Null, Value::Null, Value::Null]),
          (Some(45.0), Vec::new())
        );
      }
    }
  }
}
