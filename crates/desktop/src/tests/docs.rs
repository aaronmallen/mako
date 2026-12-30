//! The docs of a host on its page.

use mako_config::DocsTab;
use mako_model::{Disk, Facts, Inventory, Look, Part, UpdateOrders};
use mako_sources::ProtectedRequests;
use pretty_assertions::assert_eq;
use tokio::sync::mpsc;

use super::*;

const HOUR: i64 = 3_600_000;

/// What the agent of a host says first.
pub(super) fn greeting(looks: Option<bool>, orders: Option<UpdateOrders>) -> Event {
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

/// A host that did these things, in order.
pub(super) fn made(name: &str, source: SourceType, events: &[Event]) -> HostState {
  let mut state = HostState::new(Host::new(name, "box.lan", source).unwrap(), None, Vec::new());
  events.iter().for_each(|event| state.apply(event));
  state
}

pub(super) fn offline() -> Event {
  Event::Disconnected {
    cause: Cause::NoAnswer,
    reason: "No route to host".into(),
    stop: None,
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

fn stage(host: HostState) -> Stage {
  let name = host.host().name().clone();
  let mut stage = Stage::with_size(1200.0, 1000.0, vec![host]);
  stage.open(Screen::Host(name));
  if !stage.read(|mako| mako.docs.is_open()) {
    stage.press(&["d"]);
  }
  stage
}

mod software {
  use mako_model::{Package, Source};
  use pretty_assertions::assert_eq;

  use super::*;

  /// Programs of a Debian host: a few that a person chose and many others.
  fn debian(others: usize) -> Vec<Source<Package>> {
    let chosen = [
      ("curl", "8.11.1-1"),
      ("docker-ce", "5:27.4.1-1~debian.13~trixie"),
      ("Jellyfin", "10.10.3+deb13"),
      ("linux-image-amd64", "6.12.5-1"),
      ("linux-image-amd64", "6.12.6-1"),
      (
        "python3-a-very-long-package-name-for-testing-how-names-wrap",
        "2:8.39-13ubuntu0.22.04.1+really.long.build.tag",
      ),
    ];
    let chosen = chosen.map(|(name, version)| package(name, version, Some(true)));
    let others = (0..others).map(|index| package(&format!("lib{index:04}"), "1.2.3-1", Some(false)));
    let flatpak = vec![package("org.mozilla.firefox", "133.0.3", Some(true))];
    vec![
      Source::new("apt", Part::Read(chosen.into_iter().chain(others).collect())),
      Source::new("Flatpak", Part::Read(flatpak)),
      Source::new("Snap", Part::Missing),
    ]
  }

  fn listed(software: Vec<Source<Package>>) -> HostState {
    let events = [
      Event::Connected("agent".into()),
      greeting(Some(true), None),
      look(software),
    ];
    made("media-box", SourceType::Agent, &events)
  }

  fn look(software: Vec<Source<Package>>) -> Event {
    let inventory = Inventory::default().with_facts(facts()).with_software(software);
    Event::Look(Ok(Box::new(Look::new(mako_model::now() - HOUR, inventory))))
  }

  fn package(name: &str, version: &str, is_chosen: Option<bool>) -> Package {
    Package::new(name, Some(version.into()), is_chosen)
  }

  fn stage(host: HostState) -> Stage {
    let mut stage = super::stage(host);
    stage.press(&["2"]);
    stage
  }

  #[test]
  fn it_keeps_the_place_and_the_search_when_a_new_look_comes() {
    let mut stage = stage(listed(debian(250)));
    stage.click("software-open");
    stage.press(&["pagedown", "pagedown", "pagedown"]);
    let place = |stage: &mut Stage| stage.find("program lib0050 apt".into()).unwrap().bounds();
    let before = place(&mut stage);
    let mut newer = debian(250);
    let mut packages = newer[0].items().read().unwrap().clone();
    packages.retain(|package| package.name() != "curl");
    packages.push(package("lib0002-extra", "1", Some(false)));
    packages.push(package("atop", "1", Some(true)));
    packages.push(package("bat", "1", Some(true)));
    packages.push(package("lib0050", "1.2.4", Some(false)));
    newer[0] = Source::new("apt", Part::Read(packages));
    stage.change_host(0, &look(newer));
    assert_eq!(place(&mut stage).top(), before.top());
    assert_eq!(
      stage.label("program lib0050 apt").unwrap(),
      "lib0050, 1.2.3-1, 1.2.4, apt"
    );
  }

  #[test]
  fn it_lists_what_a_person_chose_and_opens_the_others() {
    let mut stage = stage(listed(debian(250)));
    assert_eq!(stage.label("software-count").unwrap(), "6 you chose, 250 others");
    assert_eq!(stage.label("software-group").unwrap(), "Software you chose, 6 programs");
    let kernel = stage.label("program linux-image-amd64 apt").unwrap();
    assert_eq!(kernel, "linux-image-amd64, 6.12.5-1, 6.12.6-1, apt");
    assert!(stage.shows("program org.mozilla.firefox Flatpak") && !stage.shows("program lib0000 apt"));
    stage.turn_theme(Mode::Dark);
    stage.save("software-dark");
    stage.click("software-open");
    assert!(stage.shows("program lib0000 apt"));
    // Only what is in view is drawn.
    assert!(!stage.shows("program lib0099 apt"));
    stage.press(&["end"]);
    assert!(
      stage.shows("program lib0099 apt") && !stage.shows("program lib0100 apt") && !stage.shows("program curl apt")
    );
    assert_eq!(stage.label("software-more").unwrap(), "Show 100 more of 250");
    stage.click("software-more");
    assert!(stage.shows("program lib0100 apt"));
    stage.press(&["home"]);
    assert!(stage.shows("program curl apt"));
    stage.turn_theme(Mode::Light);
    stage.save("software-light");
    let mut narrow = Stage::with_size(560.0, 1000.0, vec![listed(debian(20))]);
    narrow.open(Screen::Host("media-box".into()));
    narrow.press(&["d", "2"]);
    let row = narrow.find("program curl apt".into()).unwrap().bounds();
    assert!(row.right() <= px(560.0));
    // The top of the page is as wide as its rows.
    assert_eq!(
      narrow.find("software-top".into()).unwrap().bounds().right(),
      row.right()
    );
    narrow.save("software-narrow");
  }

  /// A release build has to do it in half a second. This one is slower, so it gets more.
  #[test]
  fn it_opens_a_long_list_at_once() {
    let mut software = debian(0);
    let many = (0..3000).map(|index| package(&format!("app{index:04}"), "1.0", Some(true)));
    software[0] = Source::new("apt", Part::Read(many.collect()));
    let mut stage = super::stage(listed(software));
    let start = std::time::Instant::now();
    stage.press(&["2"]);
    let took = start.elapsed();
    println!("3,000 programs took {took:?}");
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(stage.shows("program app0000 apt") && !stage.shows("program app0100 apt"));
  }

  #[test]
  fn it_says_why_there_is_no_list() {
    let failed = || Part::Failed("the agent may not run flatpak".into());
    let states = [
      (
        "software-none",
        listed(vec![Source::new("apt", Part::Missing)]),
        "Mako sees no installed software on this host. It reads apt",
      ),
      (
        "software-all-failed",
        listed(vec![Source::new("Flatpak", failed())]),
        "Flatpak could not be read: the agent may not run flatpak. Mako tries again within the hour.",
      ),
      (
        "software-nas",
        made(
          "nas",
          SourceType::TrueNas,
          &[Event::Connected("api".into()), super::look(facts())],
        ),
        "TrueNAS gives no software list. Its apps are on the Live page",
      ),
      (
        "software-never",
        made("nas", SourceType::TrueNas, &[]),
        "Mako has not reached this host yet. It has no software list for it.",
      ),
      (
        "software-first",
        made("box", SourceType::Ssh, &[Event::Connected("ssh".into())]),
        "Mako is taking its first look at this host. The list shows here in a moment.",
      ),
      (
        "software-off",
        made(
          "box",
          SourceType::Agent,
          &[Event::Connected("up".into()), greeting(Some(false), None)],
        ),
        "Docs are turned off on this host. Its agent was started with --no-inventory",
      ),
      (
        "software-old",
        made(
          "box",
          SourceType::Agent,
          &[Event::Connected("up".into()), greeting(None, None)],
        ),
        "This agent is too old for docs. It takes no update order from Mako.",
      ),
    ];
    for (name, host, words) in states {
      let mut stage = stage(host);
      let label = stage.label("no-software").unwrap().replace(".. ", ". ");
      assert!(label.starts_with(words), "{name}: {label}");
      assert!(!stage.shows("software-count"), "{name}");
      stage.save(name);
    }
    let mut stage = stage(made(
      "nas",
      SourceType::TrueNas,
      &[Event::Connected("api".into()), super::look(facts())],
    ));
    stage.click("go-live");
    assert!(!stage.read(|mako| mako.docs.is_open()));
  }

  #[test]
  fn it_searches_both_parts_and_keeps_the_keys_of_mako_out_of_it() {
    let mut stage = stage(listed(debian(250)));
    stage.press(&["/"]);
    stage.write("smoq 1d/");
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host("media-box".into()));
    assert_eq!(
      stage.label("software-missed").unwrap(),
      "Nothing installed here has \"smoq 1d/\" in its name."
    );
    stage.press(&["escape", "f"]);
    stage.write("LIB00");
    assert_eq!(stage.label("software-count").unwrap(), "100 hits, all among the others");
    assert!(stage.shows("program lib0000 apt") && !stage.shows("software-open"));
    stage.save("software-search");
    stage.press(&["escape", "/"]);
    stage.write("L");
    let count = "255 hits, 250 of them among the others";
    assert_eq!(stage.label("software-count").unwrap(), count);
    assert!(!stage.shows("program lib0000 apt"));
    stage.press(&["escape"]);
    assert_eq!(stage.label("software-count").unwrap(), "6 you chose, 250 others");
  }

  #[test]
  fn it_shows_a_list_that_is_old_or_not_whole() {
    let mut old = listed(debian(3));
    old.apply(&offline());
    let mut stage_of_old = stage(old);
    let notice = stage_of_old.label("docs-notice").unwrap();
    assert!(
      notice.starts_with("This host is offline. This list is from the last look, "),
      "{notice}"
    );
    assert!(stage_of_old.shows("program curl apt"));
    let mut partly = debian(3);
    partly[1] = Source::new("Flatpak", Part::Failed("the agent may not run flatpak".into()));
    let mut stage_of_part = stage(listed(partly));
    assert_eq!(
      stage_of_part.label("software-failed").unwrap(),
      "Flatpak could not be read: the agent may not run flatpak. What apt gave is below. Mako tries again within the hour."
    );
    stage_of_part.save("software-part");
    let unsaid = vec![Source::new(
      "rpm",
      Part::Read(vec![package("bash", "5", None), package("zsh", "5", None)]),
    )];
    let mut stage_of_unsaid = stage(listed(unsaid));
    assert_eq!(
      stage_of_unsaid.label("software-group").unwrap(),
      "Installed software, 2 programs"
    );
    assert_eq!(stage_of_unsaid.label("software-count").unwrap(), "2 programs");
    let windows = vec![Source::new(
      "Windows",
      Part::Read(vec![package("7-Zip 24.09 (x64)", "24.09", Some(true))]),
    )];
    let mut stage_of_windows = stage(listed(windows));
    assert_eq!(
      stage_of_windows.label("software-group").unwrap(),
      "Installed programs, 1 program"
    );
    assert!(stage_of_windows.shows("program 7-Zip 24.09 (x64) Installed programs"));
    stage_of_windows.save("software-windows");
  }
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
