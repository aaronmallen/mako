use gpui_kit::Role;
use mako_model::Ending;
use mako_monitor::{Petition, PetitionEnd, PetitionStep};
use mako_sources::RequestEnd;
use pretty_assertions::assert_eq;

use super::{
  approvals::{Lab, OFFERED, VERSION, agent, line},
  *,
};

const ASK: &str = "servers: ask box";
const CODE: &str = "7KQM-2XRD";
const ID: &str = "3fa9c21e";
const QUESTION: &str = "petition question: box";

impl Lab {
  /// Asks and waits for the code at the host.
  fn ask(&mut self) {
    if !self.stage.shows(ASK) {
      self.stage.click("approval line box");
    }
    self.stage.click(ASK);
    self.until("no code", |stage| stage.shows("petition code: box"));
  }

  /// Somebody at the host says yes to the code.
  fn confirm(&mut self) {
    let id = self.agent.script().petitions[0].id;
    self.agent.confirm(id);
    self.until("no question", |stage| stage.shows(QUESTION));
  }

  fn until(&mut self, why: &str, is_so: impl FnMut(&mut Stage) -> bool) {
    until(&mut self.stage, why, is_so);
  }

  fn until_end(&mut self, title: &str) {
    self.until(title, |stage| {
      stage.end("box").is_some_and(|end| end.starts_with(title))
    });
  }
}

impl Stage {
  /// The words of the ending of a request.
  fn end(&mut self, host: &str) -> Option<String> {
    let end = self.find(format!("petition end: {host}"))?;
    assert_eq!(end.role(), Some(Role::Alert));
    end.label().map(ToOwned::to_owned)
  }

  fn is_focused(&mut self, id: &str) -> bool {
    self.find(id.to_owned()).unwrap().focused() == Some(true)
  }

  /// Shows a request at this step.
  fn show_step(&mut self, step: PetitionStep) {
    let petition = Petition {
      address: "box.lan".into(),
      host: "box".into(),
      name: "aaron-desk".into(),
      step,
    };
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.approvals.show_petitions(vec![petition]);
        cx.notify();
      });
    });
    self.draw();
  }

  /// What the panel says while Mako waits for something.
  fn waits(&mut self) -> Option<String> {
    self.label("petition wait: box")
  }
}

fn code_step(left_ms: i64) -> PetitionStep {
  PetitionStep::Code {
    code: CODE.parse().unwrap(),
    deadline: mako_model::now() + left_ms,
    id: ID.parse().unwrap(),
  }
}

fn until(stage: &mut Stage, why: &str, mut is_so: impl FnMut(&mut Stage) -> bool) {
  stage.wait(why, |stage| {
    stage.cx.advance_clock(Duration::from_millis(500));
    stage.draw();
    is_so(stage)
  });
}

#[test]
fn it_asks_from_the_keyboard_and_says_approved_once_the_agent_did() {
  let mut lab = Lab::with(false);
  lab.stage.click("approval line box");
  assert_eq!(lab.stage.label(ASK).unwrap(), "Ask for approval, box");
  // The last control of the page.
  lab.stage.press(&["shift-tab", "enter", "enter"]);
  assert_eq!(
    lab.stage.line("box").unwrap(),
    "Approval of box: Asking for approval… Shows the details."
  );
  lab.until("no code", |stage| stage.shows("petition code: box"));
  assert_eq!(lab.agent.script().petitions.len(), 1);
  assert!(lab.stage.is_focused("petition title: box"));
  let (code, id) = {
    let petition = &lab.agent.script().petitions[0];
    (petition.code.to_string(), petition.id)
  };
  let letters: Vec<String> = code.replace('-', "").chars().map(String::from).collect();
  let spoken = lab.stage.find("petition code: box".into()).unwrap();
  assert_eq!(spoken.role(), Some(Role::Image));
  assert_eq!(spoken.label().unwrap(), format!("The code: {}", letters.join(" ")));
  assert_eq!(lab.stage.label("petition time: box").unwrap(), "Waits 9 more minutes");
  lab.stage.press(&["tab", "enter"]);
  let copied = lab.stage.cx.update(|cx| cx.read_from_clipboard()).unwrap();
  assert_eq!(copied.text().unwrap(), "mako-agent approve");
  lab.stage.save("petition-code");

  // It goes on while another screen shows, and Mako is paused all the time.
  lab.stage.press(&["o"]);
  lab.agent.confirm(id);
  let monitor = lab.stage.monitor.clone();
  lab.until("not confirmed", |_| {
    matches!(monitor.petitions()[0].step, PetitionStep::Confirmed { .. })
  });
  lab.stage.press(&["s"]);
  lab.until("no question", |stage| stage.shows(QUESTION));
  assert!(!lab.stage.shows("petition time: box"));
  // Nothing is saved yet, and nothing that the keyboard is on says yes.
  lab.stage.press(&["enter"]);
  assert!(matches!(monitor.petitions()[0].step, PetitionStep::Confirmed { .. }));
  assert_eq!(monitor.settings().hosts()[0].approval(), None);
  lab.stage.click("petition yes: box");
  assert!(matches!(monitor.petitions()[0].step, PetitionStep::Confirmed { .. }));
  assert!(lab.stage.is_focused("petition title: box"));

  // The box to tick, "No", and then "Yes".
  lab.stage.press(&["tab", "enter"]);
  let tick = lab.stage.find("petition tick: box".into()).unwrap();
  assert_eq!(tick.role(), Some(Role::CheckBox));
  assert_eq!(
    tick.label().unwrap(),
    format!("I compared both groups of {code} on box, and I approved it there.")
  );
  lab.stage.save("petition-question");
  lab.stage.press(&["tab", "tab", "enter"]);
  lab.until_end(&format!("box approved this Mako. ID {id}."));
  lab.until_line("Approved");
  assert!(lab.stage.is_focused("petition title: box"));
  assert_eq!(monitor.settings().hosts()[0].approval().unwrap().id, id);

  // The panel goes with its button, and the keyboard goes to the line of the host.
  lab.stage.press(&["tab", "enter"]);
  assert_eq!(lab.stage.end("box"), None);
  assert!(lab.stage.is_focused("approval line box"));
}

#[test]
fn it_asks_two_hosts_at_once_and_keeps_them_apart() {
  let mut lab = Lab::with(false);
  let other = lab.agent_named("other");
  lab.ask();
  lab.stage.click("approval line other");
  lab.stage.click("servers: ask other");
  lab.until("no second code", |stage| stage.shows("petition code: other"));
  let codes = ["box", "other"].map(|host| lab.stage.label(&format!("petition code: {host}")).unwrap());
  assert_ne!(codes[0], codes[1]);
  let id = other.script().petitions[0].id;
  other.confirm(id);
  lab.until("no question", |stage| stage.shows("petition question: other"));
  assert!(!lab.stage.shows(QUESTION));
  assert_eq!(lab.stage.label("petition code: other").unwrap(), codes[1]);
  lab.stage.turn_theme(Mode::Dark);
  lab.stage.save("petitions-dark");
  lab.stage.click("petition tick: other");
  lab.stage.click("petition yes: other");
  lab.until("no end", |stage| {
    let end = stage.end("other");
    end.is_some_and(|end| end.starts_with("other approved this Mako."))
  });
  assert_eq!(lab.stage.label("petition code: box").unwrap(), codes[0]);

  // The good news goes when the user leaves, and the request that waits stays.
  lab.stage.press(&["m", "s"]);
  assert_eq!(lab.stage.end("other"), None);
  assert!(lab.stage.shows("petition code: box"));
}

#[test]
fn it_fits_the_code_in_whole_groups_at_both_text_sizes() {
  let ready = agent("box", false, VERSION, OFFERED, &[]);
  let mut stage = Stage::with_size(560.0, 1900.0, vec![ready]);
  stage.press(&["s"]);
  stage.show_step(code_step(595_000));
  for width in [560.0, 1360.0] {
    stage.resize(width, 1900.0);
    for scale in [0.85, 1.5] {
      stage.scale_text(scale);
      let bounds = stage.area("petition code: box");
      assert!(
        bounds.left() >= px(24.0) && bounds.right() <= px(width - 24.0),
        "{bounds:?}"
      );
      let line = (width * 0.064).min(43.0) * scale * 1.2;
      let height = f32::from(bounds.size.height) - 32.0;
      assert!(
        (height - line).abs() < 1.0 || (height - 2.0 * line - 18.0).abs() < 1.0,
        "{bounds:?}"
      );
      stage.capture(&format!("code-{width}-{scale}"));
    }
  }
}

#[test]
fn it_keeps_the_keyboard_where_the_user_types() {
  let mut lab = Lab::with(false);
  lab.ask();
  lab.stage.click("add-host");
  lab.stage.write("backup");
  lab.confirm();
  assert!(!lab.stage.is_focused("petition title: box"));
  lab.stage.write("-box");
  let is_typing = lab.stage.mako.clone();
  let is_typing = lab
    .stage
    .cx
    .update_window(lab.stage.window, |_, window, cx| {
      is_typing.read(cx).servers.is_typing(window, cx)
    })
    .unwrap();
  assert!(is_typing);
}

#[test]
fn it_leaves_a_notice_when_the_user_cancels_at_the_question() {
  let mut lab = Lab::with(false);
  lab.ask();
  lab.confirm();
  lab.stage.click("petition cancel: box");
  assert!(!lab.stage.shows(QUESTION));
  let notices = lab.stage.approval_notices();
  assert!(
    notices.len() == 1 && notices[0].starts_with("An approval may be left on box ("),
    "{notices:?}"
  );
  assert_eq!(lab.stage.line("box").unwrap(), line("box", "Not approved"));

  // Another request goes with its host, and takes its panel along.
  lab.ask();
  lab.confirm();
  lab.stage.monitor.remove_host("box").unwrap();
  lab.until("the panel stayed", |stage| !stage.shows("petition title: box"));
  assert_eq!(lab.stage.approval_notices().len(), 2);
}

#[test]
fn it_replaces_a_damaged_key_only_when_the_user_agrees() {
  let mut lab = Lab::with(true);
  *lab.stage.keyring.own_key.lock().unwrap() = Some("damaged".into());
  lab.agent.hang_up();
  lab.until_line("Mako’s key in the keyring is damaged");
  assert_eq!(lab.stage.label(ASK).unwrap(), "Replace the key and ask again, box");
  let key = |lab: &Lab| lab.stage.keyring.own_key.lock().unwrap().clone().unwrap();
  let question = "Mako’s key in the keyring is damaged. To ask, Mako has to replace it. No other host then needs a new \
                  approval.";
  for replaces in [false, true] {
    lab.stage.click(ASK);
    lab.until("no question", |stage| stage.waits().as_deref() == Some(question));
    assert_eq!(key(&lab), "damaged");
    if replaces {
      lab.stage.save("petition-replace");
      lab.stage.click("petition replace: box");
    } else {
      lab.stage.click("petition dismiss: box");
      assert_eq!(lab.stage.waits(), None);
    }
  }
  lab.until("no code", |stage| stage.shows("petition code: box"));
  assert_ne!(key(&lab), "damaged");
}

#[test]
fn it_saves_nothing_when_a_program_in_between_says_that_the_host_confirmed() {
  let mut lab = Lab::with(false);
  lab.ask();
  let id = lab.agent.script().petitions[0].id;
  lab.agent.end(id, Ending::Confirmed);
  lab.until("no question", |stage| stage.shows(QUESTION));
  lab.stage.click("petition no: box");
  lab.until_end("Nothing was saved. Somebody may be between Mako and box.");
  assert_eq!(lab.stage.monitor.settings().hosts()[0].approval(), None);
  assert!(lab.stage.approval_notices().is_empty());
  assert_eq!(lab.stage.label("petition again: box").unwrap(), "Ask again anyway, box");
  lab.stage.turn_theme(Mode::Light);
  lab.stage.save("petition-denied");
  lab.stage.click("petition again: box");
  lab.until("no code", |stage| stage.shows("petition code: box"));
}

#[test]
fn it_shows_each_ending() {
  let id = || ID.parse().unwrap();
  let request = |end: RequestEnd| PetitionEnd::Request {
    end,
    id: Some(id()),
  };
  let revoke = "If you stop here, look at the host and take back what you do not want: mako-agent revoke 3fa9c21e";
  let again = Some("Ask again");
  let expected: Vec<(PetitionEnd, String, Option<&str>)> =
    vec![
    (
      PetitionEnd::Approved {
        id: id(),
        old: Some("9d04b7aa".parse().unwrap()),
      },
      "box approved this Mako. The old approval is still there. The new ID is 3fa9c21e. The host also still lists \
       9d04b7aa, from the key that Mako lost. Take that one back on the host: mako-agent revoke 9d04b7aa"
        .into(),
      None,
    ),
    (
      PetitionEnd::HostChanged,
      "The request ended, because this host changed in Mako. Its name, address or source changed. Nothing was saved. \
       Ask again from the row of the host as it is now."
        .into(),
      None,
    ),
    (
      PetitionEnd::KeyringLocked("It is locked.".into()),
      "The keyring is locked, so Mako cannot use its key. Nothing was sent. Unlock the keyring of this computer, then \
       ask again. The keyring says: “It is locked.”"
        .into(),
      again,
    ),
    (
      PetitionEnd::NoNewKey("No such interface.".into()),
      "Mako could not make and save a new key. Nothing was sent. The keyring says: “No such interface.” Mako needs a \
       keyring to keep its key. Start one, then ask again."
        .into(),
      again,
    ),
    (
      PetitionEnd::NotChecked,
      "Saved. Mako could not check with box yet. Mako checks as soon as it reaches the host, and the row then says \
       whether the approval holds."
        .into(),
      None,
    ),
    (
      PetitionEnd::NotListed,
      "box does not list this Mako after all. Mako saved the approval, connected again and asked. The host does not \
       list it. The row shows the lost approval."
        .into(),
      None,
    ),
    (
      PetitionEnd::NotSaved {
        id: id(),
        reason: "no space".into(),
      },
      "Mako could not save the approval, though box has it. Its config file may not be written. So Mako does not use \
       this approval, but the host lists it. no space Fix the file and ask again, which leaves one approval on the \
       host. Or take it back there: mako-agent revoke 3fa9c21e"
        .into(),
      again,
    ),
    (
      PetitionEnd::OtherCertificate,
      "box shows another certificate than a moment ago. Mako saved the approval for the certificate it saw first. \
       Another one answers now, so the approval is on hold. The row shows both."
        .into(),
      None,
    ),
    (
      request(RequestEnd::Broken {
        may_be_approved: true,
      }),
      format!(
        "The connection to box broke while the request waited. Mako saved nothing. The host may have said yes just \
         before. {revoke} Asking again is safe. It leaves one approval on the host, not two."
      ),
      again,
    ),
    (
      request(RequestEnd::Broken {
        may_be_approved: false,
      }),
      "The connection to box broke while the request waited. Mako saved nothing.".into(),
      again,
    ),
    (
      request(RequestEnd::Cancelled),
      "You cancelled the request. It is off the list of box. Nothing was saved.".into(),
      again,
    ),
    (
      request(RequestEnd::Malformed),
      "Mako stopped the request: box gave an answer that makes no sense. Nothing was saved. You can ask again. If it \
       happens again, the agent needs an update, or what answers at this address is not an agent."
        .into(),
      again,
    ),
    (
      request(RequestEnd::NoAnswer),
      "box did not answer the request. Mako reached it and heard nothing in time. Nothing was saved.".into(),
      again,
    ),
    (
      request(RequestEnd::NotReached("No route to host".into())),
      "Mako could not reach box to ask. Nothing was sent and nothing was saved. No route to host".into(),
      again,
    ),
    (
      request(RequestEnd::NotSaved("write approvals.json: ".to_owned() + &"no space ".repeat(20))),
      format!(
        "box could not save the approval. Nothing was saved, here or there. The agent says: “write approvals.json: \
         {}” Fix that on the host, then ask again.",
        "no space ".repeat(20)
      ),
      again,
    ),
    (
      request(RequestEnd::OldAgent),
      "The agent of box is too old for approval now. It changed since you pressed. Update the agent first, then ask \
       again."
        .into(),
      None,
    ),
    (
      request(RequestEnd::RanOut),
      "Nobody confirmed on box within 10 minutes. The request ran out. Nothing was saved.".into(),
      again,
    ),
    (
      request(RequestEnd::Refused),
      "The person at box said no. Nothing was saved, here or there.".into(),
      again,
    ),
    (
      request(RequestEnd::Restarting {
        may_be_approved: true,
      }),
      format!(
        "box restarts, so the request ended. Mako saved nothing. The host may have said yes just before. It comes back \
         by itself in a moment. {revoke} Asking again is safe once it is back. It leaves one approval on the host, not \
         two."
      ),
      again,
    ),
    (
      request(RequestEnd::Unavailable),
      "The agent of box can no longer offer approval. It changed since you pressed. The log of the agent on the host \
       has the reason."
        .into(),
      None,
    ),
  ];
  let ready = agent("box", false, VERSION, OFFERED, &[]);
  let mut stage = Stage::with_size(560.0, 1330.0, vec![ready]);
  stage.press(&["s"]);
  for (at, (end, words, label)) in expected.into_iter().enumerate() {
    stage.show_step(PetitionStep::Ended(end));
    assert_eq!(stage.end("box"), Some(words));
    let label = label.map(|label| format!("{label}, box"));
    assert_eq!(stage.label("petition again: box"), label);
    let dismiss = stage.find("petition dismiss: box".into()).unwrap();
    assert!(dismiss.bounds().right() <= px(560.0 - 24.0));
    stage.capture(&format!("petition-end-{at:02}"));
  }

  let gone = Event::Disconnected {
    cause: Cause::NoAnswer,
    reason: "closed".into(),
    stop: None,
  };
  stage.show_step(PetitionStep::Ended(request(RequestEnd::Restarting {
    may_be_approved: false,
  })));
  stage.change_host(0, &gone);
  let again = stage.find("petition again: box".into()).unwrap();
  assert_eq!(again.label().unwrap(), "Ask again once it is back, box");
  assert_eq!(again.disabled(), Some(true));
}

#[test]
fn it_shows_the_steps_and_the_time_left() {
  let ready = agent("box", false, VERSION, OFFERED, &[]);
  let mut stage = Stage::with_size(560.0, 1330.0, vec![ready]);
  stage.press(&["s"]);
  stage.show_step(PetitionStep::Asking);
  assert_eq!(
    stage.waits().unwrap(),
    "Asking box for a code… This takes a moment, 15 seconds at most."
  );
  assert!(!stage.shows(ASK));
  stage.show_step(PetitionStep::Checking);
  assert_eq!(
    stage.waits().unwrap(),
    "Saving, then checking with box… up to 5 seconds."
  );
  assert!(!stage.shows("petition cancel: box"));
  for (left_ms, words) in [
    (595_000, "Waits 9 more minutes"),
    (115_000, "Waits 1 more minute"),
    (55_000, "Less than a minute left"),
    // The computer slept, and Mako has not ended the request yet.
    (-90_000, "Less than a minute left"),
  ] {
    stage.show_step(code_step(left_ms));
    assert_eq!(stage.label("petition time: box").unwrap(), words);
  }
  assert_eq!(stage.label("petition code: box").unwrap(), "The code: 7 K Q M 2 X R D");
  stage.save("petition-narrow");
  stage.open(Screen::Host("box".into()));
  stage.show_step(code_step(595_000));
  assert_eq!(
    stage.details("host", "box").unwrap(),
    "Approval of box: Asking for approval… A request for this host runs. Its code is on Servers."
  );
  stage.click("host: show box");
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Servers);
  assert!(stage.is_focused("petition title: box"));
}
