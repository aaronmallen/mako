//! The containers, apps and ports of every host.

use mako_model::{Container, Inventory, Look, Part, Port, Protocol, Reach, Source, UpdateOrders};
use pretty_assertions::assert_eq;

use super::{
  docs::{greeting, made, offline},
  *,
};

const LONG: &str = "ghcr.io/paperless-ngx/paperless-ngx/webserver";

fn agent(name: &str, looks: Option<bool>, after: Vec<Event>) -> HostState {
  let mut events = vec![
    Event::Connected("agent".into()),
    greeting(looks, Some(UpdateOrders::Accepted)),
  ];
  events.extend(after);
  made(name, SourceType::Agent, &events)
}

fn container(name: &str, image: &str, version: &str, ports: &[u16]) -> Container {
  Container::default()
    .with_name(name.into())
    .with_image(Some(image.into()))
    .with_is_running(true)
    .with_ports(ports.iter().map(|port| tcp(*port)).collect())
    .with_version(Some(version.into()))
}

fn count(stage: &mut Stage) -> String {
  stage.label("lookup-count").unwrap()
}

fn find(stage: &mut Stage, words: &str) {
  stage.press(&["escape"]);
  if !words.is_empty() {
    if !stage.is_typing() {
      stage.press(&["/"]);
    }
    stage.write(words);
  }
}

/// Hosts of each kind, and one for each reason to give less.
fn lab() -> Vec<HostState> {
  let sshd = || tcp(22).with_program(Some("sshd".into()));
  let mail = [25, 143, 465, 587, 993, 4190];
  let mut containers = vec![
    container("jellyfin", "jellyfin/jellyfin", "10.10.3", &[8096]),
    container("mailserver", "docker.io/mailserver/docker-mailserver", "14.0.0", &mail),
    container("old-plex", "plexinc/pms-docker", "1.40.0", &[]).with_is_running(false),
    container("paperless", LONG, "2.13.5", &[8000]),
    container("watchtower", "containrrr/watchtower", "", &[])
      .with_digest(Some(format!("sha256:b07e{}19aa", "0".repeat(56))))
      .with_version(None),
  ];
  containers.extend((0..6).map(|index| container(&format!("svc-{index}"), "registry.lan/svc", "1.0", &[9000 + index])));
  let ports = vec![
    sshd(),
    // The same port as that of the container, seen from the host.
    tcp(8096),
    Port::new(631, Protocol::Tcp, Reach::Local).with_program(Some("cupsd".into())),
    Port::new(5355, Protocol::Udp, Reach::Any),
  ];
  let app = Container::default()
    .with_name("immich".into())
    .with_is_running(true)
    .with_ports(vec![tcp(2283)])
    .with_version(Some("1.123.0".into()));
  let frigate = Container::default()
    .with_name("frigate".into())
    .with_description(Some("NVR with object detection".into()))
    .with_is_running(true);
  let nas = Inventory::default()
    .with_apps(Part::Read(vec![app]))
    .with_containers(vec![Source::new("truenas", Part::Read(vec![frigate]))]);
  let known = || look(runs(Part::Missing, vec![sshd()]));
  vec![
    made(
      "nas-01",
      SourceType::TrueNas,
      &[Event::Connected("api".into()), look(nas)],
    ),
    agent("media-box", Some(true), vec![look(runs(Part::Read(containers), ports))]),
    agent(
      "build-01",
      Some(true),
      vec![look(runs(Part::NoAccess("no".into()), vec![sshd()]))],
    ),
    agent("laptop", Some(true), vec![known(), offline()]),
    agent("htpc", Some(false), Vec::new()),
    agent("attic", None, Vec::new()),
    agent("pi", Some(true), Vec::new()),
    made("nas-03", SourceType::TrueNas, &[offline()]),
  ]
}

fn look(inventory: Inventory) -> Event {
  Event::Look(Ok(Box::new(Look::new(mako_model::now() - 60_000, inventory))))
}

fn runs(containers: Part<Vec<Container>>, ports: Vec<Port>) -> Inventory {
  Inventory::default()
    .with_containers(vec![Source::new("docker", containers)])
    .with_ports(Part::Read(ports))
}

fn stage(width: f32, hosts: Vec<HostState>) -> Stage {
  let mut stage = Stage::with_size(width, 1400.0, hosts);
  stage.press(&["u"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Lookup);
  stage
}

fn tcp(number: u16) -> Port {
  Port::new(number, Protocol::Tcp, Reach::Any)
}

#[test]
fn it_finds_names_images_ports_and_hosts() {
  let mut stage = stage(1200.0, lab());
  let blind = " 4 hosts could not be searched: htpc, attic, pi, nas-03.";
  let cases = [
    ("jellyfin", "1 hit on 1 host."),
    ("PMS-Docker", "1 hit on 1 host."),
    ("sshd", "3 hits on 3 hosts."),
    ("22", "3 hits on 3 hosts."),
    ("2283", "1 hit on 1 host."),
    ("99999999", "Nothing matches \"99999999\"."),
    ("nas-01", "2 hits on 1 host."),
    ("zzz", "Nothing matches \"zzz\"."),
  ];
  for (words, said) in cases {
    find(&mut stage, words);
    assert_eq!(count(&mut stage), format!("{said}{blind}"), "{words}");
  }
  find(&mut stage, "sshd");
  stage.click("lookup By port");
  stage.save("lookup-search");
  assert!(stage.shows("build-01 port 22/tcp") && !stage.shows("lookup host build-01"));
  // New data changes neither the search nor the row in use.
  stage.press(&["down", "down"]);
  let current = |stage: &mut Stage| stage.read(|mako| mako.lookup.current());
  let before = current(&mut stage);
  assert!(before.is_some());
  let mako = stage.mako.clone();
  stage.cx.update(|cx| {
    mako.update(cx, |mako, cx| {
      let more = runs(
        Part::Read(vec![container("new", "sshd-tools", "1", &[])]),
        vec![tcp(22)],
      );
      mako.hosts[0].apply(&look(more));
      cx.notify();
    });
  });
  stage.draw();
  assert_eq!(current(&mut stage), before);
  assert!(
    count(&mut stage).starts_with("4 hits on 4 hosts."),
    "{}",
    count(&mut stage)
  );
  stage.press(&["enter"]);
  let Screen::Host(host) = stage.read(|mako| mako.screen.clone()) else {
    panic!("it opened no host");
  };
  assert!(before.unwrap().starts_with(&host));
  assert!(stage.read(|mako| mako.docs.is_open()));
}

#[test]
fn it_fits_a_narrow_window() {
  let mut stage = stage(560.0, lab());
  for id in ["media-box container mailserver", "lookup host media-box", "Help"] {
    let bounds = stage.find(id.into()).unwrap().bounds();
    assert!(bounds.right() <= px(560.0), "{id}");
  }
  stage.turn_theme(Mode::Light);
  stage.save("lookup-narrow");
}

#[test]
fn it_fits_the_filters_and_notices_at_both_text_sizes() {
  let mut stage = stage(560.0, lab());
  stage.click("lookup-why");
  for width in [560.0, 1360.0] {
    stage.resize(width, 1750.0);
    for (font, plain) in [(crate::widget::PIXEL_FONT, false), (crate::widget::TEXT_FONT, true)] {
      for scale in [0.85, 1.5] {
        stage.fit_text(font, plain, scale);
        let notice = stage.area("lookup-less");
        let title = stage.area("lookup-less-title");
        assert!(title.right() <= notice.right());
        if plain && width == 1360.0 {
          let expected = 20.0 * 0.8 * 1.4 * scale;
          assert!((f32::from(title.size.height) - expected).abs() <= 1.0, "{title:?}");
        }
        for id in [
          "lookup Containers and apps",
          "lookup By name",
          "lookup-why",
          "lookup-count",
          "lookup-less",
        ] {
          let bounds = stage.area(id);
          assert!(
            bounds.left() >= px(24.0) && bounds.right() <= px(width - 24.0),
            "{id}: {bounds:?}"
          );
        }
        stage.capture(&format!("lookup-{width}-{plain}-{scale}"));
      }
    }
  }
}

#[test]
fn it_keeps_the_first_row_when_text_grows() {
  let mut stage = stage(560.0, lab());
  stage.resize(560.0, 500.0);
  stage.press(&["down"; 8]);
  let first = |stage: &mut Stage| stage.read(|mako| mako.lookup.state().logical_scroll_top().item_ix);
  let row = first(&mut stage);
  assert!(row > 0);
  stage.scale_text(1.5);
  assert_eq!(first(&mut stage), row);
}

#[test]
fn it_lists_what_runs_on_each_host() {
  let mut stage = stage(1200.0, lab());
  assert_eq!(
    count(&mut stage),
    "13 containers and apps and 20 open ports on 4 hosts."
  );
  let said = stage.label("media-box container jellyfin").unwrap();
  assert_eq!(
    said,
    "Container jellyfin, jellyfin/jellyfin 10.10.3, ports 8096/tcp, on media-box. Opens the docs of media-box."
  );
  let stopped = stage.label("media-box container old-plex");
  assert_eq!(stopped, None, "it is behind the button");
  let head = stage.label("lookup host media-box").unwrap();
  assert_eq!(head, "media-box, 11 containers or apps, 17 ports. ");
  stage.click("lookup-why");
  stage.turn_theme(Mode::Dark);
  stage.save("lookup-dark");
  let whys = [
    ("build-01", "The agent may not read Docker"),
    ("laptop", "Offline. Its list is from the last look, today at "),
    ("htpc", "Docs are turned off on this host"),
    ("attic", "The agent is too old for docs."),
    ("nas-03", "Mako has never reached this host"),
  ];
  for (host, why) in whys {
    let said = stage.label(&format!("less {host}")).unwrap();
    assert!(said.starts_with(&format!("{host}: {why}")), "{said}");
  }
  assert!(stage.shows("docker build-01"));
  assert_eq!(
    stage.label("lookup-less").unwrap(),
    "5 hosts give less than a full list."
  );
  stage.click("lookup-why");
  stage.click("lookup more media-box");
  let digest = stage.label("media-box container watchtower").unwrap();
  assert!(
    digest.contains("containrrr/watchtower sha256:b07e…19aa, no ports"),
    "{digest}"
  );
  let stopped = stage.label("media-box container old-plex").unwrap();
  assert!(stopped.starts_with("Container old-plex, stopped, "), "{stopped}");
  // The port of a container is no second row.
  assert!(!stage.shows("media-box port 8096/tcp"));
  let unknown = stage.label("media-box port 5355/udp").unwrap();
  assert!(
    unknown.starts_with("Port 5355/udp, program not known, on media-box."),
    "{unknown}"
  );
  let nas = stage.label("nas-01 container frigate").unwrap();
  assert!(
    nas.contains("NVR with object detection. TrueNAS gives no image and no version"),
    "{nas}"
  );
}

#[test]
fn it_narrows_to_a_kind_and_to_one_host() {
  let mut stage = stage(1200.0, lab());
  stage.click("lookup Ports");
  assert_eq!(
    count(&mut stage),
    "10 containers and apps and 20 open ports on 4 hosts."
  );
  stage.click("lookup Containers and apps");
  assert_eq!(
    count(&mut stage),
    "13 containers and apps and 15 open ports on 2 hosts."
  );
  stage.open(Screen::Host("media-box".into()));
  stage.press(&["d", "2"]);
  stage.press(&["end"]);
  stage.save("lookup-foot");
  stage.click("software-lookup");
  assert_eq!(count(&mut stage), "11 containers and apps and 14 open ports on 1 host.");
  assert!(stage.shows("lookup-widen") && !stage.shows("lookup host build-01"));
  // While somebody types, no key of Mako acts.
  stage.write("somqdebfnr123456/?+-= u");
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Lookup);
  stage.press(&["escape"]);
  stage.click("lookup-widen");
  assert!(stage.shows("lookup host build-01"));
}

#[test]
fn it_says_why_mako_stopped_a_host() {
  let no_key = mako_sources::Error::MissingKey.to_string();
  let stops = [
    (
      "owner",
      Stop::KeyOwner,
      "no owner",
      "Stopped by Mako, which needs the name of the account that owns its key. Add it on Servers.",
    ),
    (
      "http",
      Stop::PlainHttp,
      "http",
      "Stopped by Mako, because its address starts with http://. Change it on Servers.",
    ),
    (
      "refused",
      Stop::Other,
      "TrueNAS refused this key",
      "Mako stopped talking to this host: TrueNAS refused this key.",
    ),
    (
      "no-key",
      Stop::Other,
      &no_key,
      "Mako has no key for it yet. Give it one on Servers.",
    ),
  ];
  for has_list in [true, false] {
    let hosts = stops.map(|(name, stop, reason, _)| {
      let stopped = Event::Disconnected {
        cause: Cause::NoAnswer,
        reason: reason.into(),
        stop: Some(stop),
      };
      let known = has_list.then(|| look(runs(Part::Missing, vec![tcp(22)])));
      let events: Vec<Event> = known.into_iter().chain([stopped]).collect();
      made(name, SourceType::TrueNas, &events)
    });
    let mut stage = stage(1200.0, hosts.into());
    if !stage.shows("less owner") {
      stage.click("lookup-why");
    }
    stage.save(if has_list {
      "lookup-stopped"
    } else {
      "lookup-stopped-blind"
    });
    for (name, _, _, why) in stops {
      let said = stage.label(&format!("less {name}")).unwrap();
      let end = if has_list {
        "Its list is from the last look, today at "
      } else {
        "It has no list yet."
      };
      assert!(said.starts_with(&format!("{name}: {why} {end}")), "{said}");
    }
  }
}

#[test]
fn it_says_why_there_is_no_list() {
  let mut none = stage(1200.0, Vec::new());
  assert!(none.label("lookup-empty").unwrap().starts_with("No hosts yet. "));
  none.save("lookup-none");
  let mut first = stage(1200.0, vec![agent("pi", Some(true), Vec::new())]);
  assert!(
    first
      .label("lookup-empty")
      .unwrap()
      .starts_with("The first look is under way on every host. ")
  );
  let nothing = look(runs(Part::Missing, Vec::new()));
  let mut nothing = stage(1200.0, vec![agent("pi", Some(true), vec![nothing])]);
  assert_eq!(
    nothing.label("lookup-empty").unwrap(),
    "No containers and no open ports. Mako looked at 1 host and found none. That is not an error."
  );
}
