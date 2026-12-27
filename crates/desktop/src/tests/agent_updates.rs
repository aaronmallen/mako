use std::time::Instant;

use gpui_kit::{Role, test::ElementSnapshot};
use mako_config::Redraw;
use mako_model::{Update, UpdateOrders, UpdateState};
use mako_sources::agent_stand_in::StandIn as Agent;
use pretty_assertions::assert_eq;
use tokio::{runtime::Runtime, sync::mpsc};

use super::*;

const LEGACY: &str = "26.12.1";
const OLD: &str = "26.12.2";
const NEW: &str = "26.12.3";
const ACCEPTED: Option<UpdateOrders> = Some(UpdateOrders::Accepted);
const LONG_REASON: &str = "The new version did not start. mako-agent 26.12.3 exited with status 127: error while \
  loading shared libraries: libssl.so.3: cannot open shared object file: No such file or directory. The agent ran the \
  new file once with --version, waited 10 seconds for an answer, removed the new file and kept 26.12.2 in place.";

/// Mako with hosts that connect to real test agents.
struct Lab {
  agents: Vec<Agent>,
  stage: Stage,
  _runtime: Runtime,
}

impl Lab {
  /// Connects to an agent at `OLD` for each name, then pauses.
  fn new(names: &[&str]) -> Self {
    let runtime = Runtime::new().unwrap();
    let stage = stage(1360.0, Vec::new());
    stage.cx.allow_parking();
    let agents = names.iter().map(|name| {
      let agent = runtime.block_on(Agent::start(OLD, ACCEPTED));
      let host = Host::new(name, &agent.address, SourceType::Agent).unwrap();
      stage.monitor.add_host(host, "").unwrap();
      agent
    });
    let agents = agents.collect();
    let mut lab = Self {
      agents,
      stage,
      _runtime: runtime,
    };
    lab.stage.wait("no reading", |stage| {
      stage.refresh();
      stage.read(|mako| mako.hosts.iter().all(|host| host.snapshot().is_some()))
    });
    lab.stage.press(&["s"]);
    lab
  }

  fn orders(&self) -> Vec<usize> {
    self.agents.iter().map(|agent| agent.script().orders).collect()
  }

  fn until_ordered(&mut self, orders: &[usize]) {
    let agents = &self.agents;
    self.stage.wait("the orders did not come", |_| {
      agents
        .iter()
        .map(|agent| agent.script().orders)
        .eq(orders.iter().copied())
    });
  }

  /// Lets time pass as the window sees it until the words of a host start with these.
  fn until_says(&mut self, name: &str, words: &str) {
    self.stage.wait(words, |stage| {
      stage.cx.advance_clock(Duration::from_millis(500));
      stage.draw();
      stage.words(name).is_some_and(|shown| shown.starts_with(words))
    });
  }
}

impl Stage {
  fn button(&mut self, name: &str) -> Option<ElementSnapshot> {
    self.find(format!("servers: update {name}"))
  }

  fn find(&mut self, id: String) -> Option<ElementSnapshot> {
    self
      .cx
      .update_window(self.window, |_, window, _| window.try_find(SharedString::from(id)))
      .unwrap()
  }

  /// The name of the button for a screen reader.
  fn offers(&mut self, name: &str) -> Option<String> {
    self
      .button(name)
      .and_then(|button| button.label().map(ToOwned::to_owned))
  }

  fn order(&mut self, name: &str) {
    self.click(SharedString::from(format!("servers: update {name}")));
  }

  fn refresh(&mut self) {
    let mako = self.mako.clone();
    self.cx.update(|cx| mako.update(cx, |mako, cx| mako.refresh(cx)));
    self.draw();
  }

  fn turn_theme(&mut self, mode: Mode) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.update(cx, |mako, cx| {
          mako.change_settings(|settings| settings.with_mode(mode), window, cx)
        });
      })
      .unwrap();
    self.draw();
  }

  fn words(&mut self, name: &str) -> Option<String> {
    let words = self.find(format!("servers: agent {name}"))?;
    assert_eq!(words.role(), Some(Role::Status));
    words.label().map(ToOwned::to_owned)
  }
}

/// A host whose agent greeted Mako, with what it said since then.
fn agent(name: &str, version: &str, orders: Option<UpdateOrders>, events: &[Event]) -> HostState {
  let mut state = host(name, SourceType::Agent, Gem::Green, 24.0, &Snapshot::default());
  let greeting = Event::Agent {
    order: mpsc::unbounded_channel().0,
    orders,
    version: version.into(),
  };
  state.apply(&greeting);
  state.apply(&Event::Connected(format!("agent {version} · pushes every 1s")));
  if orders.is_some() {
    state.apply(&said(UpdateState::Idle, 0));
  }
  events.iter().for_each(|event| state.apply(event));
  state
}

fn gone(reason: &str) -> Event {
  Event::Disconnected {
    reason: reason.into(),
    stop: None,
  }
}

fn said(state: UpdateState, attempt: u64) -> Event {
  Event::Update(Update {
    attempt,
    state,
  })
}

fn samples() -> Vec<HostState> {
  let failed = |reason: &str| said(UpdateState::Failed(reason.into()), 1);
  let own_error = Snapshot::default()
    .with_at(mako_model::now())
    .with_update_error(Some("The signature did not match.".into()));
  let own_error = Event::Snapshot(Box::new(own_error));
  let installing = || said(UpdateState::Installing, 1);
  let too_old = gone(&mako_sources::Error::OldAgent.to_string());
  let new = |name: &str| Host::new(name, "box.lan", SourceType::Agent).unwrap();
  let mut refused = HostState::new(new("refused"), None, Vec::new());
  refused.apply(&too_old);
  let mut not_back = agent("not-back", OLD, ACCEPTED, &[installing(), gone("closed")]);
  not_back.settle(Instant::now() + Duration::from_secs(120));
  vec![
    agent("behind", OLD, ACCEPTED, &[]),
    agent("legacy", LEGACY, None, &[]),
    agent("no-key", OLD, Some(UpdateOrders::Impossible), &[]),
    agent("installing", OLD, ACCEPTED, &[installing()]),
    agent("restarting", OLD, ACCEPTED, &[installing(), gone("closed")]),
    agent("failed", OLD, ACCEPTED, &[failed("The download stopped.")]),
    agent("failed-long", OLD, ACCEPTED, &[failed(LONG_REASON)]),
    not_back,
    agent("nothing-newer", OLD, ACCEPTED, &[said(UpdateState::Newest, 1)]),
    agent("own-failed", LEGACY, None, std::slice::from_ref(&own_error)),
    agent("off", OLD, Some(UpdateOrders::Off), &[]),
    agent("off-current", NEW, Some(UpdateOrders::Off), &[]),
    refused,
    agent("current", NEW, ACCEPTED, std::slice::from_ref(&own_error)),
    agent("offline", OLD, ACCEPTED, &[gone("No route to host")]),
    HostState::new(new("never-reached"), None, Vec::new()),
    host("nas", SourceType::TrueNas, Gem::Blue, 38.0, &Snapshot::default()),
  ]
}

/// Mako after its check found that `NEW` is out.
fn stage(width: f32, hosts: Vec<HostState>) -> Stage {
  let mut stage = Stage::with_size(width, 2600.0, hosts);
  stage.know(Some(NEW));
  stage.press(&["s"]);
  stage
}

impl Stage {
  fn know(&mut self, newest: Option<&str>) {
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.updates.set_newest(newest);
        cx.notify();
      });
    });
    self.draw();
  }
}

#[test]
fn it_says_how_each_agent_does() {
  let mut stage = stage(1360.0, samples());
  let update = |name: &str| Some(format!("Update the agent on {name} to {NEW}"));
  let busy = |name: &str| Some(format!("Updating the agent on {name}"));
  let again = |name: &str| Some(format!("Try the agent update on {name} again"));
  let behind = "Agent update: 26.12.2 → 26.12.3";
  let expected = [
    ("behind", Some(behind.to_owned()), update("behind")),
    (
      "legacy",
      Some(
        "Agent update: 26.12.1 → 26.12.3. This agent takes no update order from Mako. Run mako-agent update on the \
         host. If it has not updated within a day, restart it."
          .into(),
      ),
      None,
    ),
    (
      "no-key",
      Some(format!(
        "{behind}. This agent cannot install updates, because its build has no update key. Update it on the host."
      )),
      None,
    ),
    (
      "installing",
      Some("The agent is installing the update…".into()),
      busy("installing"),
    ),
    (
      "restarting",
      Some("The agent is restarting…".into()),
      busy("restarting"),
    ),
    (
      "failed",
      Some("Agent update failed. The download stopped. Version 26.12.2 still runs.".into()),
      again("failed"),
    ),
    (
      "failed-long",
      Some(format!(
        "Agent update failed. {LONG_REASON} Version 26.12.2 still runs."
      )),
      again("failed-long"),
    ),
    // This is what it said when Mako connected, or since then.
    (
      "nothing-newer",
      Some(
        "The agent found nothing newer. Mako sees 26.12.3, but the agent’s own check found no newer release. Try \
         again in a while."
          .into(),
      ),
      again("nothing-newer"),
    ),
    (
      "own-failed",
      Some(
        "This agent’s own update failed. The signature did not match. It will try again within an hour. It takes no \
         update order from Mako."
          .into(),
      ),
      None,
    ),
    (
      "off",
      Some(
        "Updates are off on this host. Version 26.12.3 is out. Run mako-agent update on the host to install it.".into(),
      ),
      None,
    ),
    ("off-current", Some("Updates are off on this host".into()), None),
    (
      "refused",
      Some("This agent is too old for this Mako. Run mako-agent update on the host, then restart it.".into()),
      None,
    ),
    ("current", None, None),
    ("offline", None, None),
    ("never-reached", None, None),
    ("nas", None, None),
  ];
  let since = stage.words("not-back").unwrap();
  assert!(
    since.starts_with("The agent has not come back. It stopped to restart at "),
    "{since}"
  );
  assert!(
    since.ends_with(" and has not answered since. Check the host."),
    "{since}"
  );
  assert_eq!(stage.offers("not-back"), None);
  for (name, words, button) in expected {
    assert_eq!((stage.words(name), stage.offers(name)), (words, button), "{name}");
    let is_busy = matches!(name, "installing" | "restarting");
    let is_disabled = stage.button(name).and_then(|button| button.disabled());
    assert_eq!(is_disabled.unwrap_or_default(), is_busy, "{name}");
  }
  stage.turn_theme(Mode::Dark);
  stage.save("agents-dark");
  stage.turn_theme(Mode::Light);
  stage.save("agents-light");
}

#[test]
fn it_marks_no_agent_while_mako_knows_no_newest_version() {
  let mut stage = stage(1360.0, samples());
  stage.know(None);
  for name in ["behind", "legacy", "no-key", "current", "offline"] {
    assert_eq!((stage.words(name), stage.offers(name)), (None, None), "{name}");
  }
  assert_eq!(stage.words("off").unwrap(), "Updates are off on this host");
  for name in ["installing", "restarting", "failed"] {
    assert!(stage.words(name).is_some() && stage.offers(name).is_some(), "{name}");
  }
}

#[test]
fn it_shows_the_button_under_the_words_in_a_narrow_window() {
  let narrow = "servers, narrow: update behind";
  let mut wide = stage(1152.0, samples());
  assert!(!wide.shows(narrow));
  wide.save("agents-wide");
  let mut stage = stage(560.0, samples());
  let button = stage.find(narrow.into()).unwrap();
  assert!(button.bounds().right() < px(560.0));
  assert!(stage.button("behind").unwrap().bounds().left() > px(560.0));
  stage.save("agents-narrow");
}

#[test]
fn it_opens_a_long_reason_in_place() {
  let mut stage = stage(1360.0, samples());
  assert!(!stage.shows("servers: reason failed"));
  let height = |stage: &mut Stage| {
    let words = stage.find("servers: agent failed-long".into()).unwrap();
    words.bounds().size.height
  };
  let short = height(&mut stage);
  stage.click("servers: reason failed-long");
  assert!(height(&mut stage) > short + px(20.0));
  let toggle = stage.find("servers: reason failed-long".into()).unwrap();
  assert_eq!(toggle.expanded(), Some(true));
  stage.save("agents-reason");
  stage.click("servers: reason failed-long");
  assert_eq!(height(&mut stage), short);
}

#[test]
fn it_updates_an_agent_from_the_keyboard_while_mako_is_paused() {
  let mut lab = Lab::new(&["box"]);
  let reading = |lab: &mut Lab| {
    lab
      .stage
      .read(|mako| mako.hosts[0].snapshot().as_ref().map(Snapshot::at))
  };
  let before = reading(&mut lab);
  // Back past "Remove" and "Edit", the last two buttons of the page.
  lab.stage.press(&["shift-tab", "shift-tab", "shift-tab", "enter"]);
  // This shows with no time passed.
  assert_eq!(lab.stage.words("box").unwrap(), "Asking the agent to update…");
  lab.stage.press(&["enter"]);
  lab.stage.order("box");
  lab.until_ordered(&[1]);
  lab.agents[0].say(1, UpdateState::Installing);
  lab.until_says("box", "The agent is installing");
  lab.agents[0].say(1, UpdateState::Failed("no space".into()));
  lab.until_says("box", "Agent update failed. no space.");
  assert_eq!(lab.orders(), [1]);
  // The keyboard is still where it was.
  lab.stage.press(&["enter"]);
  lab.until_ordered(&[2]);
  lab.agents[0].say(2, UpdateState::Installing);
  lab.until_says("box", "The agent is installing");
  lab.agents[0].leave();
  lab.until_says("box", "The agent is restarting");
  lab.stage.save("agent-restarts");
  assert_eq!(reading(&mut lab), before);
  lab.agents[0].return_as(NEW);
  lab.stage.wait("the mark stayed", |stage| {
    stage.cx.advance_clock(Duration::from_millis(500));
    stage.draw();
    let is_back = stage.read(|mako| mako.hosts[0].is_online() && mako.hosts[0].detail().contains(NEW));
    is_back && stage.words("box").is_none() && stage.offers("box").is_none()
  });
  assert_eq!(reading(&mut lab), before);
  assert!(lab.stage.read(|mako| mako.paused));
  // The keys of Mako work again now that the button is gone.
  lab.stage.press(&["o"]);
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Options);
}

#[test]
fn it_offers_to_try_again_when_an_agent_does_not_answer() {
  let mut lab = Lab::new(&["box"]);
  lab.stage.order("box");
  lab.until_ordered(&[1]);
  lab.agents[0].leave();
  lab.until_says("box", "No answer about the update. The connection broke");
  // Nothing can take an order now.
  assert_eq!(lab.stage.offers("box"), None);
  lab.agents[0].script().is_away = false;
  lab.stage.wait("no way to try again", |stage| {
    stage.cx.advance_clock(Duration::from_millis(500));
    stage.draw();
    stage.offers("box").as_deref() == Some("Try the agent update on box again")
  });
  lab.stage.order("box");
  lab.until_ordered(&[2]);
}

#[test]
fn it_shows_each_state_between_two_slow_redraws() {
  let mut lab = Lab::new(&["box"]);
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
  lab.agents[0].say(1, UpdateState::Installing);
  let monitor = lab.stage.monitor.clone();
  lab.stage.wait("no state", |_| {
    monitor.hosts()[0]
      .agent()
      .as_ref()
      .is_some_and(mako_monitor::Agent::is_updating)
  });
  lab.stage.cx.advance_clock(Duration::from_secs(1));
  lab.stage.draw();
  assert_eq!(
    lab.stage.words("box").as_deref(),
    Some("The agent is installing the update…")
  );
}

#[test]
fn it_updates_two_hosts_at_once_and_keeps_them_apart() {
  let mut lab = Lab::new(&["one", "two", "three"]);
  lab.stage.order("one");
  lab.stage.order("two");
  lab.until_ordered(&[1, 1, 0]);
  lab.agents[0].say(1, UpdateState::Installing);
  lab.until_says("one", "The agent is installing");
  assert_eq!(lab.stage.words("two").unwrap(), "Asking the agent to update…");
  lab.stage.click("down-one");
  lab.stage.wait_for_hosts(&["two", "one", "three"]);
  assert!(lab.stage.words("one").unwrap().starts_with("The agent is installing"));
  // Another address is another agent.
  let host = Host::new("one", "127.0.0.1:1", SourceType::Agent).unwrap();
  lab.stage.monitor.edit_host("one", host, "").unwrap();
  lab.stage.refresh();
  assert_eq!((lab.stage.words("one"), lab.stage.offers("one")), (None, None));
  lab.stage.click("remove-two");
  assert!(lab.stage.shows("servers: note two"));
  lab.stage.save("agent-remove");
  lab.stage.click("remove-two");
  lab.stage.wait_for_hosts(&["one", "three"]);
  assert!(lab.stage.words("three").unwrap().starts_with("Agent update:"));
  assert_eq!(lab.orders(), [1, 1, 0]);
}
