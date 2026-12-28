use gpui_kit::{App, Window};
use mako_config::LeftReason;
use mako_model::{ApprovalId, GaveUp, Outcome};
use mako_monitor::{Approval, LostApproval};
use mako_sources::{
  Approval as Heard,
  agent_stand_in::Reaction,
  stand_in::{CODE, NEWEST, OWNER, PASSWORD, StandIn as TrueNas},
};
use pretty_assertions::assert_eq;

use super::{
  approvals::{LONG_NAME, Lab, OFFERED, VERSION, agent, certificate_changed, id, line},
  *,
};

const GIVE_UP: &str = "servers: give-up box";
const NOW: &str = "servers: give-up-now box";
const QUESTION: &str = "Give up the approval of box? Features that need approval stop on this host. Stats go on. You \
                        can ask again later.";
const REMOVE: &str = "remove-box";
const TELLS: &str = "Remove box? “Confirm” removes it and gives up its approval: Mako tells the agent to take this \
                     Mako off its list.";

impl Lab {
  /// Adds this agent once more, under another name.
  fn add_alias(&mut self) {
    let known = self.stage.monitor.settings().hosts()[0].approval().cloned();
    let address = self.agent.address.replace("127.0.0.1", "localhost");
    let host = Host::new("alias", &address, SourceType::Agent).unwrap();
    self.stage.monitor.add_host(host.with_approval(known), "").unwrap();
    self.stage.wait("no alias", |stage| {
      stage.refresh_now();
      stage.line("alias") == Some(line("alias", "Approved"))
    });
  }

  fn id(&self) -> ApprovalId {
    self.stage.monitor.settings().hosts()[0].approval().unwrap().id
  }

  fn is_told(&self) -> bool {
    self.agent.script().heard.concat().contains("give_up")
  }

  fn left(&self) -> Vec<LeftReason> {
    let left = self.stage.monitor.left_approvals();
    left.iter().map(|left| left.why).collect()
  }

  /// Waits until Mako knows this, and lets the screen not know it yet.
  fn until_known(&mut self, is_so: impl Fn(&HostState) -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !is_so(&self.stage.monitor.hosts()[0]) {
      assert!(std::time::Instant::now() < deadline, "Mako never knew");
      std::thread::sleep(Duration::from_millis(20));
    }
  }

  fn until_told(&mut self) {
    self.stage.wait("still telling", |stage| {
      stage.refresh_now();
      !stage.shows("telling-0")
    });
  }

  fn words(&mut self) -> String {
    self.stage.details("servers", "box").unwrap()
  }
}

impl Stage {
  /// Lets the settings file fail, or work again.
  fn block_settings(&self, is_blocked: bool) {
    let path = self.folder.path().join("config.toml");
    let kept = self.folder.path().join("kept.toml");
    if is_blocked {
      std::fs::rename(&path, &kept).unwrap();
      std::fs::create_dir(&path).unwrap();
    } else {
      std::fs::remove_dir(&path).unwrap();
      std::fs::rename(&kept, &path).unwrap();
    }
  }

  fn has_key(&mut self, id: &str) -> bool {
    self.find(id.to_owned()).unwrap().focused() == Some(true)
  }

  /// Presses a button, and shows the next frame without waiting for the work that starts.
  fn press_only(&mut self, id: &'static str) {
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        window.click(id, cx);
        window.render_frame(cx);
      })
      .unwrap();
  }

  fn refresh_now(&mut self) {
    let mako = self.mako.clone();
    self.cx.update(|cx| mako.update(cx, |mako, cx| mako.refresh(cx)));
    self.draw();
  }

  fn type_into(&mut self, label: &str, text: &str) {
    let input = self.read(|mako| mako.servers.field_named(label));
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        input.update(cx, |input, cx| {
          input.set_value("", window, cx);
          input.focus(window, cx);
        });
      })
      .unwrap();
    self.draw();
    self.write(text);
  }
}

fn not_saved() -> Reaction {
  Reaction::Say(Outcome::GaveUp(GaveUp::Gone {
    not_saved: Some("no space".into()),
  }))
}

#[test]
fn it_asks_anew_when_a_removal_would_do_something_else() {
  type Change = fn(&mut Lab);
  let leave: Change = |lab| {
    lab.agent.leave();
    lab.until_known(|host| !host.is_online());
  };
  let come_back: Change = |lab| {
    lab.agent.return_as(VERSION);
    lab.until_known(|host| host.is_online() && host.approval() == Some(Approval::Approved));
  };
  let take_back: Change = |lab| {
    lab.agent.take_back();
    lab.until_known(|host| host.approval() == Some(Approval::Lost(LostApproval::NotListed)));
  };
  let approve: Change = |lab| {
    let key = mako_config::load_key(&*lab.stage.keyring).unwrap().unwrap();
    let known = lab.agent.approve(key.public());
    let host = Host::new("box", &lab.agent.address, SourceType::Agent).unwrap();
    let host = host.with_approval(Some(known));
    lab.stage.monitor.remove_host("box").unwrap();
    lab.stage.monitor.add_host(host, "").unwrap();
    lab.until_known(|host| host.approval() == Some(Approval::Approved));
  };
  let list_again: Change = |lab| {
    let key = mako_config::load_key(&*lab.stage.keyring).unwrap().unwrap();
    let id = lab.id();
    lab.agent.script().approved.push((*key.public(), id));
    lab.agent.hang_up();
    lab.until_known(|host| host.approval() == Some(Approval::Approved));
  };
  let nothing: Change = |_| {};
  let stays = "Remove box? Its approval stays on the host, since the host is offline and Mako cannot tell it.";
  let plain = "Remove box? “Confirm” removes it. Mako knows of no approval that stays on the host.";
  let changes: [(bool, Change, Change, &str); 5] = [
    (true, nothing, leave, stays),
    (true, leave, come_back, TELLS),
    (true, nothing, take_back, plain),
    (false, nothing, approve, TELLS),
    (true, take_back, list_again, TELLS),
  ];
  for (is_approved, prepare, change, words) in changes {
    let mut lab = Lab::with(is_approved);
    prepare(&mut lab);
    lab.stage.refresh_now();
    lab.stage.click(REMOVE);
    change(&mut lab);
    lab.stage.click(REMOVE);
    let shown = lab.words();
    let changed = "This changed while you looked, so “Confirm” did nothing. Read it again and choose.";
    assert!(shown.contains(&format!("{changed} {words}")), "{shown}");
    assert_eq!(lab.stage.monitor.settings().hosts().len(), 1);
    assert!(!lab.is_told() && lab.left().is_empty());
    lab.stage.click(REMOVE);
    lab.stage.wait_for_hosts(&[]);
  }
}

#[test]
fn it_gives_up_an_approval_and_keeps_the_host() {
  let mut lab = Lab::with(true);
  lab.stage.click("approval line box");
  lab.stage.click(GIVE_UP);
  assert!(lab.words().ends_with(QUESTION), "{}", lab.words());
  assert!(lab.stage.has_key("servers: approval box"));
  lab.stage.save("give-up-question");
  // "Keep it" is the second button.
  lab.stage.press(&["tab", "tab", "enter"]);
  assert_eq!(
    lab.words(),
    format!(
      "Approval of box: Approved. This host approved this Mako. ID {}.",
      lab.id()
    )
  );
  assert!(lab.stage.has_key("approval line box") && !lab.is_told());

  lab.add_alias();
  lab.stage.click(GIVE_UP);
  let both = "alias is the same agent under another name, and loses the approval too.";
  assert!(lab.words().ends_with(&format!("{QUESTION} {both}")), "{}", lab.words());
  lab.stage.press_only(NOW);
  let telling = lab.words();
  assert!(
    telling.ends_with("Telling box to take this Mako off its list…"),
    "{telling}"
  );
  assert_eq!(lab.stage.find(GIVE_UP.into()).unwrap().disabled(), Some(true));
  lab.stage.capture("give-up-telling");
  for name in ["box", "alias"] {
    lab.stage.wait(name, |stage| {
      stage.cx.advance_clock(Duration::from_millis(500));
      stage.draw();
      stage.line(name) == Some(line(name, "Not approved"))
    });
  }
  assert!(lab.stage.has_key("approval line box"));
  assert!(lab.agent.script().approved.is_empty() && lab.left().is_empty());
  assert_eq!(lab.stage.monitor.settings().hosts().len(), 2);
}

#[test]
fn it_keeps_a_host_that_it_cannot_remove() {
  let mut lab = Lab::with(true);
  lab.stage.click(REMOVE);
  lab.stage.block_settings(true);
  lab.stage.click(REMOVE);
  let words = lab.words();
  let failed = "Mako could not remove box: its settings could not be saved. The host stays, with its approval, and \
                nothing went to the agent.";
  assert!(words.ends_with(failed), "{words}");
  assert!(lab.stage.read(|mako| mako.error.is_some()) && !lab.is_told());
  assert_eq!(lab.stage.monitor.hosts().len(), 1);
  lab.stage.save("remove-failed");
  // The line of the host puts it away.
  lab.stage.click("approval line box");
  assert_eq!(lab.stage.details("servers", "box"), None);
}

#[test]
fn it_leaves_a_notice_when_another_source_takes_over() {
  let mut lab = Lab::with(true);
  let id = lab.id();
  let server = lab.runtime.block_on(TrueNas::start(NEWEST));
  lab.stage.click("edit-box");
  assert_eq!(lab.stage.label("source-words"), None);
  lab.stage.click("SSH");
  let words = "box approved this Mako. With another source the approval stays on the host, and Mako can no longer \
               give it up. To give it up first: Cancel, then press “Give up approval” in its row.";
  assert_eq!(lab.stage.label("source-words").unwrap(), words);
  lab.stage.save("give-up-form");

  // A sign-in that fails, and one that needs a code.
  lab.stage.click("TrueNAS API");
  assert_eq!(lab.stage.label("source-words").unwrap(), words);
  let address = server.address.clone();
  lab.stage.type_into("Address", &address);
  lab.stage.type_into("TrueNAS username", OWNER);
  lab.stage.type_into("Password", "wrong");
  lab.stage.press(&["enter"]);
  lab.stage.wait("no failure", |stage| stage.shows("save-host"));
  assert!(lab.left().is_empty() && !lab.stage.shows("approval-notice-0"));
  server.script().asks_for_code = true;
  lab.stage.type_into("Password", PASSWORD);
  lab.stage.press(&["enter"]);
  lab.stage.wait("no code", |stage| stage.shows("send-code"));
  assert!(lab.left().is_empty());
  lab.stage.write(CODE);
  lab.stage.press(&["enter"]);
  lab.stage.wait("no notice", |stage| stage.shows("approval-notice-0"));
  let notices = lab.stage.approval_notices();
  let address = &lab.agent.address;
  assert_eq!(notices.len(), 1);
  assert!(
    notices[0].starts_with(&format!(
      "The approval is still on box ({address}). The host reports in another way now."
    )),
    "{notices:?}"
  );
  assert!(notices[0].ends_with(&format!("mako-agent revoke {id}")));
}

#[test]
fn it_removes_a_host_as_the_user_chose() {
  // Two presses, and the agent has given it up.
  let mut lab = Lab::with(true);
  lab.stage.click(REMOVE);
  assert!(lab.words().ends_with(TELLS), "{}", lab.words());
  lab.stage.save("remove-question");
  lab.agent.script().reaction = Reaction::Silent;
  lab.stage.click(REMOVE);
  lab.stage.wait_for_hosts(&[]);
  let telling = format!(
    "Telling box ({}) to take this Mako off its list… You can go on working.",
    lab.agent.address
  );
  assert_eq!(lab.stage.approval_notices(), [telling]);
  lab.until_told();
  assert_eq!(lab.left(), [LeftReason::NoAnswer]);

  let mut lab = Lab::with(true);
  lab.stage.click(REMOVE);
  lab.stage.click(REMOVE);
  lab.stage.wait_for_hosts(&[]);
  lab.until_told();
  assert!(lab.agent.script().approved.is_empty());
  assert!(lab.stage.approval_notices().is_empty());

  // Keep the host, and then leave the approval on it.
  let mut lab = Lab::with(true);
  lab.stage.click(REMOVE);
  lab.stage.click("servers: keep-host box");
  assert_eq!(lab.stage.label(REMOVE).unwrap(), "Remove box");
  assert_eq!(lab.stage.details("servers", "box"), None);
  lab.stage.click(REMOVE);
  lab.stage.click("servers: remove-only box");
  lab.stage.wait_for_hosts(&[]);
  assert_eq!(lab.left(), [LeftReason::Removed]);
  assert!(!lab.is_told() && lab.agent.script().approved.len() == 1);
  assert_eq!(lab.stage.approval_notices().len(), 1);

  // The host is away.
  let mut lab = Lab::with(true);
  lab.agent.leave();
  lab.until_known(|host| !host.is_online());
  lab.stage.refresh_now();
  lab.stage.click(REMOVE);
  assert!(lab.words().ends_with(&format!(
    "To end it there, run on the host: mako-agent revoke {}",
    lab.id()
  )));
  lab.stage.click(REMOVE);
  lab.stage.wait_for_hosts(&[]);
  assert_eq!(lab.left(), [LeftReason::NotTold]);

  // Another host in the list is the same agent.
  let mut lab = Lab::with(true);
  lab.add_alias();
  lab.stage.click(REMOVE);
  let words = "Remove box? “Confirm” removes it. alias is the same agent under another name and keeps using the \
               approval, so Mako leaves it on the host.";
  assert!(lab.words().ends_with(words), "{}", lab.words());
  assert!(!lab.stage.shows("servers: remove-only box"));
  let details = |_, window: &mut Window, cx: &mut App| {
    let mako = lab.stage.mako.clone();
    mako.update(cx, |mako, cx| mako.approvals.focus_details("box", window, cx));
  };
  lab.stage.cx.update_window(lab.stage.window, details).unwrap();
  lab.stage.draw();
  // From the keyboard, which goes on in the next row, and then on "+ Add host".
  lab.stage.press(&["shift-tab", "enter"]);
  lab.stage.wait_for_hosts(&["alias"]);
  assert!(!lab.is_told() && lab.left().is_empty());
  assert!(lab.stage.has_key("edit-alias"));
  lab.stage.press(&["tab", "enter", "enter"]);
  lab.stage.wait_for_hosts(&[]);
  assert!(lab.stage.has_key("add-host"));
}

#[test]
fn it_says_how_giving_up_failed() {
  let mut lab = Lab::with(true);
  lab.stage.click("approval line box");
  let give_up = |lab: &mut Lab, reaction: Reaction| {
    lab.agent.script().reaction = reaction;
    if !lab.stage.shows(NOW) {
      lab.stage.click(GIVE_UP);
    }
    lab.stage.click(NOW);
  };
  give_up(&mut lab, Reaction::Silent);
  let words = "box did not answer within 5 seconds. The approval may be gone or not. Mako shows what the agent says at \
               its next connection.";
  assert!(lab.words().ends_with(words), "{}", lab.words());
  assert_eq!(lab.stage.label(NOW).unwrap(), "Try again, box");
  lab.stage.save("give-up-no-answer");
  lab.stage.click("servers: close box");
  assert!(lab.stage.shows(GIVE_UP));

  give_up(&mut lab, not_saved());
  let words = "box took this Mako off its list, but could not save that. The approval would come back when the agent \
               restarts. The agent says: “no space”";
  assert!(lab.words().ends_with(words), "{}", lab.words());
  // "Remove" is honest about it as well.
  lab.stage.click(REMOVE);
  assert!(
    lab
      .words()
      .contains("since the agent could not save that it took this Mako off its list")
  );
  lab.stage.click("servers: keep-host box");

  let mut lab = Lab::with(true);
  lab.stage.click("approval line box");
  lab.stage.block_settings(true);
  give_up(&mut lab, Reaction::Act);
  let words = "box took this Mako off its list, but Mako could not save that. Mako uses the approval no more. Forget \
               it to clear it here.";
  assert!(lab.words().contains(words), "{}", lab.words());
  let forget = "servers: forget-now box";
  lab.stage.click(forget);
  assert!(
    lab
      .words()
      .contains("Mako could not save that: its config file may not be written.")
  );
  lab.stage.block_settings(false);
  lab.stage.click(forget);
  lab.until_line("Not approved");
}

#[test]
fn it_shows_nothing_for_a_new_name_or_address() {
  let mut lab = Lab::with(true);
  let address = lab.agent.address.replace("127.0.0.1", "localhost");
  let host = Host::new("crate", &address, SourceType::Agent).unwrap();
  lab.stage.monitor.edit_host("box", host, "").unwrap();
  lab.stage.wait("not approved", |stage| {
    stage.refresh_now();
    stage.line("crate") == Some(line("crate", "Approved"))
  });
  assert!(lab.stage.approval_notices().is_empty());
}

#[test]
fn it_shows_why_mako_cannot_give_it_up() {
  let approved = Event::Approval(Heard::Approved(id()));
  let gone = Event::Disconnected {
    cause: Cause::NoAnswer,
    reason: "No route to host".into(),
    stop: None,
  };
  let hosts = || {
    vec![
      agent(LONG_NAME, true, VERSION, OFFERED, std::slice::from_ref(&approved)),
      agent("away", true, VERSION, OFFERED, &[approved.clone(), gone.clone()]),
      agent("cert", true, VERSION, OFFERED, &[certificate_changed()]),
      agent("never", false, VERSION, OFFERED, &[]),
    ]
  };
  for (width, mode) in [(1360.0, Mode::Light), (560.0, Mode::Dark)] {
    let mut stage = Stage::with_size(width, 1700.0, hosts());
    stage.turn_theme(mode);
    stage.press(&["s"]);
    if width > 600.0 {
      stage.click("approval line away");
    }
    let mako = stage.mako.clone();
    let ask = |_, window: &mut Window, cx: &mut App| {
      mako.update(cx, |mako, cx| mako.ask_to_give_up(LONG_NAME, window, cx));
    };
    stage.cx.update_window(stage.window, ask).unwrap();
    stage.draw();
    let details = stage.find(format!("servers: approval {LONG_NAME}")).unwrap();
    assert!(details.bounds().right() <= px(width));
    let cert = stage.details("servers", "cert").unwrap();
    let why = "Mako cannot give this approval up from here, since its certificate changed. To end it, run on the \
               host: mako-agent revoke 3fa9c21e";
    assert!(cert.contains(why), "{cert}");
    if let Some(away) = stage.details("servers", "away") {
      assert!(
        away.contains("since the host is offline. To end it, run on the host:"),
        "{away}"
      );
    }
    stage.save(&format!("give-up-{width}"));
  }
}
