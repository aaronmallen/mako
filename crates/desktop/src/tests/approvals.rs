use gpui_kit::Role;
use mako_config::{File, LeftApproval, LeftReason, Redraw};
use mako_model::{ApprovalId, Bytes, KnownAgent, Offer, UpdateOrders, UpdateState};
use mako_monitor::Approval;
use mako_sources::{Approval as Heard, KeyMissing, ProtectedRequests, agent_stand_in::StandIn as Agent};
use pretty_assertions::assert_eq;
use tokio::{runtime::Runtime, sync::mpsc};

use super::*;

pub const LONG_NAME: &str = "the-long-named-render-node-in-the-rack-by-the-window-number-seven";
const LONG_REASON: &str = "org.freedesktop.Secret.Error.IsLocked: Cannot get secret of a locked object \
  /org/freedesktop/secrets/collection/login/42 after 3 tries over 15 seconds";
pub const OFFERED: Option<Offer> = Some(Offer::Offered);
const OLD: &str = "26.11.0";
pub const VERSION: &str = "27.1.0";

/// Mako with one host that a test agent approved.
pub struct Lab {
  pub agent: Agent,
  pub stage: Stage,
  pub runtime: Runtime,
}

impl Lab {
  /// A host whose agent has approved this Mako or not.
  pub fn with(is_approved: bool) -> Self {
    let runtime = Runtime::new().unwrap();
    let agent = runtime.block_on(Agent::start(VERSION, Some(UpdateOrders::Accepted)));
    agent.script().offer = OFFERED;
    let mut stage = Stage::with_size(1360.0, 1700.0, Vec::new());
    stage.cx.allow_parking();
    let key = mako_config::make_key(&*stage.keyring).unwrap();
    let known = is_approved.then(|| agent.approve(key.public()));
    let host = Host::new("box", &agent.address, SourceType::Agent).unwrap();
    stage.monitor.add_host(host.with_approval(known), "").unwrap();
    stage.wait("not approved", |stage| {
      let mako = stage.mako.clone();
      stage.cx.update(|cx| mako.update(cx, |mako, cx| mako.refresh(cx)));
      stage.draw();
      stage.read(|mako| {
        let host = &mako.hosts[0];
        let approval = if is_approved {
          Approval::Approved
        } else {
          Approval::Never
        };
        host.approval() == Some(approval) && host.snapshot().is_some()
      })
    });
    stage.press(&["s"]);
    Self {
      agent,
      stage,
      runtime,
    }
  }

  fn new() -> Self {
    Self::with(true)
  }

  /// Adds a host whose agent has not approved this Mako, and gives that agent.
  pub fn agent_named(&mut self, name: &str) -> Agent {
    let agent = self
      .runtime
      .block_on(Agent::start(VERSION, Some(UpdateOrders::Accepted)));
    agent.script().offer = OFFERED;
    let host = Host::new(name, &agent.address, SourceType::Agent).unwrap();
    self.stage.monitor.add_host(host, "").unwrap();
    self.stage.wait("the agent offers nothing", |stage| {
      let mako = stage.mako.clone();
      stage.cx.update(|cx| mako.update(cx, |mako, cx| mako.refresh(cx)));
      stage.draw();
      stage.read(|mako| mako.hosts[1].offering() == mako_monitor::Offering::Offered)
    });
    agent
  }

  /// Lets time pass as the window sees it until the line of the host reads like this.
  pub fn until_line(&mut self, title: &str) {
    self.stage.wait(title, |stage| {
      stage.cx.advance_clock(Duration::from_millis(500));
      stage.draw();
      stage.line("box") == Some(line("box", title))
    });
  }
}

impl Stage {
  /// The words of each notice about an approval, and the line about one that Mako tells an agent about.
  pub fn approval_notices(&mut self) -> Vec<String> {
    let ids = ["approval-notice", "telling"].map(|id| (0..9).map(move |at| format!("{id}-{at}")));
    ids.into_iter().flatten().filter_map(|id| self.label(&id)).collect()
  }

  /// The words of the box of a host.
  pub fn details(&mut self, place: &str, name: &str) -> Option<String> {
    let details = self.find(format!("{place}: approval {name}"))?;
    assert_eq!(details.role(), Some(Role::Status));
    details.label().map(ToOwned::to_owned)
  }

  pub fn line(&mut self, name: &str) -> Option<String> {
    self.label(&format!("approval line {name}"))
  }
}

/// A connected agent that greeted Mako with this version and offer, and then said this.
pub fn agent(name: &str, is_approved: bool, version: &str, offer: Option<Offer>, events: &[Event]) -> HostState {
  let state = host(name, SourceType::Agent, Gem::Green, 24.0, &Snapshot::default());
  let host = state.host().clone().with_approval(is_approved.then(known));
  let mut state = HostState::new(host, None, Vec::new());
  state.apply(&Event::Agent {
    changes: mpsc::unbounded_channel().0,
    guards: false,
    looks: None,
    offer,
    order: mpsc::unbounded_channel().0,
    orders: Some(UpdateOrders::Accepted),
    protected: ProtectedRequests::default(),
    version: version.into(),
  });
  state.apply(&Event::Connected(format!("agent {version} · pushes every 1s")));
  state.apply(&Event::Snapshot(Box::new(
    Snapshot::default().with_at(mako_model::now()),
  )));
  events.iter().for_each(|event| state.apply(event));
  state
}

pub fn certificate_changed() -> Event {
  Event::Approval(Heard::CertificateChanged {
    known: "71".repeat(32),
    presented: "c3".repeat(32),
  })
}

pub fn id() -> ApprovalId {
  "3fa9c21e".parse().unwrap()
}

pub fn left(host: &str, id: &str, why: LeftReason) -> LeftApproval {
  LeftApproval {
    address: format!("{host}.lan"),
    certificate: None,
    host: host.into(),
    id: id.parse().unwrap(),
    key: None,
    why,
  }
}

pub fn line(name: &str, title: &str) -> String {
  format!("Approval of {name}: {} Shows the details.", ended(title))
}

/// A title as a sentence of its own.
fn ended(title: &str) -> String {
  let stop = if title.ends_with('…') { "" } else { "." };
  format!("{title}{stop}")
}

fn known() -> KnownAgent {
  KnownAgent {
    certificate: Bytes::from([1; 32]),
    id: id(),
    key: Bytes::from([2; 32]),
  }
}

fn samples() -> Vec<HostState> {
  let heard = |heard: Heard| [Event::Approval(heard)];
  let missing = |why: KeyMissing| [Event::Approval(Heard::KeyMissing(why))];
  let gone = Event::Disconnected {
    cause: Cause::NoAnswer,
    reason: "No route to host".into(),
    stop: None,
  };
  let updating = Event::Update(mako_model::Update {
    attempt: 1,
    state: UpdateState::Installing,
  });
  let approved = Event::Approval(Heard::Approved(id()));
  let lost = |name: &str, events: &[Event]| agent(name, true, VERSION, OFFERED, events);
  vec![
    agent("ready", false, VERSION, OFFERED, &[]),
    agent("too-old", false, OLD, None, &[]),
    lost("approved", std::slice::from_ref(&approved)),
    lost("just-connected", &[]),
    lost("approved-away", &[approved.clone(), gone]),
    lost("updating", &[approved.clone(), updating]),
    agent("with-update", true, "26.12.2", OFFERED, std::slice::from_ref(&approved)),
    lost("cert", &[certificate_changed()]),
    lost("unlisted", &heard(Heard::NotApproved)),
    lost("key-gone", &missing(KeyMissing::None)),
    lost("other-key", &missing(KeyMissing::Other)),
    lost("key-damaged", &missing(KeyMissing::Damaged)),
    agent("went-back", true, OLD, None, &heard(Heard::OldAgent)),
    lost("no-offer", &heard(Heard::NotOffered)),
    agent("cert-and-old", true, OLD, None, &[certificate_changed()]),
    agent(
      "cert-no-offer",
      true,
      VERSION,
      Some(Offer::Unavailable),
      &[certificate_changed()],
    ),
    lost(LONG_NAME, &missing(KeyMissing::Locked(LONG_REASON.into()))),
    host("nas", SourceType::TrueNas, Gem::Blue, 38.0, &Snapshot::default()),
    host("pi", SourceType::Ssh, Gem::Teal, 38.0, &Snapshot::default()),
    host("desk", SourceType::Local, Gem::Gold, 38.0, &Snapshot::default()),
  ]
}

fn stage(width: f32) -> Stage {
  let mut stage = Stage::with_size(width, 5200.0, samples());
  let mako = stage.mako.clone();
  stage.cx.update(|cx| {
    mako.update(cx, |mako, cx| {
      mako.updates.set_newest(Some(VERSION));
      cx.notify();
    });
  });
  stage.press(&["s"]);
  stage
}

#[test]
fn it_asks_before_it_forgets_a_lost_approval() {
  let mut lab = Lab::new();
  lab.agent.take_back();
  lab.until_line("This host no longer lists this Mako");
  let forget = "servers: forget box";
  assert_eq!(lab.stage.label(forget).unwrap(), "Forget it, box");
  lab.stage.press(&["tab"]);
  lab.stage.click(forget);
  assert_eq!(lab.stage.label(forget).unwrap(), "Confirm: forget it, box");
  let question = "Forget this approval? Mako drops what it knows about it, and this warning goes away.";
  assert!(lab.stage.details("servers", "box").unwrap().contains(question));
  lab.stage.save("approval-forget");

  // It goes away when the approval stands in another way, and the next press asks anew.
  lab.agent.change_certificate();
  lab.agent.hang_up();
  lab.until_line("Approval on hold: the certificate changed");
  assert!(!lab.stage.details("servers", "box").unwrap().contains("Forget this"));
  assert_eq!(lab.stage.label(forget).unwrap(), "Forget it, box");

  let path = lab.stage.folder.path().join("config.toml");
  let settings = std::fs::read(&path).unwrap();
  std::fs::remove_file(&path).unwrap();
  std::fs::create_dir(&path).unwrap();
  lab.stage.click(forget);
  lab.stage.click(forget);
  lab.stage.wait("no reason", |stage| {
    let details = stage.details("servers", "box").unwrap();
    details.ends_with("Mako could not save that: its config file may not be written. The approval still shows as lost.")
  });
  assert!(lab.stage.monitor.settings().hosts()[0].approval().is_some());

  std::fs::remove_dir(&path).unwrap();
  std::fs::write(&path, settings).unwrap();
  lab.stage.click(forget);
  lab.stage.click(forget);
  lab.until_line("Not approved");
  assert_eq!(lab.stage.details("servers", "box"), None);
  assert!(!lab.stage.shows("approval lost box"));
  assert_eq!(lab.stage.monitor.settings().hosts()[0].approval(), None);
}

#[test]
fn it_keeps_the_box_in_view_in_a_narrow_window() {
  let mut stage = stage(560.0);
  let edges = |stage: &mut Stage| {
    let bounds = stage.find("servers: approval cert".into()).unwrap().bounds();
    (bounds.left(), bounds.right())
  };
  let before = edges(&mut stage);
  assert!(before.0 >= px(24.0) && before.1 <= px(560.0 - 24.0), "{before:?}");
  stage.save("approvals-narrow");
  let over = stage.center("servers: approval cert".into());
  stage.send(gpui_kit::PlatformInput::Scroll(gpui_kit::ScrollEvent {
    delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(-300.0), px(0.0))),
    position: over,
    ..Default::default()
  }));
  assert_eq!(edges(&mut stage), before);
  let line = stage.find("approval line cert".into()).unwrap();
  let after_wheel = line.bounds().right();
  assert!(after_wheel < px(560.0));
  stage.resize(560.0, 7000.0);
  let bar = stage.area("servers-bar");
  stage.press_at(bar.origin + gpui_kit::point(px(4.0), px(8.0)));
  assert!(stage.area("approval line cert").right() > after_wheel);
  assert_eq!(edges(&mut stage), before);
  stage.press_at(bar.bottom_right() - gpui_kit::point(px(4.0), px(8.0)));
  assert!(stage.area("approval line cert").right() <= after_wheel);
  assert_eq!(edges(&mut stage), before);
  stage.turn_theme(Mode::Light);
  stage.save("approvals-narrow-scrolled");
}

#[test]
fn it_moves_the_keyboard_to_the_line_when_the_box_goes() {
  let mut lab = Lab::new();
  lab.agent.take_back();
  lab.until_line("This host no longer lists this Mako");
  // "Forget it" is the last control of the page.
  lab.stage.press(&["shift-tab"]);
  lab.stage.press(&["enter"]);
  assert_eq!(
    lab.stage.label("servers: forget box").unwrap(),
    "Confirm: forget it, box"
  );
  lab.stage.press(&["enter"]);
  lab.until_line("Not approved");
  assert_eq!(
    lab.stage.find("approval line box".into()).unwrap().focused(),
    Some(true)
  );
  lab.stage.press(&["enter"]);
  // Mako connects anew without the approval.
  lab.stage.wait("no words", |stage| {
    stage.cx.advance_clock(Duration::from_millis(500));
    stage.draw();
    let details = stage.details("servers", "box").unwrap();
    details.starts_with("Approval of box: Not approved. This agent shows everything")
  });
}

#[test]
fn it_opens_and_closes_the_box() {
  let mut stage = stage(1360.0);
  for (name, is_open) in [("approved", false), ("cert", true)] {
    for expected in [is_open, !is_open, is_open] {
      assert_eq!(stage.details("servers", name).is_some(), expected, "{name}");
      let id = format!("approval line {name}");
      assert_eq!(stage.find(id.clone()).unwrap().expanded(), Some(expected));
      stage.click(SharedString::from(id));
    }
  }
  // Both lines of a lost approval do the same.
  stage.click("approval lost unlisted");
  assert_eq!(stage.details("servers", "unlisted"), None);
}

#[test]
fn it_says_when_the_tls_of_a_connection_is_too_old() {
  let old = || Event::Approval(Heard::OldTls);
  let hosts = vec![
    agent("new", false, VERSION, OFFERED, &[old()]),
    agent("known", true, VERSION, OFFERED, &[old()]),
    agent("cert", true, VERSION, OFFERED, &[certificate_changed(), old()]),
    agent(
      "no-offer",
      true,
      VERSION,
      Some(Offer::Unavailable),
      &[Event::Approval(Heard::NotOffered)],
    ),
  ];
  let mut stage = Stage::with_size(1360.0, 2400.0, hosts);
  stage.press(&["s"]);
  stage.click("approval line new");
  let why = "Approval needs TLS 1.3, and this connection uses an older version.";
  let folder = "Two agents share one folder";
  for (name, title) in [
    ("new", "Not approved"),
    ("known", "This connection is too old for approval"),
    ("cert", "Approval on hold: the certificate changed"),
  ] {
    assert_eq!(stage.line(name), Some(line(name, title)));
    let words = stage.details("servers", name).unwrap();
    assert!(words.contains(why) && !words.contains(folder), "{words}");
    let ask = stage.find(format!("servers: ask {name}"));
    assert!(ask.is_none_or(|ask| ask.disabled() == Some(true)), "{name}");
  }
  let words = stage.details("servers", "no-offer").unwrap();
  assert!(words.contains(folder) && !words.contains(why), "{words}");
  stage.save("approvals-old-tls");
}

#[test]
fn it_says_how_each_approval_stands() {
  let mut stage = stage(1360.0);
  let hold = |more: &str| {
    format!(
      "Mako sends this agent nothing that needs approval, takes no docs from it, and does not tell it who it is. The \
       basics still show. Saved: SHA-256 71:71:71:…:71:71. Now: SHA-256 c3:c3:c3:…:c3:c3. {more}"
    )
  };
  let others = format!(
    "14 other hosts that approved this Mako then need a new approval too: approved, just-connected, approved-away, \
     updating, with-update, cert, unlisted, key-gone, other-key, went-back, no-offer, cert-and-old, cert-no-offer, \
     {LONG_NAME}."
  );
  let changed = "Approval on hold: the certificate changed";
  let revoke = "run on the host: mako-agent revoke 3fa9c21e";
  let open = "This agent shows everything to anyone on its network until it is updated. From then on it needs your \
              approval to show this Mako more than the basics. You can approve it now.";
  let away = "Mako checks again once it reaches this host. ID 3fa9c21e.";
  let expected: [(&str, bool, &str, String); 17] = [
    ("ready", false, "Not approved", open.into()),
    (
      "too-old",
      false,
      "Not approved",
      "This agent is too old for approval. Update the agent first. “Update” is in this row.".into(),
    ),
    (
      "approved",
      false,
      "Approved",
      "This host approved this Mako. ID 3fa9c21e.".into(),
    ),
    (
      "just-connected",
      false,
      "Approval: checking…",
      "Mako just connected and has not heard yet whether the approval holds.".into(),
    ),
    ("approved-away", false, "Approved when last connected", away.into()),
    ("updating", false, "Approved when last connected", away.into()),
    (
      "with-update",
      false,
      "Approved",
      "This host approved this Mako. ID 3fa9c21e.".into(),
    ),
    ("cert", true, changed, hold(
        "If the agent was installed again with an empty folder, this is expected. If not, another computer may answer \
         at this address. Find out which, then ask again.",
      )),
    (
      "unlisted",
      true,
      "This host no longer lists this Mako",
      "The approval was taken back at the host, or the host lost its list. Mako cannot tell which. Ask again if \
       you still want it."
        .into(),
    ),
    (
      "key-gone",
      true,
      "Mako’s key is gone from the keyring",
      "Without it Mako cannot show this host who it is. The host may still list the old approval. Asking again \
       makes a new key. To see and take back the old one, run on the host: mako-agent approvals. mako-agent revoke 3fa9c21e"
        .into(),
    ),
    (
      "other-key",
      true,
      "Mako has another key now",
      format!(
        "This host approved the key that Mako had before, so it does not know this Mako now. Ask again to change that. \
         The host may still list the old approval. To take it back, {revoke}"
      ),
    ),
    (
      "key-damaged",
      true,
      "Mako’s key in the keyring is damaged",
      format!("Mako cannot read its entry in the keyring. Asking again replaces the key on purpose. {others}"),
    ),
    (
      "went-back",
      true,
      "This agent is too old for approval now",
      "It went back to 26.11.0, which knows no approval. Update the agent first. “Update” is in this row.".into(),
    ),
    (
      "no-offer",
      true,
      "This agent cannot offer approval now",
      "Two agents share one folder, or others can write to that folder. The log of the agent on the host has the \
       reason."
        .into(),
    ),
    (
      "cert-and-old",
      true,
      changed,
      hold(
        "Find out why the certificate changed before you ask again. This agent is also too old for approval \
         (26.11.0). Asking again has to wait for its update.",
      ),
    ),
    (
      "cert-no-offer",
      true,
      changed,
      hold(
        "Find out why the certificate changed before you ask again. This agent also cannot offer approval now. Asking \
         again has to wait until it can.",
      ),
    ),
    (
      LONG_NAME,
      true,
      "The keyring is locked",
      format!(
        "Mako keeps its key there, so it cannot show this host who it is. The approval may be fine. Unlock the \
         keyring, and Mako finds the key at its next connection. The keyring says: “{LONG_REASON}”"
      ),
    ),
  ];
  let stays = |name: &str| {
    let why = match name {
      "approved-away" => "the host is offline",
      "updating" => "its agent updates now",
      "cert" | "cert-and-old" | "cert-no-offer" => "its certificate changed",
      "key-damaged" => "Mako’s key is damaged",
      "went-back" => "the agent is too old",
      "no-offer" => "the agent cannot offer approval now",
      LONG_NAME => "the keyring is locked",
      _ => return String::new(),
    };
    format!(" Mako cannot give this approval up from here, since {why}. To end it, {revoke}")
  };
  for (name, is_lost, title, words) in &expected {
    assert_eq!(stage.line(name), Some(line(name, title)), "{name}");
    let warning = stage.label(&format!("approval lost {name}"));
    assert_eq!(warning, is_lost.then(|| line(name, title)), "{name}");
    if !is_lost {
      stage.click(SharedString::from(format!("approval line {name}")));
    }
    let details = stage.details("servers", name).unwrap();
    let stays = stays(name);
    assert_eq!(details, format!("Approval of {name}: {} {words}{stays}", ended(title)));
    let can_give_up = stage.find(format!("servers: give-up {name}")).is_some();
    assert_eq!(can_give_up, ["approved", "with-update"].contains(name), "{name}");
    let can_forget = stage.label(&format!("servers: forget {name}")).is_some();
    assert_eq!(can_forget, *is_lost && *name != LONG_NAME, "{name}");
    let ask = stage.find(format!("servers: ask {name}"));
    let ask = ask.map(|ask| (ask.label().unwrap().to_owned(), ask.disabled().unwrap_or_default()));
    let (label, is_off) = match *name {
      "ready" => ("Ask for approval", false),
      "cert" | "unlisted" | "key-gone" | "other-key" => ("Ask again", false),
      "cert-and-old" | "cert-no-offer" => ("Ask again", true),
      "key-damaged" => ("Replace the key and ask again", false),
      _ => ("", false),
    };
    let expected = (!label.is_empty()).then(|| (format!("{label}, {name}"), is_off));
    assert_eq!(ask, expected, "{name}");
  }
  stage.turn_theme(Mode::Dark);
  stage.save("approvals-dark");
  stage.turn_theme(Mode::Light);
  stage.save("approvals-light");
  for name in ["nas", "pi", "desk"] {
    assert_eq!((stage.line(name), stage.details("servers", name)), (None, None));
  }

  for (name, is_lost, title, words) in &expected {
    stage.open(Screen::Host((*name).into()));
    let words = words.replace("“Update” is in this row", "The Update button is on this page");
    let details = format!("Approval of {name}: {title}. {words}{}", stays(name));
    assert_eq!(stage.details("host", name), is_lost.then_some(details), "{name}");
    if matches!(*name, "cert" | "went-back" | LONG_NAME) {
      stage.save(&format!("approval-page-{name}"));
    }
  }
  stage.open(Screen::Overview);
  assert!(!stage.label("host-cert").unwrap().contains("pproval"));
}

#[test]
fn it_shows_a_change_between_two_slow_redraws_and_while_mako_is_paused() {
  let mut lab = Lab::new();
  let at = lab.stage.read(|mako| mako.hosts[0].snapshot().as_ref().unwrap().at());
  assert_eq!(lab.stage.line("box").unwrap(), line("box", "Approved"));
  lab.agent.take_back();
  let monitor = lab.stage.monitor.clone();
  lab.stage.wait("still approved", |_| {
    monitor.hosts()[0].approval() != Some(Approval::Approved)
  });
  lab.stage.cx.advance_clock(Duration::from_secs(1));
  lab.stage.draw();
  let lost = "This host no longer lists this Mako";
  assert_eq!(lab.stage.line("box").unwrap(), line("box", lost));
  assert!(lab.stage.details("servers", "box").is_some());
  assert_eq!(
    lab.stage.read(|mako| mako.hosts[0].snapshot().as_ref().unwrap().at()),
    at
  );

  let mako = lab.stage.mako.clone();
  lab
    .stage
    .cx
    .update_window(lab.stage.window, |_, window, cx| {
      mako.update(cx, |mako, cx| {
        mako.paused = false;
        mako.change_settings(|settings| settings.with_redraw(Redraw::TEN), window, cx);
      });
    })
    .unwrap();
  lab.agent.change_certificate();
  lab.agent.hang_up();
  lab.stage.wait("the old certificate", |_| {
    let approval = monitor.hosts()[0].approval();
    matches!(
      approval,
      Some(Approval::Lost(mako_monitor::LostApproval::CertificateChanged { .. }))
    )
  });
  lab.stage.cx.advance_clock(Duration::from_secs(1));
  lab.stage.draw();
  assert_eq!(
    lab.stage.line("box").unwrap(),
    line("box", "Approval on hold: the certificate changed")
  );
  assert!(lab.stage.read(|mako| mako.hosts[0].is_online()));
}

#[test]
fn it_shows_a_notice_for_each_approval_that_stayed() {
  let mut stage = Stage::new(hosts());
  stage.press(&["s"]);
  assert!(stage.approval_notices().is_empty());
  let still =
    "Mako does not use it any more, but the host lists it. To take it back, run on the host: mako-agent revoke";
  let may = "The host may still list the approval. To be sure, run on the host: mako-agent revoke";
  let kinds = [
    (LeftReason::Removed, "You removed the host and left its approval.", true),
    (
      LeftReason::NotTold,
      "Mako could not tell the host when you removed it.",
      true,
    ),
    (LeftReason::OtherSource, "The host reports in another way now.", true),
    (
      LeftReason::NoAnswer,
      "The agent did not answer when Mako told it to take this Mako off its list.",
      false,
    ),
    (
      LeftReason::NotSaved,
      "The agent took this Mako off its list and could not save that.",
      false,
    ),
    (
      LeftReason::Telling,
      "Mako was closed while it told the agent to take this Mako off its list.",
      false,
    ),
    (
      LeftReason::Forgotten,
      "You forgot it while the agent did not say whether it holds.",
      false,
    ),
    (LeftReason::OldKey, "It is for a key that Mako had before.", false),
  ];
  let mut expected = Vec::new();
  for (at, (why, reason, is_certain)) in kinds.into_iter().enumerate() {
    let id = format!("3fa9c2{at:02}");
    let new = left(&format!("old-{at}"), &id, why);
    // This is what another part of Mako does.
    stage
      .monitor
      .update_settings(|settings| settings.with_left_approval(new))
      .unwrap();
    let title = if is_certain {
      "The approval is still"
    } else {
      "An approval may still be"
    };
    let words = if is_certain { still } else { may };
    expected.push(format!("{title} on old-{at} (old-{at}.lan). {reason} {words} {id}"));
  }
  let asked = left("media-box", "3fa9c21e", LeftReason::Asked);
  stage
    .monitor
    .update_settings(|settings| settings.with_left_approval(asked))
    .unwrap();
  expected.push(
    "An approval may be left on media-box (media-box.lan). That host said yes, and the request ended before Mako saved \
     the approval. Mako does not use it, but the host may still list it. To take it back, run on the host: mako-agent \
     revoke 3fa9c21e"
      .into(),
  );
  assert!(stage.read(|mako| mako.paused));
  stage.cx.advance_clock(Duration::from_secs(1));
  stage.draw();
  assert_eq!(stage.approval_notices(), expected);
  stage.save("approval-notices");
  stage.turn_theme(Mode::Dark);
  stage.save("approval-notices-dark");

  // One that goes by itself takes its notice along.
  stage
    .monitor
    .update_settings(|settings| settings.without_left_approval("old-0.lan", "3fa9c200".parse().unwrap()))
    .unwrap();
  stage.cx.advance_clock(Duration::from_secs(1));
  stage.draw();
  assert_eq!(stage.approval_notices(), expected[1..]);

  let key = LeftKey {
    address: "https://nas-01.lan".into(),
    name: "mako".into(),
  };
  let mako = stage.mako.clone();
  stage
    .cx
    .update(|cx| mako.update(cx, |mako, _| mako.servers.key_notices.add(key, None)));
  stage.click("dismiss-approvals");
  assert!(stage.approval_notices().is_empty());
  assert!(stage.monitor.settings().left_approvals().is_empty());
  assert_eq!(stage.read(|mako| mako.servers.key_notices.keys().len()), 1);
}

#[test]
fn it_shows_a_notice_whatever_somebody_wrote_into_the_settings_file() {
  let mut stage = Stage::with_size(560.0, 1330.0, hosts());
  let path = stage.folder.path().join("config.toml");
  let list = format!(
    "left_approvals = [\n{}]\n",
    [
      ("a\\u0007\\n\\u202Eb", "", "3fa9c21e"),
      (&"x".repeat(5000), &"y".repeat(5000), "3fa9c21f"),
      ("", "", "3fa9c220"),
      ("pi", "pi.lan", "; rm -rf"),
    ]
    .map(|(host, address, id)| format!(
      "  {{ address = \"{address}\", host = \"{host}\", id = \"{id}\", why = \"removed\" }},\n"
    ))
    .concat()
  );
  std::fs::write(&path, list).unwrap();
  let settings = File::new(Some(path)).unwrap().load().unwrap();
  stage.monitor.update_settings(|_| settings).unwrap();
  stage.press(&["s"]);
  stage.cx.advance_clock(Duration::from_secs(1));
  stage.draw();
  let notices = stage.approval_notices();
  assert_eq!(notices.len(), 3);
  assert!(notices[0].starts_with("The approval is still on a b. You removed"));
  assert!(notices[1].starts_with(&format!(
    "The approval is still on {} ({}).",
    "x".repeat(200),
    "y".repeat(200)
  )));
  assert!(notices[2].starts_with("The approval is still on a host. You removed"));
  for at in 0..3 {
    let button = stage.find(format!("dismiss-approval-{at}")).unwrap();
    assert!(button.bounds().right() <= px(560.0 - 24.0));
  }
  stage.turn_theme(Mode::Light);
  stage.save("approval-notices-narrow");
}

#[test]
fn it_takes_a_dismissed_notice_out_of_the_settings_file() {
  let mut stage = Stage::new(hosts());
  for (host, id) in [("one", "3fa9c201"), ("two", "3fa9c202"), ("three", "3fa9c203")] {
    let new = left(host, id, LeftReason::Removed);
    stage
      .monitor
      .update_settings(|settings| settings.with_left_approval(new))
      .unwrap();
  }
  let path = stage.folder.path().join("config.toml");
  let saved = || {
    let settings = File::new(Some(path.clone())).unwrap().load().unwrap();
    let left = settings.left_approvals().iter();
    left.map(|left| left.host.clone()).collect::<Vec<_>>()
  };
  stage.press(&["s"]);
  stage.cx.advance_clock(Duration::from_secs(1));
  stage.draw();
  assert_eq!(saved(), ["one", "two", "three"]);

  // A dismissed notice gives the keyboard to the next one, the last to the one before it, and the only one to the table.
  let focused = |stage: &mut Stage| {
    let at = (0..3).find(|at| {
      let button = stage.find(format!("dismiss-approval-{at}"));
      button.is_some_and(|button| button.focused() == Some(true))
    })?;
    stage.label(&format!("dismiss-approval-{at}"))
  };
  while focused(&mut stage).as_deref() != Some("Dismiss the notice about two") {
    stage.press(&["tab"]);
  }
  stage.press(&["enter"]);
  assert_eq!(saved(), ["one", "three"]);
  assert_eq!(focused(&mut stage).unwrap(), "Dismiss the notice about three");
  stage.press(&["enter"]);
  assert_eq!(focused(&mut stage).unwrap(), "Dismiss the notice about one");

  let settings = std::fs::read(&path).unwrap();
  std::fs::remove_file(&path).unwrap();
  std::fs::create_dir(&path).unwrap();
  stage.press(&["enter"]);
  let notices = stage.approval_notices();
  let stuck = "Mako could not take this notice out of its settings file. It shows again at the next start.";
  assert!(notices.len() == 1 && notices[0].ends_with(stuck), "{notices:?}");
  assert_eq!(focused(&mut stage).unwrap(), "Dismiss the notice about one");
  std::fs::remove_dir(&path).unwrap();
  std::fs::write(&path, settings).unwrap();
  stage.press(&["enter"]);
  assert!(stage.approval_notices().is_empty());
  assert!(saved().is_empty());
  let table = stage.read(|mako| mako.approvals.table().unwrap().clone());
  let is_focused = stage
    .cx
    .update_window(stage.window, |_, window, _| table.is_focused(window))
    .unwrap();
  assert!(is_focused);
  stage.press(&["o"]);
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Options);
}
