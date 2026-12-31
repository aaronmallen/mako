use gpui_kit::{App, Window};
use mako_monitor::SignInFailed;
use mako_sources::{
  KeyError,
  stand_in::{Answer, CODE, NEWEST, OWNER, PASSWORD, StandIn},
};
use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::runtime::Runtime;

use super::*;

const SECRETS: [&str; 3] = ["API key", "Password", "Two-factor code"];

struct Lab {
  server: StandIn,
  stage: Stage,
  _runtime: Runtime,
}

impl Lab {
  fn new(width: f32, asks_for_code: bool) -> Self {
    let runtime = Runtime::new().unwrap();
    let server = runtime.block_on(StandIn::start(NEWEST));
    server.script().asks_for_code = asks_for_code;
    let stage = Stage::with_size(width, 2400.0, Vec::new());
    stage.cx.allow_parking();
    Self {
      server,
      stage,
      _runtime: runtime,
    }
  }

  fn answer(&self, response: serde_json::Value) {
    self.server.on("auth.login_ex", move |step| {
      if step[0]["mechanism"] == "PASSWORD_PLAIN" {
        Answer::Result(response.clone())
      } else {
        Answer::Usual
      }
    });
  }

  fn assert_no_secrets(&mut self) {
    for label in SECRETS {
      assert_eq!(self.value(label), "", "{label}");
    }
  }

  fn fill(&mut self, label: &str, text: &str) {
    self.stage.type_into(label, text);
  }

  fn message(&mut self) -> Option<String> {
    self.stage.read(|mako| mako.servers.message())
  }

  /// Opens the form for a new TrueNAS host, up to its password.
  fn open(&mut self) {
    self.stage.press(&["s"]);
    self.stage.click("add-host");
    self.stage.write("nas");
    let address = self.server.address.clone();
    self.fill("Address", &address);
    self.stage.click("TrueNAS API");
    self.fill("TrueNAS username", OWNER);
  }

  fn paste(&mut self, label: &str, text: &str) {
    self.fill(label, "");
    let item = gpui_kit::ClipboardItem::new_string(text.into());
    self.stage.cx.update(|cx| cx.write_to_clipboard(item));
    self
      .stage
      .press(&[if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-v" }]);
  }

  fn sign_in(&mut self) {
    self.fill("Password", PASSWORD);
    self.stage.press(&["enter"]);
  }

  fn value(&mut self, label: &str) -> String {
    if let Some(field) = self.stage.read(|mako| mako.servers.secret_named(label)) {
      let secret = self.stage.cx.update(|cx| field.read(cx).secret());
      return secret.map_or_else(String::new, |secret| secret.expose().to_owned());
    }
    let input = self.stage.read(|mako| mako.servers.field_named(label));
    self.stage.cx.update(|cx| input.read(cx).value().to_string())
  }
}

fn nas(owner: Option<&str>) -> Host {
  let host = Host::new("nas", "127.0.0.1:1", SourceType::TrueNas).unwrap();
  host.with_key_owner(owner.map(Into::into))
}

#[test]
fn it_adds_a_host_from_the_keyboard_with_a_code() {
  for width in [1360.0, 560.0] {
    let shot = |name: &str| format!("sign-in-{name}-{width}");
    let mut lab = Lab::new(width, true);
    let mode = if width < 600.0 { Mode::Dark } else { Mode::Light };
    let mako = lab.stage.mako.clone();
    let paint = |_, window: &mut Window, cx: &mut App| {
      mako.update(cx, |mako, cx| {
        mako.change_settings(|settings| settings.with_mode(mode), window, cx);
      });
    };
    lab.stage.cx.update_window(lab.stage.window, paint).unwrap();
    lab.open();
    lab.stage.save(&shot("form"));
    lab.fill("TrueNAS username", "mqs");
    assert_eq!(lab.value("TrueNAS username"), "mqs");
    lab.fill("TrueNAS username", OWNER);
    lab.stage.press(&["tab"]);
    lab.stage.write(PASSWORD);
    lab.stage.press(&["enter"]);
    lab.assert_no_secrets();
    lab.stage.wait("a code", |stage| stage.shows("send-code"));
    assert_eq!(lab.server.calls_with("PASSWORD_PLAIN"), 1);
    lab.stage.write("squid");
    lab.stage.press(&["enter"]);
    lab.stage.wait("a wrong code", |stage| stage.shows("send-code"));
    assert_eq!(lab.message().unwrap(), "That code was wrong. Enter a new one.");
    lab.assert_no_secrets();
    lab.stage.save(&shot("code"));
    lab.stage.write(CODE);
    lab.stage.press(&["enter"]);
    lab.stage.wait_for_hosts(&["nas"]);
    assert!(!lab.stage.shows("save-host"));
    lab.assert_no_secrets();
    let settings = lab.stage.monitor.settings();
    assert_eq!(settings.hosts()[0].key_owner().as_deref(), Some(OWNER));
  }
}

#[test]
fn it_forgets_a_try_that_the_user_left() {
  let leave: [fn(&mut Stage); 3] = [
    |stage| stage.click("cancel-sign-in"),
    |stage| stage.click("add-host"),
    |stage| stage.press(&["m"]),
  ];
  for leave in leave {
    let mut lab = Lab::new(1360.0, false);
    lab.open();
    lab.fill("Password", PASSWORD);
    // Without `draw`, which would run the sign-in to its end.
    let window = lab.stage.window;
    let render = |_, window: &mut Window, cx: &mut App| window.render_frame(cx);
    for _ in 0..2 {
      let press = |_, window: &mut Window, cx: &mut App| window.press("enter", cx);
      lab.stage.cx.update_window(window, press).unwrap();
      lab.stage.cx.update_window(window, render).unwrap();
    }
    lab.stage.capture("sign-in-wait");
    let number = lab.stage.read(|mako| mako.servers.tries);
    assert_eq!(number, 1);
    assert!(lab.stage.shows("cancel-sign-in"));
    leave(&mut lab.stage);
    lab.assert_no_secrets();
    assert_eq!(lab.server.calls("api_key.create"), 0);
    assert!(lab.stage.monitor.settings().hosts().is_empty());

    // An answer that was on its way all the same.
    let mako = lab.stage.mako.clone();
    let failed: SignInFailed = KeyError::MayRemain {
      address: "https://nas.lan".into(),
      name: "Mako on workstation".into(),
    }
    .into();
    let finish = |_, window: &mut Window, cx: &mut App| {
      mako.update(cx, |mako, cx| mako.finish_try(number, Err(failed), window, cx));
    };
    lab.stage.cx.update_window(window, finish).unwrap();
    lab.stage.draw();
    assert_eq!(lab.message(), None);
    lab.stage.press(&["m", "s"]);
    assert!(lab.stage.shows("dismiss-key-0"));
    lab.stage.save("sign-in-late");
  }
}

#[test]
fn it_keeps_or_replaces_a_saved_key() {
  let mut lab = Lab::new(1360.0, false);
  let made = nas(Some("sam")).with_key_name(Some("Mako on desk".into()));
  lab.stage.monitor.add_host(made, "7-key").unwrap();
  lab.stage.press(&["s", "space"]);
  lab.stage.wait_for_hosts(&["nas"]);
  lab.stage.click("edit-nas");
  assert_eq!(lab.value("Key owner"), "sam");
  lab.stage.save("sign-in-keep");
  lab.stage.click("Paste another key");
  assert_eq!(lab.value("Key owner"), "");
  lab.fill("API key", "8-key");
  lab.fill("Key owner", "ana");
  lab.stage.press(&["enter"]);
  lab.stage.wait("a notice", |stage| stage.shows("dismiss-key-0"));
  let settings = lab.stage.monitor.settings();
  let host = &settings.hosts()[0];
  assert_eq!((host.key_name(), host.key_owner().as_deref()), (&None, Some("ana")));
  assert_eq!(lab.stage.keyring.tokens.lock().unwrap()["nas 127.0.0.1:1"], "8-key");
}

#[test]
fn it_keeps_the_spaces_of_a_password_and_not_those_around_a_key() {
  let mut lab = Lab::new(1360.0, false);
  lab.open();
  lab.paste("Password", " two  words \n");
  assert_eq!(lab.value("Password"), " two  words ");
  lab.stage.click("Paste a key");
  lab.paste("API key", " 7-key \n");
  assert_eq!(lab.value("API key"), "7-key");
}

#[test]
fn it_says_what_went_wrong_and_what_to_do() {
  let mut lab = Lab::new(560.0, false);
  lab.open();
  lab.stage.click("save-host");
  assert_eq!(lab.message().unwrap(), "Enter a username and a password.");
  for (answer, text, remedy) in [
    (json!({"response_type":"AUTH_ERR"}), "TrueNAS did not accept", false),
    (
      json!({"response_type":"EXPIRED"}),
      "This account's password has expired",
      false,
    ),
    (json!({"response_type":"DENIED"}), "This account may not use", false),
    (
      json!({"response_type":"REDIRECT","urls":["http://192.0.2.7"]}),
      "TrueNAS wants the sign-in on",
      false,
    ),
    (
      json!({"response_type":"REDIRECT","urls":["https://192.0.2.7"]}),
      "TrueNAS wants the sign-in on",
      true,
    ),
  ] {
    lab.answer(answer);
    lab.sign_in();
    lab.stage.wait(text, |stage| stage.shows("save-host"));
    let message = lab.message().unwrap();
    assert!(message.starts_with(text), "{message}");
    assert_eq!(lab.stage.shows("key-remedy"), remedy, "{message}");
    lab.assert_no_secrets();
  }
  lab.stage.save("sign-in-address");
  lab.stage.click("key-remedy");
  assert_eq!(lab.value("Address"), "https://192.0.2.7");
  assert_eq!(lab.message(), None);

  let address = lab.server.address.clone();
  lab.fill("Address", &address);
  lab.server.on("auth.login_ex", |_| Answer::Usual);
  lab.server.on("api_key.create", |_| {
    Answer::Error(json!({"code":-32001,"message":"Not authorized","data":{"error":13}}))
  });
  lab.sign_in();
  lab.stage.wait("no rights", |stage| stage.shows("key-remedy"));
  assert!(
    lab
      .message()
      .unwrap()
      .starts_with("This account may not make API keys.")
  );
  lab.stage.click("key-remedy");
  lab.stage.write("7-key");
  assert_eq!(lab.value("API key"), "7-key");
  lab.stage.click("save-host");
  assert!(lab.message().unwrap().starts_with("Enter the name of the account"));
  lab.stage.save("sign-in-paste");
  lab.stage.click("Sign in");
  lab.assert_no_secrets();
  assert_eq!(lab.message(), None);
}

#[test]
fn it_sends_nothing_secret_to_an_http_address() {
  let mut lab = Lab::new(1360.0, false);
  lab.server.script().certificate = None;
  lab.open();
  let address = format!("HTTP://{}", lab.server.address);
  lab.fill("Address", &address);
  lab.stage.save("sign-in-http");
  lab.sign_in();
  lab.stage.click("save-host");
  lab.stage.click("Paste a key");
  lab.fill("API key", "7-key");
  lab.fill("Key owner", OWNER);
  lab.stage.press(&["enter"]);
  lab.stage.draw();
  assert!(lab.server.script().paths.is_empty());
  assert!(lab.stage.monitor.settings().hosts().is_empty());
}

#[test]
fn it_starts_an_imported_host_on_sign_in_until_a_key_is_saved() {
  let mut lab = Lab::new(1360.0, false);
  lab.stage.monitor.add_host(nas(None), "old").unwrap();
  let settings = lab
    .stage
    .monitor
    .update_settings(|s| {
      let id = s.hosts()[0].id();
      s.with_waiting(mako_config::setup::Waiting {
        keys: vec![id],
        ..Default::default()
      })
    })
    .unwrap();
  let mako = lab.stage.mako.clone();
  lab
    .stage
    .cx
    .update(|cx| mako.update(cx, |this, _| this.settings = settings));
  lab.stage.press(&["s", "space"]);
  lab.stage.wait_for_hosts(&["nas"]);
  lab.stage.click("edit-nas");
  lab.stage.save("setup-sign-in");
  assert!(!lab.stage.shows("Keep the saved key"));
  lab.stage.click("save-host");
  assert_eq!(lab.message().unwrap(), "Enter a username and a password.");
  lab.stage.click("Paste a key");
  lab.fill("API key", "8-key");
  lab.fill("Key owner", "ana");
  lab.stage.press(&["enter"]);
  lab.stage.wait("saved key", |stage| {
    stage.monitor.settings().waiting().keys.is_empty() && !stage.shows("save-host")
  });
  lab.stage.click("edit-nas");
  assert_eq!(lab.value("Key owner"), "ana");
}

#[test]
fn it_wants_the_key_again_after_a_save_that_failed() {
  let mut lab = Lab::new(1360.0, false);
  lab.open();
  lab.stage.click("Paste a key");
  lab.fill("Key owner", OWNER);
  lab.fill("API key", "7-key");
  lab.stage.keyring.is_locked.store(true, Ordering::SeqCst);
  lab.stage.press_only("save-host");
  lab.assert_no_secrets();
  lab.stage.wait("an error", |stage| {
    stage.label("save-host").as_deref() == Some("Save host")
  });
  lab.stage.keyring.is_locked.store(false, Ordering::SeqCst);
  lab.stage.click("save-host");
  assert_eq!(lab.message().unwrap(), "Paste the key first.");
  lab.fill("API key", "7-key");
  lab.stage.press(&["enter"]);
  lab.stage.wait_for_hosts(&["nas"]);
}

#[test]
fn it_wants_the_owner_that_a_stopped_host_lacks() {
  let mut lab = Lab::new(560.0, false);
  lab.stage.monitor.add_host(nas(None), "7-key").unwrap();
  let open = |lab: &mut Lab, stop| {
    let mut state = HostState::new(nas(None), None, Vec::new());
    state.apply(&Event::Disconnected {
      cause: mako_model::Cause::NoAnswer,
      reason: "no".into(),
      stop,
    });
    let mako = lab.stage.mako.clone();
    lab.stage.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.hosts = vec![state];
        cx.notify();
      });
    });
    lab.stage.draw();
  };
  lab.stage.press(&["s"]);
  open(&mut lab, Some(Stop::KeyOwner));
  lab.stage.click("fix-nas");
  assert!(lab.message().is_some());
  lab.stage.save("sign-in-owner");
  lab.stage.click("save-host");
  assert!(lab.message().is_some() && lab.stage.shows("save-host"));

  open(&mut lab, None);
  lab.stage.click("save-host");
  lab.stage.wait("a saved host", |stage| !stage.shows("save-host"));
  assert_eq!(lab.stage.monitor.settings().hosts()[0].key_owner(), &None);

  open(&mut lab, Some(Stop::KeyOwner));
  lab.stage.click("fix-nas");
  lab.fill("Key owner", OWNER);
  assert_eq!(lab.message(), None);
  lab.stage.press(&["enter"]);
  lab.stage.wait("a saved host", |stage| !stage.shows("save-host"));
  assert_eq!(
    lab.stage.monitor.settings().hosts()[0].key_owner().as_deref(),
    Some(OWNER)
  );
}
