//! The docs of a host on its page.

use mako_config::DocsTab;
use mako_model::{Disk, Facts, Inventory, Look, Part, UpdateOrders};
use mako_sources::ProtectedRequests;
use pretty_assertions::assert_eq;
use tokio::sync::mpsc;

use super::*;

const HOUR: i64 = 3_600_000;

/// What the agent of a host says first.
fn greeting(looks: Option<bool>, orders: Option<UpdateOrders>) -> Event {
  Event::Agent {
    changes: mpsc::unbounded_channel().0,
    looks,
    offer: None,
    order: mpsc::unbounded_channel().0,
    orders,
    protected: ProtectedRequests::default(),
    version: "26.12.3".into(),
  }
}

fn facts() -> Facts {
  let disks = [
    ("Samsung PM9A3", 3_840_755_982_336),
    ("Seagate Exos X18", 18_000_207_937_536),
  ];
  let disk = |index: usize| {
    let (name, size) = disks[index % 2];
    Disk::new(name, Some(size))
  };
  Facts::default()
    .with_addresses(Part::Read(vec!["192.0.2.31".into(), "2001:db8::31".into()]))
    .with_computer(Part::Read("Intel NUC11PAHi5".into()))
    .with_cpu(Part::Read("Intel Core i5-1135G7, 8 threads".into()))
    .with_disks(Part::Read((0..6).map(disk).collect()))
    .with_gpus(Part::Missing)
    .with_kernel(Part::Read("6.12.6-amd64".into()))
    .with_memory(Part::Read(16 << 30))
    .with_system(Part::Read("Debian 13 (trixie)".into()))
}

fn look(facts: Facts) -> Event {
  let inventory = Inventory::default().with_facts(facts);
  Event::Look(Ok(Box::new(Look::new(mako_model::now() - HOUR, inventory))))
}

/// A host that did these things, in order.
fn made(name: &str, source: SourceType, events: &[Event]) -> HostState {
  let mut state = HostState::new(Host::new(name, "box.lan", source).unwrap(), None, Vec::new());
  events.iter().for_each(|event| state.apply(event));
  state
}

fn offline() -> Event {
  Event::Disconnected {
    cause: Cause::NoAnswer,
    reason: "No route to host".into(),
    stop: None,
  }
}

fn stage(host: HostState) -> Stage {
  let name = host.host().name().clone();
  let mut stage = Stage::with_size(1200.0, 1000.0, vec![host]);
  stage.open(Screen::Host(name));
  if !stage.read(|mako| mako.docs.is_open()) {
    stage.press(&["d"]);
  }
  stage
}

#[test]
fn it_opens_and_closes_by_key_and_by_pointer_and_remembers_it() {
  let mut hosts = hosts();
  hosts[2].apply(&look(facts()));
  hosts[5].apply(&look(facts()));
  let mut stage = Stage::with_size(1200.0, 1200.0, hosts);
  for name in ["media-box", "laptop"] {
    let host = Host::new(name, "127.0.0.1:1", SourceType::Agent).unwrap();
    stage.monitor.add_host(host, "").unwrap();
  }
  let is_live = |stage: &mut Stage| stage.shows("CPU graph: Total");
  stage.open(Screen::Host("media-box".into()));
  assert!(is_live(&mut stage) && !stage.shows("fact CPU"));
  stage.press(&["d"]);
  assert!(!is_live(&mut stage) && stage.shows("fact CPU"));
  // The keys of the panels do nothing here.
  stage.press(&["1", "5", "b", "f", "r", "n", "/"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host("media-box".into()));
  stage.press(&["d", "d"]);
  assert_eq!(stage.label("fact CPU").unwrap(), "CPU: Intel Core i5-1135G7, 8 threads");
  let shown = |stage: &Stage| {
    let settings = stage.monitor.settings();
    let hosts = settings.hosts().iter();
    hosts
      .map(|host| (host.shows_docs(), host.docs_tab()))
      .collect::<Vec<_>>()
  };
  assert_eq!(shown(&stage), [(true, Some(DocsTab::Notes)), (false, None)]);
  stage.press(&["m"]);
  stage.open(Screen::Host("media-box".into()));
  assert!(stage.shows("fact CPU"));
  stage.click("Live");
  assert!(is_live(&mut stage));
  stage.open(Screen::Host("laptop".into()));
  stage.save("docs-read-button");
  stage.click("read-docs");
  assert!(stage.shows("fact CPU"));
}

#[test]
fn it_shows_the_facts_of_a_host() {
  let host = made(
    "media-box",
    SourceType::Agent,
    &[
      Event::Connected("agent".into()),
      greeting(Some(true), Some(UpdateOrders::Accepted)),
      look(facts()),
    ],
  );
  let mut stage = stage(host);
  let labels = [
    "System",
    "Kernel",
    "Computer",
    "CPU",
    "Memory",
    "Disks",
    "GPUs",
    "Addresses",
  ];
  let shown = labels.map(|label| stage.label(&format!("fact {label}")).is_some());
  assert_eq!(shown, [true, true, true, true, true, true, false, true]);
  assert_eq!(stage.label("fact Memory").unwrap(), "Memory: 16 GiB");
  stage.turn_theme(Mode::Dark);
  stage.save("docs-facts-dark");
  assert_eq!(stage.label("more Disks").unwrap(), "Show all 6");
  stage.click("more Disks");
  assert_eq!(stage.label("more Disks").unwrap(), "Show fewer");
  stage.click("copy 192.0.2.31");
  let copied = stage
    .cx
    .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
  assert_eq!(copied.as_deref(), Some("192.0.2.31"));
  stage.turn_theme(Mode::Light);
  stage.save("docs-facts-light");
  let long = facts()
    .with_cpu(Part::Read(
      "Intel(R) Xeon(R) Platinum 8592+ CPU @ 1.90GHz, 2 sockets, 128 cores, 256 threads".into(),
    ))
    .with_disks(Part::Read(vec![Disk::new(
      "ATA-WDC_WUH722222ALE6L4_2TJ5XR9D-in-enclosure-slot-11-of-the-second-shelf",
      None,
    )]));
  let host = made(
    "nas",
    SourceType::TrueNas,
    &[Event::Connected("api".into()), look(long)],
  );
  let mut narrow = Stage::with_size(560.0, 1000.0, vec![host]);
  narrow.open(Screen::Host("nas".into()));
  narrow.press(&["d"]);
  assert_eq!(narrow.label("fact Version").unwrap(), "Version: Debian 13 (trixie)");
  let panel = narrow.find("fact Disk".into()).unwrap().bounds();
  let name = narrow.find("Disk 0".into()).map(|text| text.bounds());
  assert!(name.is_none_or(|name| name.right() <= panel.right()));
  narrow.save("docs-facts-narrow");
}

#[test]
fn it_says_what_mako_knows_in_each_state() {
  let connected = || Event::Connected("up".into());
  let greets = |looks| greeting(looks, Some(UpdateOrders::Accepted));
  let failed = |reason: &str| Event::Look(Err(reason.into()));
  let stopped = |stop, reason: &str| Event::Disconnected {
    cause: Cause::NoAnswer,
    reason: reason.into(),
    stop: Some(stop),
  };
  let snapshot = || Event::Snapshot(Box::new(Snapshot::default().with_at(mako_model::now())));
  let certificate = || Event::CertificateChanged {
    known: "a".into(),
    presented: "b".into(),
  };
  let partly = facts().with_disks(Part::Failed("lsblk is not installed".into()));
  let blanks = [
    (
      "first",
      vec![connected(), greets(Some(true))],
      "Mako is taking its first look at this host",
    ),
    ("never", vec![], "Mako has not reached this host yet"),
    (
      "none",
      vec![connected(), snapshot(), offline()],
      "Mako has no facts for this host yet",
    ),
    (
      "off",
      vec![connected(), greets(Some(false))],
      "Docs are turned off on this host",
    ),
    ("old", vec![connected(), greets(None)], "This agent is too old for docs"),
    (
      "first-failed",
      vec![connected(), greets(Some(true)), failed("the agent gave up")],
      "The first look failed. the agent gave up. Mako tries again",
    ),
  ];
  for (name, events, words) in blanks {
    let mut stage = stage(made(name, SourceType::Agent, &events));
    let label = stage.label("no-facts").unwrap();
    assert!(label.starts_with(words), "{name}: {label}");
    assert!(!stage.shows("docs-notice"), "{name}");
    stage.save(&format!("docs-{name}"));
  }
  let notices = [
    (
      "offline",
      vec![offline()],
      "This host is offline. These facts are from the last look, ",
    ),
    ("pending", vec![], "Waiting for this host. These facts"),
    (
      "certificate",
      vec![certificate()],
      "This host showed a new certificate, so Mako stopped",
    ),
    (
      "owner",
      vec![stopped(Stop::KeyOwner, "")],
      "Mako stopped talking to this host, because it needs the name",
    ),
    (
      "http",
      vec![stopped(Stop::PlainHttp, "")],
      "Mako stopped talking to this host, because its address starts",
    ),
    (
      "stopped",
      vec![stopped(Stop::Other, "No key")],
      "Mako stopped talking to this host: No key. These facts",
    ),
    (
      "failed",
      vec![connected(), failed("It took too long")],
      "The last look failed: It took too long. Mako tries",
    ),
    (
      "partly",
      vec![connected(), look(partly)],
      "The last look could not read everything. What it",
    ),
  ];
  for (name, events, words) in notices {
    let source = if name == "offline" {
      SourceType::Local
    } else {
      SourceType::Ssh
    };
    let events: Vec<Event> = std::iter::once(look(facts())).chain(events).collect();
    let mut stage = stage(made(name, source, &events));
    let label = stage.label("docs-notice").unwrap();
    assert!(label.starts_with(words), "{name}: {label}");
    assert!(stage.shows("fact CPU"), "{name}");
    let has_problem = stage.label("fact Disks").unwrap() == "Disks: Could not be read: lsblk is not installed.";
    assert_eq!(has_problem, name == "partly");
    stage.save(&format!("docs-{name}"));
  }
  // A pause and a look that worked leave no box.
  let mut stage = stage(made("fine", SourceType::Ssh, &[connected(), look(facts())]));
  assert!(!stage.shows("docs-notice") && stage.read(|mako| mako.paused));
}
