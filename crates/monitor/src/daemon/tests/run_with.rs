//! Runs the daemon of the watcher with hosts and services that all try to get a secret or an address out, and looks at
//! everything that comes out of it.
//!
//! Each text that a host controls, each key and each address has a mark of its own. An address that belongs to a server
//! of this test cannot hold a mark, so it counts as one itself.

use std::{
  collections::BTreeSet,
  path::{Path, PathBuf},
  sync::{Arc, Mutex, Once},
  thread::JoinHandle,
  time::Duration,
};

use mako_config::{File, Host, Keyring, Settings, SourceType};
use mako_model::{
  Bytes, ChangeId, ChangeResult, Condition, Destination, Instruction, Item, ItemId, Outside, Rule, RuleHosts,
  RuleMetric, Secret, Service, Setup, UpdateOrders, UpdateState, Volume, WatcherReport,
};
use mako_sources::{
  agent_stand_in::StandIn as OtherAgent,
  stand_in::{Answer as NasAnswer, NEWEST, StandIn as Nas},
};
use mako_stand_in::{
  Certificate, Received, Reply, Site,
  leaks::{self, Place},
};
use mako_store::Store;
use mako_watcher::call::Caller;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use tokio::{
  io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
  net::{TcpListener, TcpStream},
};

use crate::{
  changes::{lock, until},
  daemon::{
    run_with,
    way::{Answer, Question, Talk, meet},
  },
  monitor::tests::monitor::StandIn as TestKeyring,
  watcher::tests::until_there,
};

/// The fields of each answer on the way.
const ANSWERS: &str = include_str!("../../../tests-data/answers");
/// What a field in the card at Discord can be called: a row of the table each.
const CARD: [&str; 16] = [
  "Alert ID",
  "App",
  "Current version",
  "Disk or pool",
  "Ended",
  "Host",
  "Kind",
  "Last value",
  "Limit",
  "New version",
  "Over it for",
  "Reason",
  "Rule",
  "Started",
  "Time",
  "Value",
];
/// The same for Discord. The name of each field in the card comes from a list of its own.
const DISCORD: [&str; 13] = [
  // Nobody may be called.
  "allowed_mentions",
  "allowed_mentions.parse",
  // A sentence from the other rows.
  "content",
  "embeds",
  "embeds.description",
  // State.
  "embeds.color",
  "embeds.title",
  // One for each row that the message has.
  "embeds.fields",
  "embeds.fields.inline",
  "embeds.fields.name",
  "embeds.fields.value",
  // Mako's name and version.
  "embeds.footer",
  "embeds.footer.text",
];
const FILE: &str = "watcher.json";
/// The headers of each call. They hold the type and the length of the body, and the name and the version of Mako.
const HEADERS: [&str; 5] = ["accept", "content-length", "content-type", "host", "user-agent"];
/// All that the log of Mako would hold at its most detailed. As the log of Mako, it keeps only what Mako's own crates
/// say, and leaves out the servers of this test.
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The name of a disk or an app may have 200 characters, and a version 50. The marks before these take 12.
const LONG_NAME: char = 'x';
const LONG_VERSION: char = 'y';
/// What a message may hold: the name of a disk, a pool or an app, and a version.
const MAY_LEAVE: [Place; 4] = [Place::App, Place::AppVersion, Place::Disk, Place::NewAppVersion];
/// What the Mako with the secret of the way sees of the setup, beside the addresses of servers that this test runs.
const MAY_SEE: [Place; 6] = [
  Place::AgentAddress,
  Place::KeyOwner,
  Place::SshAddress,
  Place::SshUser,
  Place::TrueNasAddress,
  Place::WebhookAddress,
];
/// Each field of the JSON body for PagerDuty, with its row in the table of the spec.
const PAGER_DUTY: [&str; 26] = [
  // The destination's own key.
  "routing_key",
  // Alert ID.
  "dedup_key",
  "payload.custom_details.Alert ID",
  // State.
  "event_action",
  "payload.custom_details.State",
  // They only hold other fields.
  "payload",
  "payload.custom_details",
  // Made from the kind and the state.
  "payload.severity",
  // Host name.
  "payload.source",
  "payload.custom_details.Host",
  // A sentence from the other rows.
  "payload.summary",
  // Time.
  "payload.timestamp",
  "payload.custom_details.Started",
  "payload.custom_details.Time",
  // Rule name.
  "payload.custom_details.Rule",
  // Kind of condition.
  "payload.custom_details.Kind",
  // Reason a host is down.
  "payload.custom_details.Reason",
  // Disk, pool or app name.
  "payload.custom_details.Disk or pool",
  "payload.custom_details.App",
  // Metric, value, limit and time over it.
  "payload.custom_details.Value",
  "payload.custom_details.Limit",
  "payload.custom_details.Over it for",
  // Current and new version.
  "payload.custom_details.Current version",
  "payload.custom_details.New version",
  // Mako's name and version.
  "client",
  "payload.custom_details.Sent by",
];
/// How long the slowest step may take. A rule counts for a minute before it starts an alert, and a host that was away
/// is called again after a minute at most.
const PATIENCE: Duration = Duration::from_secs(150);
/// The same for Sentry: the envelope, what is in it, and the event.
const SENTRY: [&[&str]; 3] = [
  // The ID of the event and the time.
  &["event_id", "sent_at"],
  // What the next line is and how long.
  &["type", "length"],
  &[
    // The ID of the event, and the ID of the alert.
    "event_id",
    "fingerprint",
    "tags.alert_id",
    // Time.
    "timestamp",
    "tags.ended",
    "tags.started",
    "tags.time",
    // Fixed.
    "platform",
    // State.
    "level",
    "tags.state",
    // A sentence from the other rows.
    "message",
    "tags",
    // Host name and rule name.
    "tags.host",
    "tags.rule",
    // Kind of condition, and the reason a host is down.
    "tags.kind",
    "tags.reason",
    // Disk, pool or app name.
    "tags.app",
    "tags.disk",
    // Metric, value, limit and time over it.
    "tags.last_value",
    "tags.limit",
    "tags.minutes",
    "tags.value",
    // Current and new version.
    "tags.current_version",
    "tags.new_version",
    // Mako's name and version.
    "tags.mako",
  ],
];
/// The same for a webhook. `docs/alerts.md` says what each holds.
const WEBHOOK: [&str; 18] = [
  "format",
  "id",
  "state",
  "kind",
  "time",
  "host",
  "rule",
  "item",
  "value",
  "limit",
  "unit",
  "minutes",
  "reason",
  "current_version",
  "new_version",
  "sender",
  "sender.name",
  "sender.version",
];

/// A watcher that runs in a thread of its own, as `mako --watcher` runs it.
struct Daemon {
  folder: PathBuf,
  thread: Option<JoinHandle<()>>,
}

impl Daemon {
  /// Starts it on these settings, with the keys in `keyring` and the services of the test.
  async fn start(folder: &Path, settings: &Path, keyring: &Arc<TestKeyring>, stand_ins: &str) -> Self {
    let way = folder.join("way.json");
    let _ = std::fs::remove_file(&way);
    let (file, place, history) = (
      File::new(Some(settings.into())).unwrap(),
      folder.to_owned(),
      settings.with_file_name("history.db"),
    );
    let (keyring, caller): (Arc<dyn Keyring>, _) = (keyring.clone(), Caller::new().with_stand_ins(stand_ins));
    let thread = std::thread::spawn(move || run_with(file, &place, keyring, &history, caller).unwrap());
    until_there(folder).await;
    Self {
      folder: folder.to_owned(),
      thread: Some(thread),
    }
  }

  /// Asks it to stop, and waits until it did.
  async fn stop(mut self) {
    let (answer, _) = meet(&self.folder).await.unwrap().ask(&Question::Stop).await.unwrap();
    assert_eq!(answer, Answer::Stopping);
    let thread = self.thread.take().unwrap();
    tokio::task::spawn_blocking(move || thread.join().unwrap())
      .await
      .unwrap();
  }
}

/// All that the watcher said on each connection.
type Heard = Arc<Mutex<Vec<Arc<Mutex<Vec<u8>>>>>>;

/// The hosts that the watcher looks at. Some are in trouble, and some cannot be read, each in a way of its own.
struct Hosts {
  /// It takes no connection until it gets well.
  away: OtherAgent,
  busy: OtherAgent,
  /// Its certificate is not the one that Mako trusts.
  changed: Nas,
  /// It answers as a web server does.
  garbage: Site,
  nas: Nas,
  /// It does not take the key.
  refusing: Nas,
  /// The folder with the program that stands in for `ssh`.
  ssh: Option<PathBuf>,
}

impl Hosts {
  async fn start(folder: &Path) -> Self {
    let busy = OtherAgent::start(&version(Place::AppVersion), Some(UpdateOrders::Accepted)).await;
    let [_, snapshot] = leaks::snapshots();
    busy.script().snapshot = snapshot.with_volumes(vec![Volume::new(name(Place::Disk), 90, 100)]);
    busy.say(1, UpdateState::Failed(said()));
    let away = OtherAgent::start("26.12.3", None).await;
    away.script().is_away = true;
    let nas = Nas::start(NEWEST).await;
    {
      let mut script = nas.script();
      script.key = (key(), Place::KeyOwner.mark());
      script.updates = stats(90);
    }
    nas.on("app.query", |_| NasAnswer::Result(json!([app("CRASHED", true)])));
    nas.on("container.query", |_| {
      let status = json!({ "state": "CRASHED", "pid": null });
      let container = Place::Container.mark();
      NasAnswer::Result(json!([{ "id": 1, "name": container, "description": container, "status": status }]))
    });
    let refusing = Nas::start(NEWEST).await;
    refusing.on("auth.login_ex", |_| {
      NasAnswer::Error(json!({ "code": -32001, "message": said(), "data": { "reason": said() } }))
    });
    let garbage = Site::https(Certificate::SelfSigned);
    garbage.answer([reply(500)]);
    Self {
      away,
      busy,
      changed: Nas::start(NEWEST).await,
      garbage,
      nas,
      refusing,
      ssh: ssh(folder),
    }
  }

  /// The addresses that are no marks.
  fn addresses(&self) -> Vec<String> {
    let garbage = format!("127.0.0.1:{}", self.garbage.port());
    [
      &self.away.address,
      &self.busy.address,
      &self.changed.address,
      &garbage,
      &self.nas.address,
      &self.refusing.address,
    ]
    .map(Clone::clone)
    .into()
  }

  /// Ends the trouble of the app at TrueNAS, and updates it.
  fn get_app_well(&self) {
    self
      .nas
      .on("app.query", |_| NasAnswer::Result(json!([app("RUNNING", false)])));
  }

  /// Ends all trouble that can end but that of the app.
  fn get_well(&self) {
    let snapshot = self.busy.script().snapshot.clone();
    let snapshot = snapshot.with_cpu(1.0).with_cpu_temperature(Some(20.0));
    self.busy.script().snapshot = snapshot.with_volumes(vec![Volume::new(name(Place::Disk), 1, 100)]);
    self.away.script().is_away = false;
    self.nas.script().updates = stats(1);
    if let Some(ssh) = &self.ssh {
      std::fs::write(ssh.join("well"), "").unwrap();
    }
  }

  /// Writes the hosts into the settings of Mako, the keys into the keyring and the certificates into the history.
  fn settle(&self, settings: &Path, keyring: &TestKeyring) {
    let certificate = |nas: &Nas| nas.script().certificate.as_ref().unwrap().fingerprint();
    let nowhere = |place: Place| format!("{}.invalid", place.mark());
    let ssh = |name: &str| format!("{}@{}.{name}", Place::SshUser.mark(), Place::SshAddress.mark());
    let garbage = format!("127.0.0.1:{}", self.garbage.port());
    let mut hosts = vec![
      ("busy", self.busy.address.clone(), SourceType::Agent, None),
      ("away", self.away.address.clone(), SourceType::Agent, None),
      ("garbage", garbage, SourceType::Agent, None),
      ("nowhere", nowhere(Place::AgentAddress), SourceType::Agent, None),
      (
        "nas",
        self.nas.address.clone(),
        SourceType::TrueNas,
        Some(certificate(&self.nas)),
      ),
      (
        "changed",
        self.changed.address.clone(),
        SourceType::TrueNas,
        Some("1".repeat(64)),
      ),
      (
        "refusing",
        self.refusing.address.clone(),
        SourceType::TrueNas,
        Some(certificate(&self.refusing)),
      ),
      (
        "no-nas",
        nowhere(Place::TrueNasAddress),
        SourceType::TrueNas,
        Some("0".repeat(64)),
      ),
    ];
    // Windows starts no script in the place of `ssh`.
    if self.ssh.is_some() {
      hosts.push(("shell", ssh("busy"), SourceType::Ssh, None));
      hosts.push(("no-shell", ssh("away"), SourceType::Ssh, None));
    }
    let store = Store::open(&settings.with_file_name("history.db")).unwrap();
    let mut all = Settings::default();
    for (name, address, source, certificate) in hosts {
      let mut host = Host::new(name, &address, source).unwrap();
      if let Some(certificate) = certificate {
        host = host.with_key_owner(Some(Place::KeyOwner.mark()));
        keyring.save(&host, &key()).unwrap();
        store.trust(name, &certificate).unwrap();
      }
      all = all.with_host(host).unwrap();
    }
    File::new(Some(settings.into()))
      .unwrap()
      .save(&Settings::default(), &all)
      .unwrap();
  }
}

/// A Mako that has the secret of the way. A server between them keeps all that the watcher says to it.
struct Mako {
  between: PathBuf,
  /// The folder of the watcher.
  folder: PathBuf,
  /// All that the watcher said on each connection.
  heard: Heard,
  /// What passes on each connection what the watcher says.
  passing: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

impl Mako {
  /// Opens a way of its own in `between`, with the secret of the watcher in `folder`, and passes all on.
  async fn start(folder: &Path, between: &Path) -> Self {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let real = folder.join("way.json");
    std::fs::create_dir_all(between).unwrap();
    std::fs::write(between.join("port"), listener.local_addr().unwrap().port().to_string()).unwrap();
    let heard: Heard = Arc::default();
    let all = heard.clone();
    let passing = Arc::<Mutex<Vec<_>>>::default();
    let every = passing.clone();
    tokio::spawn(async move {
      while let Ok((mako, _)) = listener.accept().await {
        // The watcher can have started anew, on another port.
        let place: Value = serde_json::from_slice(&std::fs::read(&real).unwrap()).unwrap();
        let port = u16::try_from(place["port"].as_u64().unwrap()).unwrap();
        let Ok(watcher) = TcpStream::connect(("127.0.0.1", port)).await else {
          continue;
        };
        let said = Arc::new(Mutex::new(Vec::new()));
        lock(&all).push(said.clone());
        let (mut from_mako, mut to_mako) = mako.into_split();
        let (mut from_watcher, mut to_watcher) = watcher.into_split();
        tokio::spawn(async move { tokio::io::copy(&mut from_mako, &mut to_watcher).await });
        let pass = tokio::spawn(async move {
          let mut buffer = [0; 8192];
          while let Ok(count @ 1..) = from_watcher.read(&mut buffer).await {
            lock(&said).extend_from_slice(&buffer[..count]);
            if to_mako.write_all(&buffer[..count]).await.is_err() {
              break;
            }
          }
        });
        every.lock().unwrap().push(pass);
      }
    });
    Self {
      between: between.to_owned(),
      folder: folder.to_owned(),
      heard,
      passing,
    }
  }

  /// Each whole line that the watcher said, after the greeting. More of the last one can be on its way.
  fn answers(&self) -> Vec<Vec<u8>> {
    let heard = lock(&self.heard);
    let lines = heard.iter().flat_map(|said| {
      let (lines, _) = split(&lock(said));
      lines.into_iter().skip(1)
    });
    lines.collect()
  }

  async fn ask(&self, question: &Question) -> Answer {
    self.talk().await.ask(question).await.unwrap().0
  }

  async fn change(&self, instruction: Value) -> Option<ChangeResult> {
    let instruction: Instruction = serde_json::from_value(instruction).unwrap();
    let question = Question::Change {
      change: ChangeId::random().unwrap(),
      instruction,
    };
    let Answer::Changed {
      result,
    } = self.ask(&question).await
    else {
      panic!("no answer to a change");
    };
    result
  }

  /// Follows the watcher until the test ends, so that each report comes.
  async fn follow(&self) {
    self.meet_anew();
    let (_, mut talk) = self.talk().await.ask(&Question::Follow).await.unwrap();
    tokio::spawn(async move { while talk.next().await.is_ok() {} });
  }

  /// Each greeting that the watcher said.
  fn greetings(&self) -> Vec<Vec<u8>> {
    let heard = lock(&self.heard);
    let firsts = heard.iter().filter_map(|said| {
      let said = lock(said);
      said.split(|byte| *byte == b'\n').next().map(<[u8]>::to_vec)
    });
    firsts.collect()
  }

  /// Takes the secret of the watcher that runs now, which a new start changes.
  fn meet_anew(&self) {
    let mut place: Value = serde_json::from_slice(&std::fs::read(self.folder.join("way.json")).unwrap()).unwrap();
    place["port"] = std::fs::read_to_string(self.between.join("port"))
      .unwrap()
      .parse::<u16>()
      .unwrap()
      .into();
    mako_files::save(&self.between.join("way.json"), place.to_string().as_bytes()).unwrap();
  }

  /// The reports of the watcher, as they came.
  fn reports(&self) -> Vec<Value> {
    let answers = self.answers().into_iter().map(|line| json(&line));
    answers.filter(|answer| answer["type"] == "report").collect()
  }

  /// Waits until the watcher, which stopped, has said all, and gives what it left unfinished.
  async fn rest(&self) -> Vec<String> {
    let passing = std::mem::take(&mut *self.passing.lock().unwrap());
    for passing in passing {
      tokio::time::timeout(PATIENCE, passing).await.unwrap().unwrap();
    }
    let heard = lock(&self.heard);
    let rests = heard.iter().map(|said| split(&lock(said)).1);
    rests
      .filter(|rest| !rest.is_empty())
      .map(|rest| String::from_utf8_lossy(&rest).into_owned())
      .collect()
  }

  async fn talk(&self) -> Talk {
    meet(&self.between).await.unwrap()
  }

  async fn test(&self, destination: ItemId) {
    let answer = self
      .ask(&Question::Test {
        destination,
      })
      .await;
    assert!(matches!(answer, Answer::Tested { .. }), "{answer:?}");
  }

  /// Waits until no message waits for a destination.
  async fn until_all_went_out(&self) {
    let gone = async {
      let (mut answer, mut talk) = self.talk().await.ask(&Question::Follow).await.unwrap();
      while let Answer::Report {
        report: WatcherReport::Watching(watching),
      } = answer
      {
        if watching.destinations.iter().all(|health| health.waiting == 0) {
          return;
        }
        answer = talk.next().await.unwrap();
      }
      panic!("the watcher does not watch");
    };
    tokio::time::timeout(PATIENCE, gone).await.unwrap();
  }
}

struct Recorder;

impl log::Log for Recorder {
  fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
    let target = metadata.target();
    target.starts_with("mako") && !target.starts_with("mako_stand_in") && !target.contains("stand_in")
  }

  fn flush(&self) {}

  fn log(&self, record: &log::Record<'_>) {
    if !self.enabled(record.metadata()) {
      return;
    }
    let line = format!("{} {}: {}", record.level(), record.target(), record.args());
    LOG.lock().unwrap().push(line);
  }
}

/// The services, each in the place of a real one.
struct Sites {
  discord: Site,
  outside: Site,
  pager_duty: Site,
  sentry: Site,
  webhook: Site,
}

impl Sites {
  fn start() -> Self {
    let start = || {
      let site = Site::http();
      // The first message fails, and each answer holds what it should not.
      site.answer([reply(500), reply(200)]);
      site
    };
    Self {
      discord: start(),
      outside: start(),
      pager_duty: start(),
      sentry: start(),
      webhook: start(),
    }
  }

  fn addresses(&self) -> Vec<String> {
    self.all().map(address).into()
  }

  const fn all(&self) -> [&Site; 5] {
    [
      &self.discord,
      &self.outside,
      &self.pager_duty,
      &self.sentry,
      &self.webhook,
    ]
  }

  fn destinations(&self) -> Vec<Item<Destination>> {
    let secret = |text: String| Some(Secret::new(text));
    let marked = leaks::setup().destinations;
    // Only an address of the user can lead to a server of the test. The other two are always the same.
    let destinations = marked.into_iter().map(|item| {
      let service = match item.value().service().clone() {
        Service::Sentry {
          ..
        } => Service::Sentry {
          dsn: secret(format!(
            "http://{}@{}/1",
            Place::SentryKey.mark(),
            address(&self.sentry)
          )),
        },
        Service::Webhook {
          header, ..
        } => Service::Webhook {
          address: secret(marked_address(
            &address(&self.webhook),
            Place::WebhookPassword,
            Place::WebhookPath,
          )),
          header,
        },
        service => service,
      };
      Item::new(item.id(), Destination::new(item.value().name(), service))
    });
    let nowhere = Service::Webhook {
      address: secret(marked_address(
        &format!("{}.invalid", Place::WebhookAddress.mark()),
        Place::WebhookPassword,
        Place::WebhookPath,
      )),
      header: None,
    };
    destinations
      .chain([Item::new(id(9), Destination::new("Nowhere", nowhere))])
      .collect()
  }

  /// Sends the calls for the real services here.
  fn stand_ins(&self) -> String {
    let (discord, pager_duty) = (self.discord.url(), self.pager_duty.url());
    format!("discord.com={discord} events.pagerduty.com={pager_duty}")
  }
}

fn address(site: &Site) -> String {
  format!("127.0.0.1:{}", site.port())
}

fn app(state: &str, is_in_trouble: bool) -> Value {
  json!({
    "action_required": is_in_trouble,
    "latest_app_version": version(Place::NewAppVersion),
    "latest_version": version(Place::NewAppVersion),
    "metadata": { "app_version": version(Place::AppVersion) },
    "name": name(Place::App),
    "state": state,
    "upgrade_available": is_in_trouble,
    "version": version(Place::AppVersion),
  })
}

/// Every mark and every one of these addresses that the end of a text can be the beginning of. Four letters tell one mark
/// from the others.
fn begun(text: &str, addresses: &[String]) -> BTreeSet<String> {
  let marks = Place::ALL.map(|place| (format!("{place:?}"), place.mark()));
  let addresses = addresses.iter().map(|address| (address.clone(), address.clone()));
  let all: Vec<_> = marks.into_iter().chain(addresses).collect();
  let ends = (4..=text.len().min(32))
    .rev()
    .filter_map(|length| text.get(text.len() - length..));
  let begun = ends.map(|end| {
    let those = all.iter().filter(|(_, text)| text.starts_with(end));
    those.map(|(name, _)| name.clone()).collect::<BTreeSet<_>>()
  });
  begun.into_iter().find(|those| !those.is_empty()).unwrap_or_default()
}

/// Checks the fields of each answer, and gives each mark and address in all of them.
fn check_answers(answers: &[Vec<u8>], addresses: &[String]) -> BTreeSet<String> {
  for answer in answers {
    let kind = json(answer)["type"].as_str().unwrap().to_owned();
    check_fields(&kind, answer);
  }
  leaked(&answers.join(&b'\n'), addresses)
}

/// Checks the fields of a message of this kind.
fn check_fields(kind: &str, message: &[u8]) {
  let known = ANSWERS
    .lines()
    .filter_map(|line| line.strip_prefix(kind)?.strip_prefix(' '));
  let listed: Vec<_> = known.chain(["type"]).collect();
  assert_eq!(leaks::unlisted(message, &listed), BTreeSet::new(), "{kind}");
}

/// Checks what `watcher.json` holds beside the setup. The watcher keeps each destination with its messages, so that it
/// can still end them after the user took it away.
fn check_file(contents: &str, addresses: &[String]) {
  let mut contents = json(contents.as_bytes());
  assert!(contents["setup"].take().is_object());
  for place in contents["deliveries"]["places"].as_array_mut().unwrap() {
    assert!(place["service"].take().is_object());
  }
  let leaked = leaked(contents.to_string().as_bytes(), addresses);
  assert_eq!(leaked.difference(&places(&MAY_LEAVE)).count(), 0, "{leaked:?}");
}

/// Checks that a greeting holds nothing but a random number, the version and a proof.
fn check_greeting(greeting: &[u8]) {
  check_fields("greeting", greeting);
  let text = json(greeting)["text"].as_str().unwrap().to_owned();
  let text = json!({ "text": json(text.as_bytes()) }).to_string();
  check_fields("greeting", text.as_bytes());
}

/// Checks that no text is longer than the spec lets it be.
fn check_lengths(bytes: &[u8]) {
  let text = String::from_utf8_lossy(bytes);
  let mark = Place::Disk.mark().len();
  for (letter, count) in [(LONG_NAME, 200), (LONG_VERSION, 50)] {
    let too_long = letter.to_string().repeat(count - mark + 1);
    assert!(!text.contains(&too_long), "{text}");
  }
}

/// Checks all that came to a service: whether each request has the marks that belong there and no other, and what
/// fields it has.
fn check_requests(site: &Site, own: &[Place], header: Option<&str>, addresses: &[String], body: fn(&Received)) {
  let mut own = places(own);
  own.insert(address(site));
  let mut all = BTreeSet::new();
  for request in site.requests() {
    let headers = format!("{:?}", request.headers);
    let parts = [request.path.as_bytes(), headers.as_bytes(), &request.body].join(&b'\n');
    all.extend(leaked(&parts, addresses));
    for (name, _) in &request.headers {
      assert!(
        HEADERS.contains(&name.as_str()) || header.is_some_and(|header| header.contains(name)),
        "{name}"
      );
    }
    check_lengths(&request.body);
    body(&request);
  }
  assert_eq!(&all - &places(&MAY_LEAVE), own);
}

/// Checks the beginning of an answer that the watcher did not finish, and gives each mark and address in it. A watcher
/// that stops leaves a large report where it is, and Mako takes that for the end of the connection. The test waits for
/// every other answer, so nothing but a report can be cut off.
fn check_rest(rest: &str, addresses: &[String], may_see: &BTreeSet<String>) -> BTreeSet<String> {
  const REPORT: &str = r#"{"type":"report","report":"#;
  assert!(rest.starts_with(REPORT) || REPORT.starts_with(rest), "{rest}");
  // The cut can go through a mark or an address. One that Mako may see can begin in the same way.
  let begun = begun(rest, addresses);
  assert!(begun.is_empty() || !begun.is_disjoint(may_see), "{begun:?}: {rest}");
  leaked(rest.as_bytes(), addresses)
}

/// Checks the fields and the marks of each request to a service.
fn check_services(sites: &Sites, all: &[String]) {
  check_requests(&sites.discord, &[Place::DiscordAddress], None, all, |request| {
    let body = json(&request.body);
    assert_eq!(leaks::unlisted(&request.body, &DISCORD), BTreeSet::new());
    for field in body["embeds"][0]["fields"].as_array().unwrap() {
      assert!(CARD.contains(&field["name"].as_str().unwrap()), "{field}");
    }
  });
  check_requests(&sites.pager_duty, &[Place::PagerDutyKey], None, all, |request| {
    assert_eq!(leaks::unlisted(&request.body, &PAGER_DUTY), BTreeSet::new());
  });
  check_requests(
    &sites.sentry,
    &[Place::SentryKey],
    Some("x-sentry-auth"),
    all,
    |request| {
      let lines: Vec<_> = request.body.split(|byte| *byte == b'\n').collect();
      assert_eq!(lines.len(), SENTRY.len());
      for (line, listed) in lines.iter().zip(SENTRY) {
        assert_eq!(leaks::unlisted(line, listed), BTreeSet::new());
      }
    },
  );
  let own = [Place::WebhookHeader, Place::WebhookPassword, Place::WebhookPath];
  check_requests(&sites.webhook, &own, Some("authorization x-token"), all, |request| {
    assert_eq!(leaks::unlisted(&request.body, &WEBHOOK), BTreeSet::new());
  });
  let own = [Place::OutsidePassword, Place::OutsidePath];
  check_requests(&sites.outside, &own, Some("authorization"), all, |request| {
    assert_eq!((request.method.as_str(), request.body.len()), ("GET", 0));
  });
}

fn id(number: u8) -> ItemId {
  format!("{number:016x}").try_into().unwrap()
}

fn json(bytes: &[u8]) -> Value {
  serde_json::from_slice(bytes).unwrap()
}

/// A key as TrueNAS makes them.
fn key() -> String {
  format!("7-{}", Place::TrueNasKey.mark())
}

/// The kinds of the messages with this state that came to a webhook.
fn kinds(site: &Site, state: &str) -> BTreeSet<String> {
  let bodies = site.requests().into_iter().map(|request| json(&request.body));
  let bodies = bodies.filter(|body| body["state"] == state);
  let kinds = bodies.filter_map(|body| Some(body["kind"].as_str()?.to_owned()));
  kinds.collect()
}

/// Every mark and every one of these addresses that is in the bytes.
fn leaked(bytes: &[u8], addresses: &[String]) -> BTreeSet<String> {
  let marks = Place::ALL.map(Place::mark);
  // One search for both, since it reads the bytes in many forms.
  let found = leaks::find_texts(bytes, &[&marks, addresses].concat());
  let named = Place::ALL.into_iter().zip(marks);
  let marks = named
    .filter(|(_, mark)| found.contains(mark))
    .map(|(place, _)| format!("{place:?}"));
  let addresses = addresses.iter().filter(|address| found.contains(*address)).cloned();
  marks.chain(addresses).collect()
}

fn marked_address(host: &str, password: Place, path: Place) -> String {
  let (password, path) = (password.mark(), path.mark());
  format!("http://sam:{password}@{host}/{path}?key={path}")
}

/// A name that is far too long.
fn name(place: Place) -> String {
  place.mark() + &LONG_NAME.to_string().repeat(400)
}

fn places(places: &[Place]) -> BTreeSet<String> {
  places.iter().map(|place| format!("{place:?}")).collect()
}

/// Changes to the setup that the watcher refuses, each for another reason, with marks in them.
fn refused_edits(setup: &Setup) -> Vec<Value> {
  let marked = |at: usize| json!(setup.destinations[at].value());
  let mut taken = marked(1);
  taken["name"] = json!("Nowhere");
  vec![
    json!({ "destination": { "add": taken } }),
    json!({ "destination": { "replace": { "id": id(77), "value": marked(0), "version": 1 } } }),
    json!({ "destination": { "replace": { "id": id(1), "value": marked(0), "version": 7 } } }),
    json!({ "destination": { "remove": { "id": id(1), "rules": [], "version": 1 } } }),
    json!({ "outside": { "add": setup.outside.as_ref().unwrap().value() } }),
  ]
}

/// An answer whose headers and body hold marks.
fn reply(status: u16) -> Reply {
  Reply::status(status)
    .with_header("x-reason", &said())
    .with_body(json!({ "message": said(), "id": said() }).to_string())
}

/// What a host or a service says about something that went wrong.
fn said() -> String {
  leaks::error()
}

/// What the setup of the watcher has, with each secret and each address marked. Every rule sends to every destination.
/// The hosts come from the settings of Mako.
fn setup(sites: &Sites) -> Setup {
  let outside = marked_address(&address(&sites.outside), Place::OutsidePassword, Place::OutsidePath);
  let destinations = sites.destinations();
  let everywhere: Vec<_> = destinations.iter().map(Item::id).collect();
  let mut marked = leaks::setup();
  let latency = Condition::Metric {
    limit: 50.0,
    metric: RuleMetric::Latency,
    minutes: 1,
  };
  marked.rules.push(Item::new(
    id(27),
    Rule::new("Slow link", latency, RuleHosts::Every, Vec::new(), None),
  ));
  let rules = marked.rules.iter().map(|item| {
    let (name, condition) = (item.value().name(), item.value().condition());
    let rule = Rule::new(name, condition, RuleHosts::Every, everywhere.clone(), None);
    Item::new(item.id(), rule)
  });
  let outside = Outside {
    address: Secret::new(outside),
  };
  Setup {
    hosts: Vec::new(),
    outside: Some(Item::new(id(31), outside)),
    rules: rules.collect(),
    destinations,
  }
}

/// The whole lines, and what came after the last of them.
fn split(said: &[u8]) -> (Vec<Vec<u8>>, Vec<u8>) {
  let mut lines: Vec<_> = said.split(|byte| *byte == b'\n').map(<[u8]>::to_vec).collect();
  let rest = lines.pop().unwrap_or_default();
  (lines, rest)
}

/// Puts a program into a folder that stands in for `ssh`, and has every watcher use it. One host sends readings, and
/// the other never lets anyone in.
#[cfg(unix)]
fn ssh(folder: &Path) -> Option<PathBuf> {
  let folder = folder.join("programs");
  std::fs::create_dir(&folder).unwrap();
  let script = include_str!("../../../tests-data/ssh")
    .replace("ERROR", &said())
    .replace("DISK", &name(Place::Disk))
    .replace("INTERFACE", &Place::Interface.mark())
    .replace("PROCESS", &Place::Process.mark())
    .replace("USER", &Place::User.mark());
  let program = folder.join("ssh");
  std::fs::write(&program, script).unwrap();
  std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
  mako_watcher::use_ssh(program);
  Some(folder)
}

#[cfg(not(unix))]
fn ssh(_: &Path) -> Option<PathBuf> {
  None
}

/// The live stats of TrueNAS, with everything that has a limit at this many percent.
fn stats(percent: u64) -> Vec<(&'static str, Value)> {
  let interface = json!({ "received_bytes_rate": 7, "sent_bytes_rate": 3 });
  let memory = json!({ "arc_size": 0, "physical_memory_available": 100 - percent, "physical_memory_total": 100 });
  let pool = json!({ "available": 100 - percent, "total": 100, "used": percent });
  let fields = json!({
    "cpu": { "cpu": { "usage": percent, "temp": percent } },
    "interfaces": { Place::Interface.mark(): interface },
    "memory": memory,
    "pools": { name(Place::Disk): pool },
  });
  vec![("reporting.realtime", fields)]
}

/// What a program hears that does not know the secret of the way: the greeting, and nothing after its question.
async fn stranger(folder: &Path) -> Vec<u8> {
  let place: Value = serde_json::from_slice(&std::fs::read(folder.join("way.json")).unwrap()).unwrap();
  let port = u16::try_from(place["port"].as_u64().unwrap()).unwrap();
  let mut stream = BufReader::new(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
  let random = serde_json::to_vec(&Bytes::<32>::random().unwrap()).unwrap();
  stream.write_all(&[random, b"\n".to_vec()].concat()).await.unwrap();
  let mut greeting = Vec::new();
  stream.read_until(b'\n', &mut greeting).await.unwrap();
  let proof = serde_json::to_value(Bytes::<32>::random().unwrap()).unwrap();
  let question = json!({ "proof": proof, "text": json!({ "type": "follow" }).to_string() });
  stream.write_all(format!("{question}\n").as_bytes()).await.unwrap();
  let mut rest = Vec::new();
  let end = tokio::time::timeout(PATIENCE, stream.read_to_end(&mut rest)).await;
  // The watcher can also end it with an error.
  assert!(end.is_ok(), "the watcher still listens to a stranger");
  assert_eq!(String::from_utf8_lossy(&rest), "");
  greeting
}

/// Waits until the site was told that the alerts of these kinds have this state.
fn until_told(site: &Site, state: &str, is_done: impl Fn(&BTreeSet<String>) -> bool) {
  loop {
    let count = site.requests().len();
    if is_done(&kinds(site, state)) {
      return;
    }
    tokio::task::block_in_place(|| site.wait_for(count + 1));
  }
}

fn version(place: Place) -> String {
  place.mark() + &LONG_VERSION.to_string().repeat(100)
}

/// Writes the setup of the watcher into its folder, as a watcher that ran before would have left it.
fn write_setup(folder: &Path, setup: &Setup) {
  assert_eq!(setup.clone().checked().as_ref(), Ok(setup));
  mako_files::rights::create_folder(folder).unwrap();
  let contents = json!({ "format": 1, "id": "0".repeat(32), "setup": setup });
  mako_files::save(&folder.join(FILE), contents.to_string().as_bytes()).unwrap();
}

mod check_rest {
  use pretty_assertions::assert_eq;

  use super::*;

  const NAS: &str = "127.0.0.1:4100";
  const SERVICE: &str = "127.0.0.1:4200";

  fn check(end: &str) -> BTreeSet<String> {
    let may_see = [NAS.to_owned(), format!("{:?}", Place::App)].into();
    let rest = format!(r#"{{"type":"report","report":{{"watching":{{"a":"{end}"#);
    super::check_rest(&rest, &[NAS.into(), SERVICE.into()], &may_see)
  }

  #[test]
  fn it_finds_what_leaks_before_the_cut_and_at_it() {
    let (app, key) = (Place::App.mark(), Place::TrueNasKey.mark());
    for (end, leaks) in [
      (String::new(), vec![]),
      (format!("{key}\",\"b"), vec![format!("{:?}", Place::TrueNasKey)]),
      (format!("http://{SERVICE}/"), vec![SERVICE.to_owned()]),
      // These may be the beginning of one that Mako may see.
      (app[..7].into(), vec![]),
      (NAS[..11].into(), vec![]),
    ] {
      assert_eq!(check(&end), leaks.into_iter().collect(), "{end}");
    }
  }

  #[test]
  #[should_panic(expected = "{\"TrueNasKey\"}")]
  fn it_refuses_a_key_that_the_cut_goes_through() {
    check(&Place::TrueNasKey.mark()[..5]);
  }

  #[test]
  #[should_panic(expected = "{\"127.0.0.1:4200\"}")]
  fn it_refuses_an_address_that_the_cut_goes_through() {
    check(&SERVICE[..12]);
  }

  #[test]
  #[should_panic(expected = "stopping")]
  fn it_refuses_any_other_answer() {
    super::check_rest(r#"{"type":"stopping"#, &[], &BTreeSet::new());
  }
}

mod split {
  use pretty_assertions::assert_eq;

  use super::*;

  #[test]
  fn it_keeps_apart_what_came_after_the_last_whole_line() {
    let line = |text: &str| text.as_bytes().to_vec();
    for (said, lines, rest) in [
      ("", vec![], ""),
      ("one\ntw", vec![line("one")], "tw"),
      ("one\ntwo\n", vec![line("one"), line("two")], ""),
    ] {
      assert_eq!(split(said.as_bytes()), (lines, line(rest)));
    }
  }
}

/// The parts of the run: before a restart, after it, and with a damaged file.
#[tokio::test(flavor = "multi_thread")]
async fn it_lets_no_secret_and_no_address_out() {
  static LOGGER: Once = Once::new();
  LOGGER.call_once(|| {
    log::set_logger(&Recorder).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
  });
  let root = tempfile::tempdir().unwrap();
  let (folder, settings) = (root.path().join("watcher"), root.path().join("config.toml"));
  let file = folder.join(FILE);
  let (hosts, sites) = (Hosts::start(root.path()).await, Sites::start());
  let keyring = Arc::new(TestKeyring::default());
  hosts.settle(&settings, &keyring);
  let setup = setup(&sites);
  write_setup(&folder, &setup);
  let stand_ins = sites.stand_ins();
  let daemon = Daemon::start(&folder, &settings, &keyring, &stand_ins).await;
  let mako = Mako::start(&folder, &root.path().join("between")).await;
  mako.follow().await;
  // The first test at each service fails or arrives, whichever message comes first there.
  for destination in &setup.destinations {
    mako.test(destination.id()).await;
  }
  mako.test(id(77)).await;
  for edit in refused_edits(&setup) {
    let result = mako.change(json!({ "edit": edit })).await;
    assert!(matches!(result, Some(ChangeResult::Refused(_))), "{result:?}");
  }
  let fate = mako
    .ask(&Question::Fate {
      change: ChangeId::random().unwrap(),
    })
    .await;
  assert!(matches!(fate, Answer::Fate { .. }), "{fate:?}");

  // Nothing can take the place of a folder that holds something.
  let kept = folder.join("kept.json");
  loop {
    std::fs::rename(&file, &kept).unwrap();
    match std::fs::create_dir(&file) {
      // The watcher saved meanwhile, so the newer file has to go too.
      Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
      result => break result.unwrap(),
    }
  }
  std::fs::write(file.join("something"), "").unwrap();
  let add = |name: &str| {
    let rule = Rule::new(name, mako_model::Condition::Update, RuleHosts::Every, Vec::new(), None);
    json!({ "edit": { "rule": { "add": rule } } })
  };
  let refused = mako.change(add("Extra")).await;
  assert_eq!(json!(refused), json!({ "refused": "cannot_write" }));
  std::fs::remove_dir_all(&file).unwrap();
  std::fs::rename(&kept, &file).unwrap();
  let saved = mako.change(add("More")).await;
  assert!(matches!(saved, Some(ChangeResult::Saved(_))), "{saved:?}");

  let everything = [hosts.addresses(), sites.addresses()].concat();

  // A program without the secret learns nothing, also not whether the watcher watches anything.
  let busy = stranger(&folder).await;
  let idle_root = tempfile::tempdir().unwrap();
  let (idle_folder, idle_settings) = (idle_root.path().join("watcher"), idle_root.path().join("config.toml"));
  let idle_keyring = Arc::new(TestKeyring::default());
  let idle = Daemon::start(&idle_folder, &idle_settings, &idle_keyring, "").await;
  let quiet = stranger(&idle_folder).await;
  idle.stop().await;
  for greeting in [&busy, &quiet] {
    check_greeting(greeting.trim_ascii_end());
    assert_eq!(leaked(greeting, &everything), BTreeSet::new());
  }
  let shape = |greeting: &[u8]| {
    let text = json(json(greeting)["text"].as_str().unwrap().as_bytes());
    (greeting.len(), text["version"].clone())
  };
  assert_eq!(shape(&busy), shape(&quiet));

  let mut started: BTreeSet<_> = [
    "app_crashed",
    "app_needs_action",
    "app_update",
    "cpu",
    "cpu_temperature",
    "disk",
    "host_down",
    "latency",
  ]
  .map(str::to_owned)
  .into();
  if hosts.ssh.is_none() {
    // Only the host behind `ssh` answers late.
    started.remove("latency");
  }
  until_told(&sites.webhook, "started", |kinds| *kinds == started);
  check_file(&std::fs::read_to_string(&file).unwrap(), &everything);

  daemon.stop().await;
  // The watcher reads the apps at the start and then every ten seconds.
  hosts.get_app_well();
  let daemon = Daemon::start(&folder, &settings, &keyring, &stand_ins).await;
  mako.follow().await;
  hosts.get_well();
  // An alert about an app or a disk needs five minutes to end by itself, and an alert goes with its rule.
  let rules: Vec<_> = setup.rules.iter().map(Item::id).collect();
  let remove = json!({ "id": id(9), "rules": rules, "version": 1 });
  let removed = mako
    .change(json!({ "edit": { "destination": { "remove": remove } } }))
    .await;
  assert!(matches!(removed, Some(ChangeResult::Saved(_))), "{removed:?}");
  until_told(&sites.webhook, "ended", |kinds| {
    kinds.contains("app_update") && kinds.contains("host_down")
  });
  for rule in [21, 22, 24, 26, 27] {
    // It changed when the destination went.
    let remove = json!({ "id": id(rule), "version": 2 });
    let removed = mako.change(json!({ "edit": { "rule": { "remove": remove } } })).await;
    assert!(matches!(removed, Some(ChangeResult::Saved(_))), "{removed:?}");
  }
  until_told(&sites.webhook, "ended", |kinds| *kinds == started);
  // The others may be a message behind.
  mako.until_all_went_out().await;
  check_file(&std::fs::read_to_string(&file).unwrap(), &everything);

  daemon.stop().await;
  let contents = std::fs::read_to_string(&file).unwrap();
  let damaged = contents.replacen("\"rules\":[", &format!("\"rules\":[\"{}\",", said()), 1);
  assert_ne!(damaged, contents);
  std::fs::write(&file, damaged).unwrap();
  let daemon = Daemon::start(&folder, &settings, &keyring, &stand_ins).await;
  mako.follow().await;
  let damaged = json!({ "type": "report", "report": { "cannot_read": "damaged" } });
  let is_told = until(|| mako.reports().contains(&damaged));
  tokio::time::timeout(PATIENCE, is_told)
    .await
    .expect("no damaged report");
  daemon.stop().await;

  let log = LOG.lock().unwrap().clone();
  assert!(
    log.iter().any(|line| line.contains("the watcher stops")),
    "nothing was logged"
  );
  let leaking: Vec<_> = log
    .iter()
    .filter(|line| !leaked(line.as_bytes(), &everything).is_empty())
    .collect();
  assert_eq!(leaking, Vec::<&String>::new());
  for greeting in mako.greetings() {
    check_greeting(&greeting);
  }
  let rests = mako.rest().await;
  let mut seen = check_answers(&mako.answers(), &everything);
  // The Mako with the secret sees the address of each host, and of a service of the user alone.
  let mut may_see = &places(&MAY_SEE) | &places(&MAY_LEAVE);
  may_see.extend(hosts.addresses());
  may_see.extend([&sites.outside, &sites.sentry, &sites.webhook].map(address));
  for rest in &rests {
    seen.extend(check_rest(rest, &everything, &may_see));
  }
  assert_eq!(&seen - &may_see, BTreeSet::new());
  check_services(&sites, &everything);
}
