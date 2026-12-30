//! How a TrueNAS host gets its key: from a sign-in, from the clipboard, or by keeping the one it has.

use gpui_kit::{
  App, AppContext, Context, Div, Entity, FocusHandle, Focusable, ParentElement, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, Window,
  component::input::{InputEvent, InputState},
  div,
  prelude::FluentBuilder,
  px, relative,
};
use mako_config::{Host, SourceType};
use mako_monitor::{Cancel, Cause, Computer, LeftKey, Pending, Progress, SignInFailed};
use mako_sources::{KeyError, SignInError, Stop};
use zeroize::Zeroizing;

use crate::{
  app::Mako,
  secret_field::{SecretField, SecretState},
  widget::{button, segment},
};

const OWNER_MISSING: &str = "Enter the name of the account that owns the key. TrueNAS 27 needs it to log in.";
const PLAIN_ADDRESS: &str = "Mako sends no password or key to an http:// address. Change the address to https://.";

pub struct KeyForm {
  pub(super) code: Entity<InputState>,
  key: Entity<SecretField>,
  message: Option<Message>,
  mode: KeyMode,
  /// The name that the key Mako makes will have.
  new_name: String,
  owner: Entity<InputState>,
  password: Entity<SecretField>,
  phase: Phase,
  /// The TrueNAS host that already has a key.
  saved: Option<Host>,
  tries_left: u8,
  username: Entity<InputState>,
}

impl KeyForm {
  pub fn new(host: Option<&Host>, stop: Option<Stop>, window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let saved = host.filter(|host| host.source() == SourceType::TrueNas).cloned();
    let owner = saved.as_ref().map(known_owner).unwrap_or_default();
    let key = cx.new(|cx| SecretField::new(false, cx));
    let password = cx.new(|cx| SecretField::new(false, cx).with_spaces());
    let mut input = |placeholder: &'static str, value: String| {
      cx.new(|cx| {
        InputState::new(window, cx)
          .default_value(value)
          .placeholder(placeholder)
      })
    };
    let form = Self {
      code: input("123456", String::new()),
      new_name: mako_monitor::key_name(),
      key,
      message: (saved.is_some() && stop == Some(Stop::KeyOwner)).then(|| Message::new(OWNER_MISSING)),
      mode: if saved.is_some() {
        KeyMode::Keep
      } else {
        KeyMode::SignIn
      },
      owner: input("mako-ro", owner),
      password,
      phase: Phase::Idle,
      saved,
      tries_left: 0,
      username: input("mako-ro", String::new()),
    };
    for input in [&form.owner, &form.username] {
      cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
        if matches!(event, InputEvent::PressEnter { .. }) {
          this.save_host(window, cx);
        }
      })
      .detach();
    }
    for field in [&form.key, &form.password] {
      cx.subscribe_in(field, window, |this, _, event: &InputEvent, window, cx| {
        if matches!(event, InputEvent::PressEnter { .. }) {
          this.save_host(window, cx);
        }
        cx.notify();
      })
      .detach();
    }
    cx.subscribe_in(&form.code, window, |this, _, event: &InputEvent, window, cx| {
      if matches!(event, InputEvent::PressEnter { .. }) {
        this.send_code(window, cx);
      }
    })
    .detach();
    cx.subscribe(&form.owner, |this, _, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change) {
        this.servers.form.key.message = None;
        cx.notify();
      }
    })
    .detach();
    form
  }

  pub fn focuses(&self, cx: &App) -> [FocusHandle; 5] {
    [
      self.code.focus_handle(cx),
      self.key.focus_handle(cx),
      self.owner.focus_handle(cx),
      self.password.focus_handle(cx),
      self.username.focus_handle(cx),
    ]
  }

  pub const fn is_idle(&self) -> bool {
    matches!(self.phase, Phase::Idle)
  }

  pub fn is_sign_in(&self) -> bool {
    self.mode == KeyMode::SignIn
  }

  /// Stops all changes to the key while Mako saves the host.
  pub fn set_locked(&self, is_locked: bool, cx: &mut App) {
    self.key.update(cx, |key, cx| key.set_locked(is_locked, cx));
  }

  /// Forgets what must not stay in a field, and what TrueNAS said last.
  fn reset(&mut self, window: &mut Window, cx: &mut Context<Mako>) {
    take(&self.code, window, cx);
    for field in [&self.key, &self.password] {
      field.update(cx, SecretField::clear);
    }
    self.set_locked(false, cx);
    self.message = None;
    self.phase = Phase::Idle;
  }

  #[cfg(test)]
  pub fn field_named(&self, label: &str) -> Entity<InputState> {
    let field = match label {
      "Key owner" => &self.owner,
      "TrueNAS username" => &self.username,
      "Two-factor code" => &self.code,
      _ => panic!("no field is called {label}"),
    };
    field.clone()
  }

  #[cfg(test)]
  pub fn message(&self) -> Option<String> {
    self.message.as_ref().map(|message| message.text.to_string())
  }

  #[cfg(test)]
  pub fn secret_named(&self, label: &str) -> Option<Entity<SecretField>> {
    match label {
      "API key" => Some(self.key.clone()),
      "Password" => Some(self.password.clone()),
      _ => None,
    }
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyMode {
  Keep,
  Paste,
  SignIn,
}

impl Mako {
  /// Ends what the form waits for and empties its secrets. A late answer then finds that nobody waits for it.
  pub(crate) fn end_try(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if let Some((_, cancel)) = self.servers.waiting.take() {
      cancel.cancel();
    }
    self.servers.form.is_saving = false;
    self.servers.form.key.reset(window, cx);
    cx.notify();
  }

  /// Takes the end of a sign-in. When the user has moved on, only a notice about a key and the list can change.
  pub(crate) fn finish_try(
    &mut self,
    number: u64,
    result: Result<Option<LeftKey>, SignInFailed>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let is_waiting = self.servers.is_waiting_for(number);
    match result {
      Ok(left) => {
        if let Some(key) = left {
          self.servers.key_notices.add(key, None);
        }
        if is_waiting {
          self.close_form(window, cx);
        }
      }
      Err(failed) => {
        if let Some(key) = &failed.left {
          self.servers.key_notices.add_doubtful(key.clone());
        }
        if is_waiting {
          self.end_try(window, cx);
          let form = &mut self.servers.form;
          form.key.message = Some(Message::of(&failed, form.editing.is_some()));
          window.focus(&form.key.password.focus_handle(cx), cx);
        }
      }
    }
    self.settings = self.monitor.settings();
    self.show_hosts();
    self.overview.forget_history();
    self.refresh(cx);
  }

  /// Whether the form shows an address that Mako sends nothing secret to. A saved key can stay on such an address while
  /// it works there, because TrueNAS 27 gets a proof and not the key.
  pub(super) fn is_address_refused(&self, cx: &App) -> bool {
    let form = &self.servers.form;
    let needs_https = form.key.mode != KeyMode::Keep || self.stop_of_edited() == Some(Stop::PlainHttp);
    form.source == SourceType::TrueNas && needs_https && is_plain(&form.address.read(cx).value())
  }

  pub(super) fn key_fields(&self, window: &Window, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let form = &self.servers.form.key;
    let is_busy = self.servers.form.is_busy();
    let is_idle = form.is_idle();
    let modes: &[(&'static str, KeyMode)] = if form.saved.is_some() {
      &[
        ("Keep the saved key", KeyMode::Keep),
        ("Sign in again", KeyMode::SignIn),
        ("Paste another key", KeyMode::Paste),
      ]
    } else {
      &[("Sign in", KeyMode::SignIn), ("Paste a key", KeyMode::Paste)]
    };
    let hint = match form.mode {
      KeyMode::Keep => match form.saved.as_ref().and_then(|host| host.key_name().as_ref()) {
        Some(name) => format!("Mako keeps using “{name}”, the key it made on this host."),
        None => "Mako keeps using the key you pasted.".into(),
      },
      KeyMode::Paste => "Make an API key in TrueNAS and paste it here.".into(),
      KeyMode::SignIn => format!(
        "Mako signs in once, makes its own API key named “{}” and uses that from then on. It never saves the password \
         or the code.",
        form.new_name
      ),
    };
    let row = || div().flex().flex_wrap().gap(px(16.0));
    let message = if is_idle && self.is_address_refused(cx) {
      Some((PLAIN_ADDRESS.into(), None))
    } else {
      form
        .message
        .as_ref()
        .map(|message| (message.text.clone(), message.remedy.clone()))
    };
    div()
      .flex()
      .flex_col()
      .gap(px(16.0))
      .child(
        div()
          .flex()
          .flex_col()
          .gap(px(6.0))
          .child(div().text_color(palette.muted).child("How Mako gets its key"))
          .child(
            div()
              .flex()
              .child(div().border_2().border_color(palette.line).flex().flex_wrap().children(
                modes.iter().enumerate().map(|(index, &(label, mode))| {
                  segment(label, label, mode == form.mode, index + 1 == modes.len(), palette)
                    .when(is_busy, |choice| palette.disabled(choice.cursor_default(), 0.4))
                    .when(!is_busy, |choice| {
                      choice.on_click(cx.listener(move |this, _, window, cx| this.pick_key_mode(mode, window, cx)))
                    })
                    .test_support()
                }),
              )),
          )
          .child(
            div()
              .line_height(relative(1.4))
              .max_w(palette.text_width(820.0))
              .text_color(palette.muted)
              .child(hint),
          ),
      )
      .when(is_idle && form.mode == KeyMode::SignIn, |fields| {
        fields
          .child(
            row()
              .child(self.field("TrueNAS username", None, &form.username))
              .child(self.secret_field("Password", None, "", &form.password, window, cx)),
          )
          .child(
            div()
              .line_height(relative(1.4))
              .max_w(palette.text_width(820.0))
              .text_color(palette.muted)
              .text_size(palette.text_size(18.0))
              .child("The key gets the same rights as this account. An account with read access is a good choice."),
          )
      })
      .when(is_idle && form.mode == KeyMode::Paste, |fields| {
        fields.child(
          row()
            .child(self.secret_field(
              "API key",
              Some("Kept in the operating system keyring, never in the config file.".into()),
              "Paste the key",
              &form.key,
              window,
              cx,
            ))
            .child(self.field(
              "Key owner",
              Some("The TrueNAS account that owns the key. TrueNAS 27 needs the name to log in.".into()),
              &form.owner,
            )),
        )
      })
      .when(is_idle && form.mode == KeyMode::Keep, |fields| {
        let is_known = form.saved.as_ref().is_some_and(|host| !known_owner(host).is_empty());
        let hint = if is_known {
          "The TrueNAS account that owns the key. Correct it if it is wrong."
        } else {
          "Mako does not know which account owns this key. TrueNAS 27 needs the name to log in."
        };
        fields.child(
          self
            .field("Key owner", Some(hint.into()), &form.owner)
            .max_w(palette.text_width(640.0)),
        )
      })
      .map(|fields| match &form.phase {
        Phase::Idle => fields,
        Phase::Code(_) => {
          let tries = match form.tries_left {
            1 => "1 try left".to_owned(),
            left => format!("{left} tries left"),
          };
          let hint = format!("From your authenticator app. {tries}.");
          fields.child(
            self
              .field("Two-factor code", Some(hint.into()), &form.code)
              .max_w(palette.text_width(640.0)),
          )
        }
        Phase::Waiting(text) => fields.child(
          div()
            .border_2()
            .border_color(palette.line)
            .border_dashed()
            .flex()
            .gap(px(12.0))
            .items_center()
            .max_w(palette.text_width(820.0))
            .px(px(16.0))
            .py(px(12.0))
            .text_color(palette.strong)
            .child(div().bg(palette.accent).flex_none().size(px(10.0)))
            .child(div().flex_1().min_w(px(0.0)).child(text.clone())),
        ),
      })
      .children(message.map(|(text, remedy)| {
        div()
          .border_2()
          .border_color(palette.warn)
          .flex()
          .flex_wrap()
          .gap_x(px(16.0))
          .gap_y(px(10.0))
          .items_center()
          .max_w(palette.text_width(820.0))
          .px(px(16.0))
          .py(px(12.0))
          .child(
            div()
              .flex_auto()
              .line_height(relative(1.4))
              .w(palette.text_width(320.0))
              .min_w(px(0.0))
              .max_w_full()
              .text_color(palette.warn)
              .child(text),
          )
          .children(remedy.map(|remedy| {
            let label = match remedy {
              Remedy::Address(_) => "Use that address",
              Remedy::Paste => "Paste a key instead",
            };
            button("key-remedy", label, palette)
              .on_click(cx.listener(move |this, _, window, cx| this.remedy(remedy.clone(), window, cx)))
              .px(px(18.0))
              .child(label)
              .test_support()
          }))
      }))
  }

  pub(super) fn send_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let form = &mut self.servers.form.key;
    if !matches!(form.phase, Phase::Code(_)) {
      return;
    }
    let code = Zeroizing::new(take(&form.code, window, cx).trim().to_owned());
    if code.is_empty() {
      form.message = Some(Message::new("Enter the code first."));
      cx.notify();
      return;
    }
    let Phase::Code(mut pending) = std::mem::replace(&mut form.phase, Phase::Waiting("Checking the code…".into()))
    else {
      return;
    };
    form.message = None;
    let Some(number) = self.servers.waiting.as_ref().map(|(number, _)| *number) else {
      return;
    };
    let monitor = self.monitor.clone();
    let checking = cx.background_executor().spawn(async move {
      let result = monitor.send_code(&mut pending, code);
      (pending, result)
    });
    cx.spawn_in(window, async move |this, cx| {
      let (pending, result) = checking.await;
      let _ = this.update_in(cx, |this, window, cx| {
        let left = pending.tries_left();
        let text = match &result {
          Err(failed) if left > 0 => match &*failed.cause {
            Cause::SignIn(SignInError::WrongCode {
              ..
            }) => Some("That code was wrong. Enter a new one.".to_owned()),
            Cause::SignIn(SignInError::Connection(error)) if error.stop().is_none() => {
              Some(format!("Mako could not send the code: {error}. Enter a new one."))
            }
            _ => None,
          },
          _ => None,
        };
        match text {
          Some(text) if this.servers.is_waiting_for(number) => {
            this.servers.form.key.message = Some(Message::new(text));
            this.servers.form.key.tries_left = left;
            this.ask_for_code(pending, window, cx);
          }
          _ => this.finish_try(number, result, window, cx),
        }
      });
    })
    .detach();
    cx.notify();
  }

  pub(super) fn sign_in(&mut self, host: Host, computer: Computer, window: &mut Window, cx: &mut Context<Self>) {
    let editing = self.servers.form.editing.clone();
    let settings = self.monitor.settings();
    let checked = match &editing {
      Some(name) => settings.with_changed_host(name, host.clone()),
      None => settings.with_host(host.clone()),
    };
    if let Err(error) = checked {
      self.servers.form.error = Some(error.to_string().into());
      return;
    }
    let form = &mut self.servers.form.key;
    let username = form.username.read(cx).value().trim().to_owned();
    if username.is_empty() || form.password.read(cx).state() == SecretState::Empty {
      form.message = Some(Message::new("Enter a username and a password."));
      return;
    }
    let password = take_secret(&form.password, cx);
    form.message = None;
    form.phase = Phase::Waiting(format!("Signing in to {} as {username}…", host.address()).into());
    let (number, cancel) = self.servers.start_try();
    let monitor = self.monitor.clone();
    let signing_in = cx
      .background_executor()
      .spawn(async move { monitor.sign_in(editing.as_deref(), host, &username, password, cancel, computer) });
    cx.spawn_in(window, async move |this, cx| {
      let result = signing_in.await;
      let _ = this.update_in(cx, |this, window, cx| match result {
        Ok(Progress::Code(pending)) => {
          if this.servers.is_waiting_for(number) {
            this.servers.form.key.tries_left = pending.tries_left();
            this.ask_for_code(pending, window, cx);
          }
        }
        Ok(Progress::Done(left)) => this.finish_try(number, Ok(left), window, cx),
        Err(failed) => this.finish_try(number, Err(failed), window, cx),
      });
    })
    .detach();
  }

  /// The buttons that take the place of Save and Cancel during a sign-in.
  pub(super) fn sign_in_buttons(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let is_code = matches!(self.servers.form.key.phase, Phase::Code(_));
    div()
      .flex()
      .flex_wrap()
      .gap(px(12.0))
      .when(is_code, |row| {
        row.child(
          button("send-code", "Send code", palette)
            .bg(palette.accent)
            .on_click(cx.listener(|this, _, window, cx| this.send_code(window, cx)))
            .px(px(18.0))
            .text_color(palette.on_accent)
            .child("Send code")
            .test_support(),
        )
      })
      .child(
        button("cancel-sign-in", "Cancel sign-in", palette)
          .on_click(cx.listener(|this, _, window, cx| this.end_try(window, cx)))
          .px(px(18.0))
          .child("Cancel sign-in")
          .test_support(),
      )
  }

  /// What to save for a TrueNAS host that gets no new key from a sign-in, or nothing when the form says what is missing.
  /// The form does not keep the key.
  pub(super) fn with_typed_key(&mut self, host: Host, cx: &mut App) -> Option<(Host, Zeroizing<String>)> {
    let is_stopped = self.stop_of_edited() == Some(Stop::KeyOwner);
    let form = &mut self.servers.form.key;
    let owner = form.owner.read(cx).value().trim().to_owned();
    let is_pasting = form.mode == KeyMode::Paste;
    let had_owner = form.saved.as_ref().is_some_and(|host| !known_owner(host).is_empty());
    let key = form.key.read(cx).secret().filter(|_| is_pasting);
    let key = Zeroizing::new(key.map_or_else(String::new, |key| key.expose().trim().to_owned()));
    let missing = if is_pasting && key.is_empty() {
      Some("Paste the key first.")
    } else if owner.is_empty() && (is_pasting || is_stopped || had_owner) {
      Some(OWNER_MISSING)
    } else {
      None
    };
    form.message = missing.map(Message::new);
    if missing.is_some() {
      return None;
    }
    form.key.update(cx, SecretField::clear);
    Some((host.with_key_owner((!owner.is_empty()).then_some(owner)), key))
  }

  fn ask_for_code(&mut self, pending: Box<Pending>, window: &mut Window, cx: &mut Context<Self>) {
    let form = &mut self.servers.form.key;
    form.phase = Phase::Code(pending);
    let code = form.code.clone();
    code.update(cx, |code, cx| code.focus(window, cx));
    cx.notify();
  }

  fn pick_key_mode(&mut self, mode: KeyMode, window: &mut Window, cx: &mut Context<Self>) {
    if self.servers.form.is_busy() || self.servers.form.key.mode == mode {
      return;
    }
    self.end_try(window, cx);
    let form = &mut self.servers.form.key;
    form.mode = mode;
    // Another key may have another owner.
    let owner = form.saved.as_ref().filter(|_| mode == KeyMode::Keep);
    let owner = owner.map(known_owner).unwrap_or_default();
    form.owner.update(cx, |input, cx| input.set_value(owner, window, cx));
  }

  fn remedy(&mut self, remedy: Remedy, window: &mut Window, cx: &mut Context<Self>) {
    match remedy {
      Remedy::Address(address) => {
        self.end_try(window, cx);
        let form = &self.servers.form;
        form
          .address
          .update(cx, |input, cx| input.set_value(address, window, cx));
        window.focus(&form.key.password.focus_handle(cx), cx);
      }
      Remedy::Paste => {
        self.pick_key_mode(KeyMode::Paste, window, cx);
        window.focus(&self.servers.form.key.key.focus_handle(cx), cx);
      }
    }
  }

  /// Why Mako does not talk to the host that the form changes, as it is now.
  fn stop_of_edited(&self) -> Option<Stop> {
    let name = self.servers.form.editing.as_ref()?;
    self.hosts.iter().find(|host| host.host().name() == name)?.stop()
  }
}

pub struct Message {
  remedy: Option<Remedy>,
  text: SharedString,
}

impl Message {
  fn new(text: impl Into<SharedString>) -> Self {
    Self {
      remedy: None,
      text: text.into(),
    }
  }

  fn of(failed: &SignInFailed, is_editing: bool) -> Self {
    let mut remedy = None;
    let mut text = match &*failed.cause {
      Cause::Host(error @ mako_monitor::Error::Configuration(mako_config::Error::Keyring(_))) => {
        format!("Mako saved nothing, because it could not use {error}. Unlock the keyring, then sign in again.")
      }
      Cause::Key(KeyError::NotAllowed) => {
        remedy = Some(Remedy::Paste);
        failed.to_string()
      }
      Cause::SignIn(SignInError::AnotherAddress(urls)) => {
        remedy = urls.iter().find(|url| is_secure(url)).cloned().map(Remedy::Address);
        failed.to_string()
      }
      Cause::SignIn(SignInError::Connection(mako_sources::Error::CertificateChanged {
        ..
      })) => {
        let advice = if is_editing {
          "Review the certificate notice under this form, then sign in again."
        } else {
          "Check the address."
        };
        format!(
          "This host showed a certificate that is not the one Mako saved for this address. Mako sent it no password. \
           {advice}"
        )
      }
      Cause::SignIn(SignInError::Connection(error)) => format!("Mako could not sign in: {error}"),
      _ => failed.to_string(),
    };
    if failed.left.is_some() {
      text.push_str(" See the notice under this form.");
    }
    Self {
      remedy,
      text: text.into(),
    }
  }
}

enum Phase {
  Code(Box<Pending>),
  Idle,
  /// Waits for TrueNAS, and says what for.
  Waiting(SharedString),
}

/// What a button next to a message does.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Remedy {
  Address(String),
  Paste,
}

impl super::servers::ServersScreen {
  pub(super) fn is_waiting_for(&self, number: u64) -> bool {
    self.waiting.as_ref().is_some_and(|(waiting, _)| *waiting == number)
  }

  /// Numbers a try, so that its answer cannot be taken for the answer to another one.
  pub(super) fn start_try(&mut self) -> (u64, Cancel) {
    let cancel = Cancel::default();
    self.tries += 1;
    self.waiting = Some((self.tries, cancel.clone()));
    (self.tries, cancel)
  }
}

fn is_plain(address: &str) -> bool {
  let scheme = address.trim().as_bytes().get(..7);
  scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case(b"http://"))
}

fn is_secure(url: &str) -> bool {
  let host = Host::new("new", url, SourceType::TrueNas).and_then(|host| host.url());
  host.is_ok_and(|url| url.scheme() == "https")
}

fn known_owner(host: &Host) -> String {
  host.key_owner().clone().unwrap_or_default()
}

/// Reads a field and empties it. This leaves copies in memory.
fn take(input: &Entity<InputState>, window: &mut Window, cx: &mut Context<Mako>) -> Zeroizing<String> {
  let text = Zeroizing::new(input.read(cx).value().to_string());
  input.update(cx, |input, cx| input.set_value("", window, cx));
  text
}

/// Takes a secret out of its field, which wipes it there.
fn take_secret(field: &Entity<SecretField>, cx: &mut App) -> Zeroizing<String> {
  field.update(cx, |field, cx| {
    let secret = field.secret();
    field.clear(cx);
    Zeroizing::new(secret.map_or_else(String::new, |secret| secret.expose().to_owned()))
  })
}
