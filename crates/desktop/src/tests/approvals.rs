use gpui_kit::Role;
use mako_config::Redraw;
use mako_model::{ApprovalId, Bytes, KnownAgent, Offer, UpdateOrders, UpdateState};
use mako_monitor::Approval;
use mako_sources::{Approval as Heard, KeyMissing, ProtectedRequests, agent_stand_in::StandIn as Agent};
use pretty_assertions::assert_eq;
use tokio::{runtime::Runtime, sync::mpsc};

use super::*;

const LONG_NAME: &str = "the-long-named-render-node-in-the-rack-by-the-window-number-seven";
const LONG_REASON: &str = "org.freedesktop.Secret.Error.IsLocked: Cannot get secret of a locked object \
  /org/freedesktop/secrets/collection/login/42 after 3 tries over 15 seconds";
const OFFERED: Option<Offer> = Some(Offer::Offered);
const OLD: &str = "26.11.0";
const VERSION: &str = "27.1.0";

/// Mako with one host that a test agent approved.
struct Lab {
  agent: Agent,
  stage: Stage,
  _runtime: Runtime,
}

impl Lab {
  fn new() -> Self {
    let runtime = Runtime::new().unwrap();
    let agent = runtime.block_on(Agent::start(VERSION, Some(UpdateOrders::Accepted)));
    agent.script().offer = OFFERED;
    let mut stage = Stage::with_size(1360.0, 1100.0, Vec::new());
    stage.cx.allow_parking();
    let key = mako_config::make_key(&*stage.keyring).unwrap();
    let known = agent.approve(key.public());
    let host = Host::new("box", &agent.address, SourceType::Agent).unwrap();
    stage.monitor.add_host(host.with_approval(Some(known)), "").unwrap();
    stage.wait("not approved", |stage| {
      let mako = stage.mako.clone();
      stage.cx.update(|cx| mako.update(cx, |mako, cx| mako.refresh(cx)));
      stage.draw();
      stage.read(|mako| {
        let host = &mako.hosts[0];
        host.approval() == Some(Approval::Approved) && host.snapshot().is_some()
      })
    });
    stage.press(&["s"]);
    Self {
      agent,
      stage,
      _runtime: runtime,
    }
  }

  /// Lets time pass as the window sees it until the line of the host reads like this.
  fn until_line(&mut self, title: &str) {
    self.stage.wait(title, |stage| {
      stage.cx.advance_clock(Duration::from_millis(500));
      stage.draw();
      stage.line("box") == Some(line("box", title))
    });
  }
}

impl Stage {
  /// The words of the box of a host.
  fn details(&mut self, place: &str, name: &str) -> Option<String> {
    let details = self.find(format!("{place}: approval {name}"))?;
    assert_eq!(details.role(), Some(Role::Status));
    details.label().map(ToOwned::to_owned)
  }

  fn line(&mut self, name: &str) -> Option<String> {
    self.label(&format!("approval line {name}"))
  }
}

/// A connected agent that greeted Mako with this version and offer, and then said this.
fn agent(name: &str, is_approved: bool, version: &str, offer: Option<Offer>, events: &[Event]) -> HostState {
  let state = host(name, SourceType::Agent, Gem::Green, 24.0, &Snapshot::default());
  let host = state.host().clone().with_approval(is_approved.then(known));
  let mut state = HostState::new(host, None, Vec::new());
  state.apply(&Event::Agent {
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

fn certificate_changed() -> Event {
  Event::Approval(Heard::CertificateChanged {
    known: "71".repeat(32),
    presented: "c3".repeat(32),
  })
}

/// A title as a sentence of its own.
fn ended(title: &str) -> String {
  let stop = if title.ends_with('…') { "" } else { "." };
  format!("{title}{stop}")
}

fn id() -> ApprovalId {
  "3fa9c21e".parse().unwrap()
}

fn known() -> KnownAgent {
  KnownAgent {
    certificate: Bytes::from([1; 32]),
    id: id(),
    key: Bytes::from([2; 32]),
  }
}

fn line(name: &str, title: &str) -> String {
  format!("Approval of {name}: {} Shows the details.", ended(title))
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
  assert!(line.bounds().right() < px(560.0));
  stage.turn_theme(Mode::Light);
  stage.save("approvals-narrow-scrolled");
}

#[test]
fn it_moves_the_keyboard_to_the_line_when_the_box_goes() {
  let mut lab = Lab::new();
  lab.agent.take_back();
  lab.until_line("This host no longer lists this Mako");
  // Back past "Remove" and "Edit" of the row. The box comes after them.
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
  let details = lab.stage.details("servers", "box").unwrap();
  assert!(details.starts_with("Approval of box: Not approved. Approval lets this agent know"));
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
fn it_says_how_each_approval_stands() {
  let mut stage = stage(1360.0);
  let hold = "Mako sends this agent nothing that needs approval, and does not tell it who it is. Stats still show. \
              Saved: SHA-256 71:71:71:…:71:71. Now: SHA-256 c3:c3:c3:…:c3:c3. If the agent was installed again with an \
              empty folder, this is expected. If not, another computer may answer at this address.";
  let hold = |more: &str| format!("{hold}{more}");
  let changed = "Approval on hold: the certificate changed";
  let revoke = "run on the host: mako-agent revoke 3fa9c21e";
  let optional = "Approval lets this agent know this Mako from any other program. It is optional, and it turns \
                  nothing on by itself.";
  let away = "Mako checks again once it reaches this host. ID 3fa9c21e.";
  let expected: [(&str, bool, &str, String); 17] = [
    ("ready", false, "Not approved", optional.into()),
    ("too-old", false, "Not approved", optional.into()),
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
    ("cert", true, changed, hold("")),
    (
      "unlisted",
      true,
      "This host no longer lists this Mako",
      "The approval was taken back at the host, or the host lost its list. Mako cannot tell which.".into(),
    ),
    (
      "key-gone",
      true,
      "Mako’s key is gone from the keyring",
      "Without it Mako cannot show this host who it is. The host may still list the old approval. To see and take back \
       the old one, run on the host: mako-agent approvals. mako-agent revoke 3fa9c21e"
        .into(),
    ),
    (
      "other-key",
      true,
      "Mako has another key now",
      format!(
        "This host approved the key that Mako had before, and may still list that approval. To take it back, {revoke}"
      ),
    ),
    (
      "key-damaged",
      true,
      "Mako’s key in the keyring is damaged",
      "Mako cannot read its entry in the keyring, so it cannot show this host who it is.".into(),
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
      hold(" This agent is also too old for approval (26.11.0)."),
    ),
    (
      "cert-no-offer",
      true,
      changed,
      hold(" This agent also cannot offer approval now."),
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
  for (name, is_lost, title, words) in &expected {
    assert_eq!(stage.line(name), Some(line(name, title)), "{name}");
    let warning = stage.label(&format!("approval lost {name}"));
    assert_eq!(warning, is_lost.then(|| line(name, title)), "{name}");
    if !is_lost {
      stage.click(SharedString::from(format!("approval line {name}")));
    }
    let details = stage.details("servers", name).unwrap();
    assert_eq!(details, format!("Approval of {name}: {} {words}", ended(title)));
    let can_forget = stage.label(&format!("servers: forget {name}")).is_some();
    assert_eq!(can_forget, *is_lost && *name != LONG_NAME, "{name}");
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
    let details = format!("Approval of {name}: {title}. {words}");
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
        mako.change_settings(|settings| settings.with_redraw(Redraw::Ten), window, cx);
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
