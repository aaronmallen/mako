//! What Mako says where the details of a host would be, before and after the host approves it.

use gpui_kit::Role;
use mako_model::{
  Container, Entry, EntryKind, Facts, Inventory, Line, Look, Offer, Package, Part, Port, Protocol, Reach, Sign, Source,
  UpdateOrders, UpdateState,
};
use mako_monitor::Details;
use mako_sources::{Approval as Heard, ProtectedRequests};
use pretty_assertions::assert_eq;
use tokio::sync::mpsc;

use super::{
  approvals::{Lab, OFFERED, VERSION, agent, certificate_changed, id, line},
  *,
};

const ASK: &str = "Ask for approval, box";
const OLD: &str = "26.12.3";
const ONLY: &str = "only to a Mako that it approved";
const OPENS: &str = "Approval opens what this host keeps back: its processes, hardware, software, containers, open \
                     ports and change log, readings faster than once a second, and the update of its agent from here. \
                     The basics show without it: CPU, GPU, memory, disk, network, load and temperatures.";

/// The greeting of an agent, with whether it guards its details and looks at its host, and what it does with orders.
fn greeting(guards: bool, looks: Option<bool>, offer: Option<Offer>, orders: Option<UpdateOrders>) -> Event {
  Event::Agent {
    changes: mpsc::unbounded_channel().0,
    guards,
    looks,
    offer,
    order: mpsc::unbounded_channel().0,
    orders,
    protected: ProtectedRequests::default(),
    version: OLD.into(),
  }
}

/// An agent that guards its details, with what it said after its greeting.
fn guarded(name: &str, is_known: bool, offer: Option<Offer>, events: &[Event]) -> HostState {
  let greeting = greeting(true, Some(true), offer, Some(UpdateOrders::Accepted));
  let basics = Event::Snapshot(Box::new(snapshot().basics()));
  let all: Vec<_> = [greeting, basics].into_iter().chain(events.iter().cloned()).collect();
  agent(name, is_known, OLD, offer, &all)
}

fn look() -> Look {
  let jellyfin = Container::default().with_name("jellyfin".into()).with_is_running(true);
  let curl = Package::new("curl", Some("8.11.1-1".into()), Some(true));
  let inventory = Inventory::default()
    .with_containers(vec![Source::new("docker", Part::Read(vec![jellyfin]))])
    .with_facts(Facts::default().with_kernel(Part::Read("6.12.6-amd64".into())))
    .with_ports(Part::Read(vec![Port::new(22, Protocol::Tcp, Reach::Any)]))
    .with_software(vec![Source::new("apt", Part::Read(vec![curl]))]);
  Look::new(mako_model::now() - 3_600_000, inventory)
}

fn looked() -> Event {
  Event::Look(Ok(Box::new(look())))
}

fn snapshot() -> Snapshot {
  let compiler = Process::new(48213, "compiler", "dev", 28.5, 1 << 30);
  let media = hosts().swap_remove(2);
  media
    .snapshot()
    .as_ref()
    .unwrap()
    .clone()
    .with_tasks(Tasks::Processes(vec![compiler]))
    .with_at(mako_model::now())
}

fn stage(width: f32, hosts: Vec<HostState>) -> Stage {
  let mut stage = Stage::with_size(width, 2400.0, hosts);
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.updates.set_newest(Some(VERSION));
      cx.notify();
    })
  });
  stage.draw();
  stage
}

/// Mako with a docs folder and one host that holds back, whose agent has a look and an entry of its change log.
fn held() -> (Lab, tempfile::TempDir) {
  let mut lab = Lab::with(false);
  {
    let mut script = lab.agent.script();
    script.guards = true;
    script.looks = Some(true);
    script.snapshot = snapshot();
  }
  lab.agent.hang_up();
  lab.until_line("Not approved: shows the basics only");
  let now = mako_model::now();
  let entry = Entry::new(EntryKind::Changes, now - 7_200_000, now - 3_600_000)
    .with_id("a1-1".into())
    .with_lines(vec![Line::new(Sign::Came, "Installed curl")]);
  lab.agent.look(look(), [entry]);
  let docs = tempfile::tempdir().unwrap();
  let folder = Some(docs.path().to_owned());
  lab
    .stage
    .monitor
    .update_settings(|settings| settings.with_docs(folder))
    .unwrap();
  let mako = lab.stage.mako.clone();
  lab
    .stage
    .cx
    .update(|cx| mako.update(cx, |mako, _| mako.settings = mako.monitor.settings()));
  lab.stage.refresh_now();
  (lab, docs)
}

impl Lab {
  /// An agent that approved this Mako and, from its next connection on, does not say so.
  fn mute() -> Self {
    let mut lab = Self::with(true);
    lab.agent.script().guards = true;
    lab.fall_silent();
    lab
  }

  fn fall_silent(&mut self) {
    self.agent.script().is_mute = true;
    self.agent.hang_up();
    self.until_shown("no end of the answer", |stage| {
      let is_silent = stage.read(|mako| mako.hosts[0].gave_no_answer());
      if !is_silent {
        // Mako still waits for the answer, or for the host.
        assert!(!stage.shows("servers: forget box") && !stage.shows("servers: ask box"));
      }
      is_silent
    });
    if self.stage.details("servers", "box").is_none() {
      self.stage.click("approval line box");
    }
  }

  /// Goes through the steps of a request that runs, until the host has approved this Mako.
  fn approve(&mut self) {
    self.until_shown("no code", |stage| stage.shows("petition code: box"));
    let petition = self.agent.script().petitions[0].id;
    self.agent.confirm(petition);
    self.until_shown("no question", |stage| stage.shows("petition question: box"));
    self.stage.click("petition tick: box");
    self.stage.click("petition yes: box");
  }

  fn until_shown(&mut self, why: &str, mut is_so: impl FnMut(&mut Stage) -> bool) {
    self.stage.wait(why, |stage| {
      stage.cx.advance_clock(Duration::from_millis(500));
      stage.refresh_now();
      is_so(stage)
    });
  }
}

impl Stage {
  /// Opens a part of the docs of a host.
  fn open_docs(&mut self, name: &str, tab: &str) {
    self.open(Screen::Host(name.to_owned()));
    if !self.read(|mako| mako.docs.is_open()) {
      self.press(&["d"]);
    }
    self.press(&[tab]);
  }

  /// Opens the live page of a host.
  fn open_live(&mut self, name: &str) {
    self.open(Screen::Host(name.to_owned()));
    if self.read(|mako| mako.docs.is_open()) {
      self.press(&["d"]);
    }
  }

  fn says(&mut self, id: &str) -> String {
    self.label(id).unwrap_or_else(|| panic!("no {id}"))
  }
}

#[test]
fn it_asks_from_the_list_and_shows_all_once_the_host_approved() {
  let mut lab = Lab::with(false);
  {
    let mut script = lab.agent.script();
    script.guards = true;
    script.looks = Some(true);
    script.snapshot = snapshot();
  }
  lab.agent.hang_up();
  lab.until_line("Not approved: shows the basics only");
  lab.agent.look(look(), []);
  lab.stage.open_live("box");
  lab.stage.wait("the basics", |stage| {
    stage.refresh_now();
    stage.shows("tasks-kept-back")
  });
  let words = lab.stage.says("tasks-kept-back");
  assert!(
    words.starts_with(&format!("This host shows its processes {ONLY}")),
    "{words}"
  );
  lab.stage.open_docs("box", "1");
  assert!(
    lab
      .stage
      .says("no-facts")
      .starts_with(&format!("This host shows its hardware {ONLY}"))
  );

  // The keyboard reaches the button: back from the name of the host, past the header, to the end of the page.
  let has_asked = (1..=30).any(|steps| {
    lab.stage.open(Screen::Overview);
    lab.stage.open_live("box");
    lab.stage.press(&vec!["shift-tab"; steps]);
    lab.stage.press(&["enter"]);
    !lab.stage.monitor.petitions().is_empty()
  });
  assert!(has_asked);
  lab.until_shown("no code", |stage| stage.shows("petition code: box"));
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Servers);
  // While the request runs, the page has the words and no button.
  lab.stage.open_live("box");
  assert!(
    lab
      .stage
      .says("tasks-kept-back")
      .contains("Asking for approval… The box at the top of this page says more.")
  );
  assert!(!lab.stage.shows("tasks: ask box"));
  lab.stage.press(&["s"]);
  lab.approve();
  lab.stage.open_live("box");
  lab.until_shown("no processes", |stage| {
    stage.read(|mako| {
      let host = &mako.hosts[0];
      host.details() == Some(Details::Open) && !host.snapshot().as_ref().unwrap().tasks_withheld()
    })
  });
  assert!(!lab.stage.shows("tasks-kept-back") && !lab.stage.shows("tasks-empty"));
  lab.stage.open_docs("box", "1");
  lab.until_shown("no facts", |stage| !stage.shows("no-facts"));
  assert!(!lab.stage.shows("docs-notice"));
}

#[test]
fn it_asks_from_the_change_log_and_shows_the_entries_once_the_host_approved() {
  let (mut lab, _docs) = held();
  lab.stage.open_docs("box", "3");
  lab.until_shown("no words", |stage| stage.shows("log-state"));
  let words = lab.stage.says("log-state");
  assert!(
    words.starts_with(&format!("This host shows its change log {ONLY}")),
    "{words}"
  );
  assert!(words.contains(OPENS), "{words}");
  assert!(!lab.stage.shows("log a1-1") && !lab.stage.shows("log-empty"));
  lab.stage.save("log-kept-back");
  assert_eq!(lab.stage.says("docs: ask box"), ASK);
  lab.stage.click("docs: ask box");
  lab.approve();
  lab.stage.open_docs("box", "3");
  lab.until_shown("no entry", |stage| stage.shows("log a1-1"));
  assert!(!lab.stage.shows("log-state") && !lab.stage.shows("docs-notice") && !lab.stage.shows("docs: ask box"));
  lab.stage.save("log-open");
}

#[test]
fn it_asks_again_when_the_agent_gives_no_answer() {
  let mut lab = Lab::mute();
  let words = lab.stage.details("servers", "box").unwrap();
  assert_eq!(
    words,
    "Approval of box: Approval: no answer yet. The agent has not said whether it still approves this Mako, so this \
     host shows the basics only. The rest comes as soon as it does. You can wait for it, ask again for a new \
     approval, or forget this one."
  );
  lab.stage.save("no-answer");
  // The page of the host has the same box.
  lab.stage.open_live("box");
  assert_eq!(lab.stage.details("host", "box").unwrap(), words);
  assert!(lab.stage.shows("host: forget box"));
  lab.stage.turn_theme(Mode::Dark);
  lab.stage.save("no-answer-page");
  assert_eq!(lab.stage.says("host: ask box"), "Ask again, box");
  lab.stage.click("host: ask box");
  lab.until_shown("no code", |stage| stage.shows("petition code: box"));
  assert_eq!(lab.agent.script().petitions.len(), 1);
}

#[test]
fn it_forgets_an_approval_without_an_answer_and_takes_the_buttons_away_when_one_comes() {
  let mut lab = Lab::mute();
  let forget = "servers: forget box";
  assert_eq!(lab.stage.says(forget), "Forget it, box");
  lab.stage.click(forget);
  assert_eq!(lab.stage.says(forget), "Confirm: forget it, box");
  let question = "Forget this approval? Mako then treats this host as not approved, also if the agent answers later. \
                  The host hears nothing and may still list it. A notice on Servers then says how to take it back there.";
  let words = lab.stage.details("servers", "box").unwrap();
  assert!(words.contains(question) && !words.contains("mako-agent"), "{words}");
  lab.stage.save("no-answer-forget");

  // A late answer ends the question too, and nothing is forgotten.
  lab.agent.speak();
  lab.until_line("Approved");
  assert!(!lab.stage.shows(forget) && !lab.stage.shows("servers: ask box"));
  assert!(lab.stage.monitor.settings().hosts()[0].approval().is_some());

  lab.fall_silent();
  assert_eq!(lab.stage.says(forget), "Forget it, box");
  lab.stage.click(forget);
  lab.stage.click(forget);
  lab.until_shown("it still knows the approval", |stage| {
    stage.read(|mako| mako.hosts[0].approval() == Some(mako_monitor::Approval::Never))
  });
  assert_eq!(lab.stage.monitor.settings().hosts()[0].approval(), None);
  assert!(!lab.stage.shows(forget));
  lab.until_shown("no notice", |stage| !stage.approval_notices().is_empty());
  let id = lab.stage.monitor.left_approvals()[0].id;
  let notices = lab.stage.approval_notices();
  assert_eq!(notices.len(), 1);
  let command = format!("run on the host: mako-agent revoke {id}");
  assert!(notices[0].starts_with("An approval may still be on box") && notices[0].ends_with(&command));
  // The notice alone has the command.
  let words = lab.stage.details("servers", "box").unwrap_or_default();
  assert!(!words.contains("mako-agent"), "{words}");
  lab.stage.save("no-answer-forgotten");
}

#[test]
fn it_says_that_another_name_of_the_same_agent_keeps_the_approval() {
  let mut lab = Lab::mute();
  let box_ = lab.stage.monitor.settings().hosts()[0].clone();
  let alias = Host::new("alias", box_.address(), SourceType::Agent).unwrap();
  let alias = alias.with_approval(box_.approval().cloned());
  lab.stage.monitor.add_host(alias, "").unwrap();
  lab.stage.click("servers: forget box");
  let words = lab.stage.details("servers", "box").unwrap();
  let others = "The host hears nothing. alias is the same agent under another name and keeps using it.";
  assert!(words.contains(others) && !words.contains("notice"), "{words}");
  lab.stage.click("servers: forget box");
  lab.until_shown("it still knows the approval", |stage| {
    stage.read(|mako| mako.hosts[0].approval() == Some(mako_monitor::Approval::Never))
  });
  assert!(lab.stage.monitor.left_approvals().is_empty());
}

#[test]
fn it_counts_the_hosts_that_hold_back_in_changes_and_lookup() {
  let held = |name: &str, events: &[Event]| guarded(name, false, OFFERED, events);
  let approved = [Event::Approval(Heard::Approved(id())), looked()];
  let open = || guarded("open", true, OFFERED, &approved);
  let mut stage = stage(560.0, vec![open(), held("box", &[looked()])]);
  let places = [
    (Screen::Changes, "changes-kept-back", "change log", "change logs"),
    (
      Screen::Lookup,
      "lookup-kept-back",
      "containers and ports",
      "containers and ports",
    ),
  ];
  for (key, place, one, _) in &places {
    stage.open(key.clone());
    let words = stage.says(place);
    assert!(words.starts_with(&format!("1 host holds its {one} back")), "{words}");
    assert!(
      words.contains("box shows that only to a Mako that it approved."),
      "{words}"
    );
    stage.save(&format!("{place}-one"));
  }
  // The list from before still shows, and says when it is from.
  assert!(stage.shows("box container jellyfin"));
  assert!(stage.says("lookup host box").contains("Its list is from the last look"));

  let set = |stage: &mut Stage, hosts: Vec<HostState>| {
    stage.cx.update(|cx| {
      stage.mako.update(cx, |mako, cx| {
        mako.hosts = hosts;
        cx.notify();
      })
    });
    stage.draw();
  };
  set(&mut stage, vec![open(), held("box", &[looked()]), held("attic", &[])]);
  for (key, place, _, more) in &places {
    stage.open(key.clone());
    let words = stage.says(place);
    assert!(words.starts_with(&format!("2 hosts hold their {more} back")), "{words}");
    assert!(words.contains("box and attic show those only"), "{words}");
    for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
      stage.turn_theme(mode);
      stage.save(&format!("{place}-{name}"));
    }
    stage.scale_text(1.5);
    for id in [(*place).to_owned(), format!("{place}-servers")] {
      let bounds = stage.area(&id);
      assert!(
        bounds.left() >= px(0.0) && bounds.right() <= px(560.0),
        "{id}: {bounds:?}"
      );
    }
    stage.capture(&format!("{place}-large"));
    stage.scale_text(1.0);
  }
  stage.click("lookup-kept-back-servers");
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Servers);

  // No host has anything to show, and nothing says that Mako looked and found none.
  set(&mut stage, vec![held("box", &[]), held("attic", &[])]);
  stage.open(Screen::Changes);
  assert!(stage.shows("changes-kept-back") && !stage.shows("changes-empty"));
  stage.save("changes-kept-back-all");
  stage.open(Screen::Lookup);
  assert!(stage.shows("lookup-kept-back"));
  assert!(!stage.shows("lookup-empty") && !stage.shows("lookup-count"));
  stage.save("lookup-kept-back-all");
  let empty = Look::new(mako_model::now(), Inventory::default());
  set(&mut stage, vec![held("box", &[Event::Look(Ok(Box::new(empty)))])]);
  stage.open(Screen::Overview);
  stage.open(Screen::Lookup);
  assert!(stage.shows("lookup-kept-back") && !stage.shows("lookup-empty"));

  set(&mut stage, vec![open()]);
  for (key, place, ..) in &places {
    stage.open(key.clone());
    assert!(stage.label(place).is_none(), "{place}");
    stage.save(&format!("{place}-none"));
  }
}

#[test]
fn it_goes_by_keyboard_to_the_buttons_in_the_docs_and_in_changes() {
  let (mut lab, _docs) = held();
  lab.stage.open(Screen::Changes);
  lab.until_shown("no box", |stage| stage.shows("changes-kept-back"));
  // "Add an entry" comes right after the box.
  let add = (1..=40).any(|_| {
    lab.stage.press(&["tab"]);
    lab.stage.find("log-add".into()).unwrap().focused() == Some(true)
  });
  assert!(add, "no way to the button after the box");
  lab.stage.press(&["shift-tab", "enter"]);
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Servers);
  // The tabs of the docs have the keyboard first.
  let asks = (1..=4).any(|steps| {
    lab.stage.open(Screen::Overview);
    lab.stage.open_docs("box", "1");
    assert!(lab.stage.shows("docs: ask box"));
    lab.stage.press(&vec!["tab"; steps]);
    lab.stage.press(&["enter"]);
    !lab.stage.monitor.petitions().is_empty()
  });
  assert!(asks, "no request");
  assert_eq!(lab.stage.read(|mako| mako.screen.clone()), Screen::Servers);
}

#[test]
fn it_keeps_notes_of_a_host_that_holds_back() {
  let (mut lab, docs) = held();
  lab.stage.open_docs("box", "1");
  assert!(lab.stage.says("no-facts").contains("Notes still work."));
  lab.until_shown("no notes yet", |stage| stage.shows("start-notes"));
  lab.stage.press(&["e"]);
  lab.stage.write("Kept by hand ");
  let save = if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" };
  lab.stage.press(&[save]);
  lab.until_shown("not saved", |stage| {
    let status = stage.label("notes-status");
    status.is_some_and(|status| status.starts_with("Saved at "))
  });
  let file = docs.path().join("box/notes.md");
  let text = std::fs::read_to_string(&file).unwrap();
  assert!(text.contains("Kept by hand "), "{text}");
  lab.stage.click("cancel-notes");
  assert!(lab.stage.shows("notes 0") && lab.stage.shows("no-facts"));

  // What another program wrote shows too.
  std::fs::write(&file, "# From elsewhere\n").unwrap();
  lab.stage.open(Screen::Overview);
  lab.stage.open_docs("box", "1");
  lab.until_shown("the old notes", |stage| {
    stage
      .label("notes 0")
      .is_some_and(|words| words.contains("From elsewhere"))
  });
  lab.stage.save("notes-kept-back");
}

#[test]
fn it_offers_approval_where_an_update_needs_it() {
  let words = |stage: &mut Stage, name: &str| stage.says(&format!("servers: agent {name}"));
  let button = |stage: &mut Stage, name: &str| stage.label(&format!("servers: update {name}"));
  let failed = Event::Update(mako_model::Update {
    attempt: 1,
    state: UpdateState::Failed(mako_model::Update::KEPT_BACK.into()),
  });
  let hosts = vec![
    guarded("box", false, OFFERED, &[]),
    guarded("failed", false, OFFERED, &[failed]),
    guarded("no-offer", false, Some(Offer::Unavailable), &[]),
    guarded("lost", true, OFFERED, &[Event::Approval(Heard::NotApproved)]),
    guarded("open", true, OFFERED, &[Event::Approval(Heard::Approved(id()))]),
  ];
  let mut stage = stage(1360.0, hosts);
  stage.press(&["s"]);
  let needs = "This agent takes the order to update only from a Mako that it approved.";
  for (name, can_ask) in [("box", true), ("failed", true), ("no-offer", false), ("lost", false)] {
    let said = words(&mut stage, name);
    assert!(
      said.contains(needs) && said.contains("un mako-agent update on the host."),
      "{said}"
    );
    let expected = can_ask.then(|| format!("Ask for approval, {name}"));
    assert_eq!(button(&mut stage, name), expected, "{name}");
  }
  assert!(!words(&mut stage, "open").contains(needs));
  assert!(button(&mut stage, "open").unwrap().starts_with("Update"));
  stage.save("kept-back-servers");
  stage.turn_theme(Mode::Dark);
  stage.save("kept-back-servers-dark");
}

#[test]
fn it_says_on_servers_what_shows_and_what_approval_opens() {
  let hosts = vec![
    guarded("box", false, OFFERED, &[]),
    agent("older", false, OLD, OFFERED, &[]),
    guarded("open", true, OFFERED, &[Event::Approval(Heard::Approved(id()))]),
    guarded("mute", true, OFFERED, &[Event::Approval(Heard::NoAnswer)]),
  ];
  let mut stage = stage(1360.0, hosts);
  stage.press(&["s"]);
  let title = "Not approved: shows the basics only";
  assert_eq!(stage.line("box").unwrap(), line("box", title));
  assert_eq!(stage.line("older").unwrap(), line("older", "Not approved"));
  assert_eq!(stage.line("open").unwrap(), line("open", "Approved"));
  assert_eq!(stage.line("mute").unwrap(), line("mute", "Approval: no answer yet"));
  let open = stage.find("servers: open older".into()).unwrap();
  assert_eq!(open.role(), Some(Role::Note));
  assert_eq!(
    open.label().unwrap(),
    "Shows everything to anyone on its network until it is updated."
  );
  for name in ["box", "open", "mute"] {
    assert!(stage.find(format!("servers: open {name}")).is_none(), "{name}");
  }
  stage.click("approval line box");
  assert_eq!(
    stage.details("servers", "box").unwrap(),
    format!("Approval of box: {title}. {OPENS}")
  );
  stage.save("kept-back-approval");
  stage.resize(560.0, 2400.0);
  stage.turn_theme(Mode::Dark);
  stage.scale_text(1.5);
  stage.capture("kept-back-approval-large");
}

#[test]
fn it_says_so_on_the_page_of_a_host_and_offers_the_approval() {
  let approved = Event::Approval(Heard::Approved(id()));
  let whole = Event::Snapshot(Box::new(snapshot()));
  let hosts = vec![
    guarded("box", false, OFFERED, &[]),
    guarded("old", false, OFFERED, &[looked()]),
    guarded("open", true, OFFERED, &[approved, whole, looked()]),
  ];
  let mut stage = stage(1360.0, hosts);
  for (width, height, scale, mode) in [
    (1360.0, 2400.0, 1.0, Mode::Dark),
    (560.0, 4000.0, 1.0, Mode::Light),
    (560.0, 5600.0, 1.5, Mode::Dark),
    (560.0, 5600.0, 1.5, Mode::Light),
  ] {
    stage.turn_theme(mode);
    stage.resize(width, height);
    stage.scale_text(scale);
    let shot = |page: &str| format!("page-{page}-{width}-{scale}-{mode:?}");
    let fits = |stage: &mut Stage, id: &str| {
      let bounds = stage.area(id);
      assert!(
        bounds.left() >= px(0.0) && bounds.right() <= px(width),
        "{id}: {bounds:?}"
      );
    };
    stage.open_live("box");
    let words = stage.says("tasks-kept-back");
    assert_eq!(words, format!("This host shows its processes {ONLY}. {OPENS}"));
    assert_eq!(stage.says("tasks: ask box"), ASK);
    fits(&mut stage, "tasks: ask box");
    stage.capture(&shot("tasks"));
    for (tab, id, what) in [
      ("1", "no-facts", "hardware"),
      ("2", "no-software", "software, containers and ports"),
    ] {
      stage.open_docs("box", tab);
      let words = stage.says(id);
      assert!(
        words.starts_with(&format!("This host shows its {what} {ONLY}")),
        "{words}"
      );
      assert_eq!(stage.says("docs: ask box"), ASK);
      fits(&mut stage, "docs: ask box");
      stage.capture(&shot(what));
      // What came before still shows, with the day that it is from.
      stage.open_docs("old", tab);
      assert!(!stage.shows(id));
      let words = stage.says("docs-notice");
      assert!(words.contains(what) && words.contains("last look"), "{words}");
      assert!(words.contains("need") && words.contains("approval"), "{words}");
      fits(&mut stage, "docs: ask old");
      stage.capture(&shot(&format!("old {what}")));
      stage.open_docs("open", tab);
      assert!(!stage.shows(id) && !stage.shows("docs-notice") && !stage.shows("docs: ask open"));
    }
    stage.open_docs("open", "1");
    stage.capture(&shot("open docs"));
    stage.open_live("open");
    assert!(!stage.shows("tasks-kept-back") && !stage.shows("tasks: ask open"));
    stage.capture(&shot("open tasks"));
  }
}

#[test]
fn it_says_why_with_no_dead_button_when_it_cannot_ask() {
  let heard = |heard: Heard| [Event::Approval(heard), looked()];
  let hosts = vec![
    guarded("no-offer", false, Some(Offer::Unavailable), &[looked()]),
    guarded("unlisted", true, OFFERED, &heard(Heard::NotApproved)),
    guarded("mute", true, OFFERED, &heard(Heard::NoAnswer)),
    guarded("other", true, OFFERED, &[looked(), certificate_changed()]),
  ];
  let mut stage = stage(1360.0, hosts);
  for (name, why) in [
    ("no-offer", "This agent cannot offer approval now."),
    ("unlisted", "This host no longer lists this Mako."),
    (
      "mute",
      "Approval: no answer yet. The box at the top of this page says more.",
    ),
    ("other", "Approval on hold: the certificate changed."),
  ] {
    stage.open_live(name);
    let words = stage.says("tasks-kept-back");
    assert!(words.contains(why), "{name}: {words}");
    assert!(stage.find(format!("tasks: ask {name}")).is_none(), "{name}");
    stage.capture(&format!("why-{name}"));
    stage.open_docs(name, "1");
    let words = stage.says("docs-notice");
    assert!(words.contains(why) && words.contains("last look"), "{name}: {words}");
    assert!(stage.find(format!("docs: ask {name}")).is_none(), "{name}");
    stage.capture(&format!("why-docs-{name}"));
  }
  assert!(
    stage
      .says("docs-notice")
      .starts_with("Mako takes no docs from this agent, since its certificate changed.")
  );
}

#[test]
fn it_names_only_what_the_approval_of_this_host_opens() {
  let host = |name: &str, looks: bool, orders: UpdateOrders| {
    let greeting = greeting(true, Some(looks), OFFERED, Some(orders));
    guarded(name, false, OFFERED, &[greeting])
  };
  let hosts = vec![
    host("no-docs", false, UpdateOrders::Accepted),
    host("no-update", true, UpdateOrders::Off),
    host("neither", false, UpdateOrders::Off),
  ];
  let mut stage = stage(1360.0, hosts);
  for (name, what) in [
    (
      "no-docs",
      "its processes, readings faster than once a second, and the update of its agent from here.",
    ),
    (
      "no-update",
      "its processes, hardware, software, containers, open ports and change log, and readings faster than once a \
       second.",
    ),
    ("neither", "its processes, and readings faster than once a second."),
  ] {
    let what = format!("Approval opens what this host keeps back: {what} The basics show without it");
    stage.open(Screen::Servers);
    stage.click(SharedString::from(format!("approval line {name}")));
    let words = stage.details("servers", name).unwrap();
    assert!(words.contains(&what), "{words}");
    stage.open_live(name);
    let words = stage.says("tasks-kept-back");
    assert!(words.contains(&what), "{words}");
  }
}

#[test]
fn it_says_that_a_first_look_may_need_an_approval() {
  let gone = Event::Disconnected {
    cause: mako_model::Cause::NoAnswer,
    reason: "no route to host".into(),
    stop: None,
  };
  let approved = Event::Approval(Heard::Approved(id()));
  let hosts = vec![
    guarded("box", false, OFFERED, std::slice::from_ref(&gone)),
    guarded("open", true, OFFERED, &[approved, gone]),
  ];
  let mut stage = stage(1360.0, hosts);
  for (tab, place) in [("1", "no-facts"), ("2", "no-software")] {
    for (name, needs) in [("box", true), ("open", false)] {
      stage.open_docs(name, tab);
      let words = stage.says(place);
      assert!(words.contains("They show here after its first look."), "{words}");
      let says_so = words.contains("Its agent may have to approve this Mako before that.");
      assert_eq!(says_so, needs, "{name}: {words}");
    }
  }
}

#[test]
fn it_says_what_an_older_agent_shows_to_anyone() {
  let host = |name: &str, looks: Option<bool>, orders: Option<UpdateOrders>| {
    let offer = looks.and(OFFERED);
    agent(name, false, OLD, offer, &[greeting(false, looks, offer, orders)])
  };
  let accepted = Some(UpdateOrders::Accepted);
  // The first is one at 26.12.1, and the second one at 26.12.2.
  let hosts = vec![
    host("token", None, None),
    host("no-looks", None, accepted),
    host("older", Some(true), accepted),
    host("no-docs", Some(false), accepted),
  ];
  let mut stage = stage(1360.0, hosts);
  stage.open(Screen::Servers);
  for (name, what) in [
    ("token", None),
    ("no-looks", Some("everything")),
    ("older", Some("everything")),
    ("no-docs", Some("everything but its docs")),
  ] {
    let expected = what.map(|what| format!("Shows {what} to anyone on its network until it is updated."));
    assert_eq!(stage.label(&format!("servers: open {name}")), expected, "{name}");
  }
  stage.click("approval line no-docs");
  let words = stage.details("servers", "no-docs").unwrap();
  assert!(
    words.contains("This agent shows everything but its docs to anyone"),
    "{words}"
  );
}

#[test]
fn it_says_that_the_change_log_is_held_back_with_no_docs_folder_too() {
  let approved = Event::Approval(Heard::Approved(id()));
  let hosts = vec![
    guarded("box", false, OFFERED, &[]),
    guarded("open", true, OFFERED, &[approved, looked()]),
  ];
  let mut stage = stage(1360.0, hosts);
  stage.open_docs("box", "3");
  assert!(stage.shows("docs-first-use"));
  let words = stage.says("log-state");
  assert!(
    words.starts_with(&format!("This host shows its change log {ONLY}")),
    "{words}"
  );
  assert_eq!(stage.says("docs: ask box"), ASK);
  stage.save("log-kept-back-no-folder");
  stage.open_docs("open", "3");
  assert!(stage.shows("docs-first-use") && !stage.shows("log-state"));
}

#[test]
fn it_gives_a_changed_certificate_as_the_reason_everywhere() {
  // An agent at 26.12.4 takes the order from any Mako.
  let older = greeting(false, Some(true), OFFERED, Some(UpdateOrders::Accepted));
  let other = || guarded("other", true, OFFERED, &[certificate_changed(), older.clone()]);
  let mut stage = stage(1360.0, vec![other()]);
  let places = [
    (Screen::Changes, "changes-kept-back"),
    (Screen::Lookup, "lookup-kept-back"),
  ];
  let why = "Mako takes no docs from other, since its certificate changed.";
  for (screen, place) in &places {
    stage.open(screen.clone());
    let words = stage.says(place);
    assert!(words.starts_with("Mako gets no new ") && words.contains(why), "{words}");
    assert!(!words.contains("only to a Mako"), "{words}");
  }
  stage.save("lookup-other-certificate");
  assert!(
    stage
      .says("lookup host other")
      .contains("Mako takes no docs from this agent, since its certificate changed.")
  );
  stage.open(Screen::Servers);
  let words = stage.says("servers: agent other");
  assert!(
    words.contains("Mako sends no order to an agent with another certificate. Run mako-agent update on the host."),
    "{words}"
  );
  assert!(!words.contains("only from a Mako"), "{words}");

  // Each host has its own reason.
  let hosts = vec![other(), guarded("box", false, OFFERED, &[])];
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.hosts = hosts;
      cx.notify();
    })
  });
  stage.draw();
  for (screen, place) in &places {
    stage.open(screen.clone());
    let words = stage.says(place);
    assert!(
      words.contains(why) && words.contains("box shows that only to a Mako that it approved."),
      "{words}"
    );
  }
  stage.save("lookup-two-reasons");
}

#[test]
fn it_says_nothing_of_it_while_an_approved_host_connects() {
  let approved = Event::Approval(Heard::Approved(id()));
  // The agent has greeted Mako, then answered, and only then sends everything.
  let steps = [
    vec![],
    vec![approved.clone()],
    vec![approved, Event::Snapshot(Box::new(snapshot())), looked()],
  ];
  for events in steps {
    let mut stage = stage(1360.0, vec![guarded("box", true, OFFERED, &events)]);
    stage.open_live("box");
    assert!(!stage.shows("tasks-kept-back") && !stage.shows("tasks: ask box"));
    if events.len() < 2 {
      assert!(stage.says("tasks-empty").contains("Waiting for its first reading."));
    }
    stage.open_docs("box", "1");
    assert!(!stage.shows("docs: ask box") && !stage.shows("docs-notice"));
    if let Some(words) = stage.label("no-facts") {
      assert!(!words.contains(ONLY), "{words}");
    }
    stage.open(Screen::Lookup);
    assert!(stage.label("lookup-kept-back").is_none());
    stage.open(Screen::Servers);
    assert!(!stage.line("box").unwrap().contains("basics"));
  }
}
