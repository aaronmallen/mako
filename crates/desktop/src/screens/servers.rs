use gpui_kit::{
  App, AppContext, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement,
  Pixels, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
  component::{
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    input::{Input, InputEvent, InputState},
  },
  div, point,
  prelude::FluentBuilder,
  px, relative,
};
use mako_config::{Gem, Host, SourceType};
use mako_monitor::{Agent, AgentUpdate, Cancel, Computer, HostState, Status};
use mako_sources::Stop;
use zeroize::Zeroizing;

use super::{
  agent_update::is_refused,
  approval::Place,
  key_notices::KeyNotices,
  overview::{cell, row},
  truenas_key::KeyForm,
};
use crate::{
  app::Mako,
  format,
  palette::{Palette, hex},
  scroll,
  secret_field::{SecretField, secret_input},
  widget::{arrows, badge, button, gem_button, heading, panel, segment},
};

/// The padding of the page and the border of the table.
const PAGE_EDGES: f32 = 52.0;

const SOURCES: [(&str, SourceType); 4] = [
  ("TrueNAS API", SourceType::TrueNas),
  ("Agent", SourceType::Agent),
  ("SSH", SourceType::Ssh),
  ("This machine", SourceType::Local),
];

/// The table scrolls sideways in a narrower window.
const TABLE_WIDTH: f32 = 1100.0;

/// The share of the table each column takes, from Order to Actions. The buttons, badges and words fit when the table is
/// at its narrowest.
const WIDTHS: [f32; 8] = [0.105, 0.05, 0.198, 0.1, 0.105, 0.116, 0.092, 0.234];

pub(super) struct Form {
  pub(super) address: Entity<InputState>,
  color: Gem,
  /// Whether the host is the computer that it was, once the user said so.
  computer: Option<Computer>,
  custom: Entity<ColorPickerState>,
  description: Entity<InputState>,
  /// The name of the host to change, or nothing for a new host.
  pub(super) editing: Option<String>,
  pub(super) error: Option<SharedString>,
  pub(super) is_saving: bool,
  pub(super) key: KeyForm,
  /// Whether the user tried to save without saying which computer it is.
  lacks_computer: bool,
  name: Entity<InputState>,
  pub(super) source: SourceType,
}

impl Form {
  fn new(
    color: Gem,
    host: Option<&Host>,
    needs_key: bool,
    stop: Option<Stop>,
    window: &mut Window,
    cx: &mut Context<Mako>,
  ) -> Self {
    let color = host.map_or(color, Host::color);
    let custom = custom_color(
      color,
      |this, color| {
        this.servers.form.recolor(color);
        Ok(())
      },
      window,
      cx,
    );
    let key = KeyForm::new(host.filter(|_| !needs_key), stop, window, cx);
    let mut input = |placeholder: &'static str, value: Option<&String>| {
      let value = value.cloned().unwrap_or_default();
      cx.new(|cx| {
        InputState::new(window, cx)
          .default_value(value)
          .placeholder(placeholder)
      })
    };
    let form = Self {
      custom,
      address: input("backup-box.lan", host.map(Host::address)),
      color,
      computer: None,
      description: input("What this host is for", host.map(Host::description)),
      editing: host.map(|host| host.name().clone()),
      error: None,
      is_saving: false,
      lacks_computer: false,
      name: input("backup-box", host.map(Host::name)),
      source: host.map(Host::source).unwrap_or_default(),
      key,
    };
    // An `http://` address changes what the form says.
    cx.subscribe(&form.address, |_, _, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change) {
        cx.notify();
      }
    })
    .detach();
    form
  }

  /// Whether the form waits for an answer, so that what it was sent must stay as it is.
  pub(super) const fn is_busy(&self) -> bool {
    self.is_saving || !self.key.is_idle()
  }

  fn focuses(&self, cx: &App) -> impl Iterator<Item = FocusHandle> {
    [&self.name, &self.address, &self.description]
      .map(|input| input.focus_handle(cx))
      .into_iter()
      .chain(self.key.focuses(cx))
  }

  fn recolor(&mut self, color: Gem) {
    if !self.is_busy() {
      self.color = color;
    }
  }
}

impl Mako {
  pub(super) fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.end_try(window, cx);
    self.servers.form = Form::new(Gem::default(), None, false, None, window, cx);
    self.servers.is_open = false;
    window.focus(&self.focus, cx);
    cx.notify();
  }

  pub(super) fn field(&self, label: &'static str, hint: Option<SharedString>, input: &Entity<InputState>) -> Div {
    let palette = &self.palette;
    let form = &self.servers.form;
    let input = div().bg(palette.ground).border_2().border_color(palette.line).child(
      Input::new(input)
        .appearance(false)
        .aria_label(label)
        .disabled(form.is_busy() && *input != form.key.code)
        .h(crate::widget::scaled(40.0))
        .min_h(px(40.0))
        .text_size(palette.text_size(19.0)),
    );
    labelled(label, hint, input, palette)
  }

  pub(crate) fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.show_form(None, window, cx);
  }

  pub(crate) fn render_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    self.prepare_approvals(Place::Servers, window, cx);
    let palette = self.palette;
    let width = window.viewport_size().width;
    let is_narrow = width < px(TABLE_WIDTH * self.width_scale().max(1.0) + PAGE_EDGES);
    let is_open = self.servers.is_open;
    let label = if is_open { "Close" } else { "+ Add host" };
    let hosts = match self.hosts.len() {
      1 => "1 host".to_owned(),
      count => format!("{count} hosts"),
    };
    div()
      .flex()
      .flex_col()
      .gap(px(24.0))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(20.0))
          .items_center()
          .child(heading("Servers", 18.0, &palette))
          .child(div().text_color(palette.muted).child(hosts))
          .child(
            button("add-host", label, &palette)
              .bg(palette.accent)
              .ml_auto()
              .on_click(cx.listener(|this, _, window, cx| {
                if this.servers.is_open {
                  this.close_form(window, cx);
                } else {
                  this.open_form(window, cx);
                }
              }))
              .px(px(18.0))
              .text_color(palette.on_accent)
              .child(label)
              .test_support()
              .when_some(self.approvals.add(), |button, focus| button.track_focus(focus)),
          ),
      )
      .when(is_open, |page| page.child(self.form(window, cx)))
      .children(self.hosts.iter().filter_map(|host| self.certificate_notice(host, cx)))
      .children(self.docs_questions(cx))
      .children(self.telling_notices())
      .children(self.approval_notices(cx))
      .children(self.petition_panels(window, cx))
      .children(self.key_notices(cx))
      .children(self.color_picker(cx))
      .when(!self.hosts.is_empty(), |page| {
        page.child(self.server_table(is_narrow, width, cx))
      })
      .child(
        div()
          .line_height(relative(1.5))
          .max_w(palette.text_width(820.0))
          .text_color(palette.muted)
          .child(
            "Keys are kept in the operating system keyring, never in the config file. Mako never saves a TrueNAS \
             password or code. TrueNAS logins drop to a read-only role where TrueNAS offers it.",
          ),
      )
  }

  pub(super) fn save_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.servers.form.is_busy() || self.is_address_refused(cx) {
      return;
    }
    let computer = match self.servers.form.computer {
      _ if !self.asks_for_computer(cx) => Computer::New,
      Some(computer) => computer,
      None => {
        self.servers.form.lacks_computer = true;
        cx.notify();
        return;
      }
    };
    let form = &mut self.servers.form;
    let host = Host::new(&form.name.read(cx).value(), &form.address.read(cx).value(), form.source);
    form.error = None;
    cx.notify();
    let host = match host {
      Ok(host) => host
        .with_color(form.color)
        .with_description(form.description.read(cx).value().trim().to_owned()),
      Err(error) => {
        form.error = Some(error.to_string().into());
        return;
      }
    };
    let (host, key) = match form.source {
      SourceType::TrueNas if form.key.is_sign_in() => return self.sign_in(host, computer, window, cx),
      SourceType::TrueNas => match self.with_typed_key(host, cx) {
        Some(typed) => typed,
        None => return,
      },
      SourceType::Agent | SourceType::Local | SourceType::Ssh => (host, Zeroizing::default()),
    };
    self.servers.form.is_saving = true;
    self.servers.form.key.set_locked(true, cx);
    let (number, _) = self.servers.start_try();
    let editing = self.servers.form.editing.clone();
    let monitor = self.monitor.clone();
    let saving = cx.background_executor().spawn(async move {
      match editing {
        Some(name) => monitor.edit_host_as(&name, host, &key, computer),
        None => monitor.add_host(host, &key).map(|()| None),
      }
    });
    cx.spawn_in(window, async move |this, cx| {
      let result = saving.await;
      let _ = this.update_in(cx, |this, window, cx| {
        let is_waiting = this.servers.is_waiting_for(number);
        match result {
          Ok(left) => {
            if let Some(key) = left {
              this.servers.key_notices.add(key, None);
            }
            if is_waiting {
              this.close_form(window, cx);
            }
          }
          Err(error) if is_waiting => {
            this.servers.waiting = None;
            this.servers.form.is_saving = false;
            this.servers.form.key.set_locked(false, cx);
            this.servers.form.error = Some(error.to_string().into());
          }
          Err(error) => this.error = Some(format!("The host was not saved: {error}").into()),
        }
        this.settings = this.monitor.settings();
        this.show_hosts();
        this.overview.forget_history();
        this.refresh(cx);
      });
    })
    .detach();
  }

  /// A field as `field` makes it, for a secret.
  pub(super) fn secret_field(
    &self,
    label: &'static str,
    hint: Option<SharedString>,
    placeholder: &'static str,
    field: &Entity<SecretField>,
    window: &Window,
    cx: &App,
  ) -> Div {
    let palette = &self.palette;
    let input = secret_input(field, label.into(), placeholder.into(), palette, window, cx);
    labelled(label, hint, input, palette)
  }

  pub(crate) fn show_form(&mut self, host: Option<&Host>, window: &mut Window, cx: &mut Context<Self>) {
    self.end_try(window, cx);
    let shown = host.and_then(|host| self.hosts.iter().find(|shown| shown.host().name() == host.name()));
    let stop = shown.and_then(HostState::stop);
    let needs_key = host.is_some_and(|h| self.settings.waiting().keys.contains(&h.id()));
    self.servers.form = Form::new(self.settings.free_color(), host, needs_key, stop, window, cx);
    self.servers.is_open = true;
    self.servers.picking = None;
    self.scroll.set_offset(point(px(0.0), px(0.0)));
    let name = self.servers.form.name.clone();
    name.update(cx, |name, cx| name.focus(window, cx));
    cx.notify();
  }

  /// Whether an edit may turn a host into another computer, while there are docs that would go on or start anew.
  fn asks_for_computer(&self, cx: &App) -> bool {
    let form = &self.servers.form;
    let Some(name) = form.editing.as_ref().filter(|_| self.settings.docs().is_some()) else {
      return false;
    };
    let mut hosts = self.settings.hosts().iter();
    hosts.find(|host| host.name() == name).is_some_and(|host| {
      let is_local = form.source == SourceType::Local;
      form.source != host.source() || (!is_local && form.address.read(cx).value().trim() != host.address())
    })
  }

  /// Says that a host has a new certificate, and what to do about it.
  fn certificate_notice(&self, host: &HostState, cx: &Context<Self>) -> Option<Div> {
    let Status::CertificateChanged {
      known,
      presented,
    } = host.status()
    else {
      return None;
    };
    let palette = &self.palette;
    let name = host.host().name().clone();
    let is_asking = self
      .servers
      .trusting
      .as_ref()
      .is_some_and(|(host, shown)| *host == name && shown == presented);
    let label = if is_asking {
      "Confirm: trust it"
    } else {
      "Trust the new one"
    };
    let answer = button(
      SharedString::from(format!("trust-{name}")),
      format!("{label} for {name}"),
      palette,
    )
    .on_click({
      let (name, presented) = (name.clone(), presented.clone());
      cx.listener(move |this, _, _, cx| this.trust_certificate(&name, &presented, cx))
    })
    .px(px(16.0))
    .when(is_asking, |button| button.bg(palette.warn).text_color(palette.ground))
    .child(label)
    .test_support();
    Some(
      panel(palette)
        .border_color(palette.warn)
        .flex_row()
        .flex_wrap()
        .gap_x(px(20.0))
        .gap_y(px(12.0))
        .items_center()
        .px(px(20.0))
        .py(px(16.0))
        .child(
          div()
            .flex()
            .flex_auto()
            .flex_col()
            .gap(px(4.0))
            .w(palette.text_width(420.0))
            .min_w(px(0.0))
            .max_w_full()
            .child(
              div()
                .text_color(palette.warn)
                .child(format!("{name} has a new certificate")),
            )
            .child(div().line_height(relative(1.4)).child(format!(
              "Mako stopped talking to it. It was {}, and now it is {}. Trust the new one only if you renewed the \
               certificate or reinstalled TrueNAS yourself.",
              fingerprint(known),
              fingerprint(presented)
            ))),
        )
        .child(
          div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .child(answer)
            .when(is_asking, |buttons| {
              buttons.child(
                button("trust-cancel", "Cancel", palette)
                  .on_click(cx.listener(|this, _, _, cx| {
                    this.servers.trusting = None;
                    cx.notify();
                  }))
                  .px(px(16.0))
                  .child("Cancel")
                  .test_support(),
              )
            }),
        ),
    )
  }

  fn color_picker(&self, cx: &Context<Self>) -> Option<Div> {
    let palette = &self.palette;
    let (name, custom) = self.servers.picking.as_ref()?;
    let host = self.hosts.iter().find(|host| host.host().name() == name)?;
    let pick = {
      let name = name.clone();
      move |this: &mut Self, color: Gem, cx: &mut Context<Self>| {
        let result = this.monitor.set_color(&name, color);
        this.show_change(result, cx);
      }
    };
    Some(
      panel(palette)
        .flex_row()
        .flex_wrap()
        .gap_x(px(20.0))
        .gap_y(px(12.0))
        .items_center()
        .px(px(20.0))
        .py(px(12.0))
        .child(
          div()
            .flex()
            .gap(px(8.0))
            .flex_wrap()
            .max_w_full()
            .child("Gem color for")
            .child(div().text_color(palette.strong).child(name.clone())),
        )
        .child(self.swatches("gem", host.host().color(), custom, pick, cx))
        .child(
          button("close-picker", "Done", palette)
            .ml_auto()
            .on_click(cx.listener(|this, _, _, cx| {
              this.servers.picking = None;
              cx.notify();
            }))
            .px(px(18.0))
            .child("Done")
            .test_support(),
        ),
    )
  }

  /// Asks whether the host that the user edits is still the same computer.
  fn computer_choice(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let form = &self.servers.form;
    let is_missing = form.lacks_computer && form.computer.is_none();
    let hint = match form.computer {
      None if is_missing => "Say whether this is the same computer.".into(),
      None => "Mako asks because its docs either go on or start anew.".into(),
      Some(Computer::New) => format!(
        "Its docs start anew. The old docs stay in the folder as \"{} (until {})\".",
        form.editing.as_deref().unwrap_or_default(),
        format::whole_day(mako_model::now())
      ),
      Some(Computer::Same) => "Its docs go on: notes, facts and the change log stay with it.".into(),
    };
    let choices = [("The same computer", Computer::Same), ("A new computer", Computer::New)];
    div()
      .flex()
      .flex_col()
      .gap(px(6.0))
      .items_start()
      .child(
        div()
          .text_color(palette.muted)
          .child("The address or the source changed. Is this still the same computer?"),
      )
      .child(
        div()
          .border_2()
          .border_color(palette.line)
          .flex()
          .children(choices.into_iter().enumerate().map(|(index, (label, computer))| {
            segment(label, label, form.computer == Some(computer), index == 1, palette)
              .on_click(cx.listener(move |this, _, _, cx| {
                if !this.servers.form.is_busy() {
                  this.servers.form.computer = Some(computer);
                  cx.notify();
                }
              }))
              .test_support()
          })),
      )
      .child(
        div()
          .id("computer-hint")
          .aria_label(hint.clone())
          .role(if is_missing { Role::Alert } else { Role::Status })
          .text_color(if is_missing { palette.warn } else { palette.muted })
          .child(hint)
          .test_support(),
      )
  }

  fn form(&self, window: &Window, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let form = &self.servers.form;
    let hint = match form.source {
      SourceType::Agent => "Install mako-agent on the host, then type its address here. It needs no token.",
      SourceType::Local => {
        "Reads the computer Mako runs on directly. No agent, no SSH, no address. History is kept only while Mako is \
         open."
      }
      SourceType::Ssh => {
        "Uses your SSH key and your SSH config. No install on the host. History has gaps while Mako is closed."
      }
      SourceType::TrueNas => "Sign in and Mako makes its own API key, or paste a key you made in TrueNAS.",
    };
    let is_local = form.source == SourceType::Local;
    let has_local = self
      .settings
      .hosts()
      .iter()
      .any(|host| host.source() == SourceType::Local && Some(host.name()) != form.editing.as_ref());
    let hint = if has_local && !is_local {
      format!("{hint} This machine is already in the list.")
    } else {
      hint.to_owned()
    };
    let title = match &form.editing {
      Some(name) => format!("Edit {name}"),
      None => "Add a host".to_owned(),
    };
    let is_signing_in = form.source == SourceType::TrueNas && form.key.is_sign_in();
    let save = match &form.editing {
      _ if form.is_saving => "Saving",
      Some(_) if is_signing_in => "Sign in and save",
      None if is_signing_in => "Sign in and add",
      Some(_) => "Save changes",
      None => "Save host",
    };
    let is_busy = form.is_busy();
    let is_refused = self.is_address_refused(cx);
    let row = || div().flex().flex_wrap().gap(px(16.0));
    panel(palette)
      .gap(px(16.0))
      .p(px(20.0))
      .child(heading(title, 13.0, palette))
      .child(
        row()
          .child(self.field("Name", None, &form.name))
          .when(!is_local, |row| row.child(self.field("Address", None, &form.address))),
      )
      .child(self.field(
        "Description",
        Some("Shown at the top of this host’s detail view.".into()),
        &form.description,
      ))
      .child(
        div()
          .flex()
          .flex_col()
          .gap(px(6.0))
          .child(div().text_color(palette.muted).child("How it reports"))
          .child(
            div().flex().child(
              div()
                .border_2()
                .border_color(palette.line)
                .flex()
                .max_w_full()
                .flex_wrap()
                .children(SOURCES.into_iter().enumerate().map(|(index, (label, source))| {
                  let is_off = is_busy || (source == SourceType::Local && has_local);
                  segment(label, label, source == form.source, index + 1 == SOURCES.len(), palette)
                    .when(is_off, |choice| palette.disabled(choice.cursor_default(), 0.4))
                    .when(!is_off, |choice| {
                      choice.on_click(cx.listener(move |this, _, window, cx| {
                        this.end_try(window, cx);
                        this.servers.form.error = None;
                        this.servers.form.source = source;
                      }))
                    })
                    .test_support()
                })),
            ),
          )
          .child(div().text_color(palette.muted).child(hint))
          .children(self.source_words().map(|words| {
            div()
              .id("source-words")
              .aria_label(words.clone())
              .line_height(relative(1.4))
              .role(Role::Status)
              .text_color(palette.warn)
              .child(words)
              .test_support()
          })),
      )
      .child(
        div()
          .flex()
          .flex_col()
          .gap(px(6.0))
          .child(div().text_color(palette.muted).child("Gem color"))
          .child(
            self
              .swatches(
                "form-gem",
                form.color,
                &form.custom,
                |this, color, cx| {
                  this.servers.form.recolor(color);
                  cx.notify();
                },
                cx,
              )
              .when(is_busy, |swatches| palette.disabled(swatches, 0.4)),
          ),
      )
      .when(form.source == SourceType::TrueNas, |panel| {
        panel.child(self.key_fields(window, cx))
      })
      .children(
        form
          .error
          .clone()
          .map(|error| div().text_color(palette.warn).child(error)),
      )
      .when(self.asks_for_computer(cx), |panel| {
        panel.child(self.computer_choice(cx))
      })
      .child(if form.key.is_idle() {
        row()
          .gap(px(12.0))
          .child(
            button("save-host", save, palette)
              .bg(palette.accent)
              .px(px(18.0))
              .text_color(palette.on_accent)
              .when(is_refused, |button| palette.disabled(button.cursor_default(), 0.4))
              .when(!is_refused, |button| {
                button.on_click(cx.listener(|this, _, window, cx| this.save_host(window, cx)))
              })
              .child(save)
              .test_support(),
          )
          .child(
            button("cancel-host", "Cancel", palette)
              .on_click(cx.listener(|this, _, window, cx| this.close_form(window, cx)))
              .px(px(18.0))
              .child("Cancel")
              .test_support(),
          )
      } else {
        self.sign_in_buttons(cx)
      })
  }

  fn move_host(&mut self, name: &str, by: isize, cx: &mut Context<Self>) {
    let result = self.monitor.move_host(name, by);
    self.show_change(result, cx);
  }

  fn server_row(&self, index: usize, host: &HostState, is_narrow: bool, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let name = host.host().name().clone();
    let source = host.host().source();
    let is_asking = self.approvals.give_ups.is_removing(&name);
    let buttons = self.approvals.buttons(&name);
    let label = if is_asking { "Confirm" } else { "Remove" };
    let notice = self.agent_notice(host);
    let press = notice.as_ref().and_then(|notice| notice.press);
    let agent = host.agent().as_ref();
    let has_gone = agent.is_some_and(|agent| *agent.update() == AgentUpdate::NotBack);
    let is_updating = agent.is_some_and(Agent::is_updating);
    let note = [
      is_updating.then_some("The update goes on at the host."),
      self
        .settings
        .docs()
        .is_some()
        .then_some("Its docs stay in the docs folder."),
    ];
    let note = note.into_iter().flatten().collect::<Vec<_>>().join(" ");
    let (status, color, detail) = match host.status() {
      Status::CertificateChanged {
        ..
      } => ("Certificate changed".to_owned(), palette.warn, host.detail().clone()),
      _ if host.is_slow() => ("Slow to read".to_owned(), palette.warn, host.detail().clone()),
      Status::Connected => ("Connected".to_owned(), palette.good, host.detail().clone()),
      Status::Offline(_) if is_refused(host) => ("Refused".to_owned(), palette.warn, "version unknown".to_owned()),
      Status::Offline(_) if has_gone => {
        let since = self.last_seen(host).map(|at| format!(" since {at}"));
        let status = format!("Not back{}", since.unwrap_or_default());
        (status, palette.warn, host.detail().clone())
      }
      Status::Offline(reason) => {
        let since = host.last_seen().map_or_else(
          || "Offline".to_owned(),
          |at| {
            format!(
              "Offline since {}",
              format::moment(at, self.captured_at, self.settings.clock())
            )
          },
        );
        (since, palette.muted, reason.clone())
      }
      Status::Pending => ("Pending".to_owned(), palette.warn, host.detail().clone()),
      Status::Restarting(_) => ("Restarting".to_owned(), palette.strong, host.detail().clone()),
      Status::Stopped {
        ..
      } => ("Stopped".to_owned(), palette.warn, host.detail().clone()),
    };
    let address = match source {
      SourceType::Local => "this computer".to_owned(),
      SourceType::Agent | SourceType::Ssh | SourceType::TrueNas => host.host().address().clone(),
    };
    let step = |arrow: &'static str, direction: &'static str, by: isize, is_end: bool| {
      let name = name.clone();
      button(
        SharedString::from(format!("{direction}-{name}")),
        format!("Move {name} {direction}"),
        palette,
      )
      .px(px(0.0))
      .w(crate::widget::scaled(44.0))
      .min_w(px(44.0))
      .when(is_end, |button| palette.disabled(button.cursor_default(), 0.3))
      .when(!is_end, |button| {
        button.on_click(cx.listener(move |this, _, _, cx| this.move_host(&name, by, cx)))
      })
      .child(arrows(arrow, palette.text))
      .test_support()
    };
    let is_picking = self
      .servers
      .picking
      .as_ref()
      .is_some_and(|(picking, _)| *picking == name);
    let actions = div()
      .flex()
      .max_w_full()
      .flex_wrap()
      .justify_end()
      .gap(px(8.0))
      .children(press.map(|press| self.agent_button("servers", &name, press, None, cx)))
      .child(
        button(
          SharedString::from(format!("edit-{name}")),
          format!("Edit {name}"),
          palette,
        )
        .on_click({
          let host = host.host().clone();
          cx.listener(move |this, _, window, cx| this.show_form(Some(&host), window, cx))
        })
        .px(px(12.0))
        .text_size(palette.text_size(18.0))
        .child("Edit")
        .test_support()
        .when_some(buttons, |button, (edit, _)| button.track_focus(edit)),
      )
      .child(
        button(
          SharedString::from(format!("remove-{name}")),
          format!("{label} {name}"),
          palette,
        )
        .on_click({
          let name = name.clone();
          cx.listener(move |this, _, window, cx| this.remove_host(&name, true, window, cx))
        })
        .px(px(12.0))
        .text_size(palette.text_size(18.0))
        .when(is_asking, |button| {
          button
            .bg(palette.warn)
            .border_color(palette.warn)
            .text_color(palette.ground)
        })
        .child(label)
        .test_support()
        .when_some(buttons, |button, (_, remove)| button.track_focus(remove)),
      );
    row(palette)
      .py(px(8.0))
      .child(
        cell(WIDTHS[0], 20.0, 0.0)
          .flex()
          .gap(px(6.0))
          .child(step("▲", "up", -1, index == 0))
          .child(step("▼", "down", 1, index + 1 == self.hosts.len())),
      )
      .child(
        cell(WIDTHS[1], 12.0, 0.0).child(
          gem_button(
            SharedString::from(format!("color-{name}")),
            format!("Change gem color for {name}"),
            palette.gem(host.host().color()),
            is_picking,
            palette,
          )
          .on_click({
            let (name, color) = (name.clone(), host.host().color());
            cx.listener(move |this, _, window, cx| {
              this.servers.picking = (!is_picking).then(|| (name.clone(), panel_color(&name, color, window, cx)));
              cx.notify();
            })
          })
          .test_support(),
        ),
      )
      .child(
        cell(WIDTHS[2], 12.0, 12.0)
          .child(div().text_color(palette.strong).child(name.clone()))
          .when(!host.host().description().is_empty(), |cell| {
            cell.child(
              div()
                .mt(px(2.0))
                .text_color(palette.muted)
                .text_size(palette.text_size(18.0))
                .child(host.host().description().clone()),
            )
          })
          .children(self.stop_note(host, cx))
          .children(notice.map(|notice| div().mt(px(6.0)).child(self.agent_words("servers", &name, &notice, cx))))
          .when(is_narrow, |cell| {
            cell.children(press.map(|press| {
              let update = self.agent_button("servers, narrow", &name, press, None, cx);
              div().flex().mt(px(6.0)).child(update)
            }))
          })
          .children(self.approval_warning(host, cx)),
      )
      .child(cell(WIDTHS[3], 12.0, 12.0).child(address))
      .child(
        cell(WIDTHS[4], 12.0, 12.0).flex().child(
          badge(source.to_string(), palette.source(source))
            .max_w_full()
            .whitespace_normal(),
        ),
      )
      .child(
        cell(WIDTHS[5], 12.0, 12.0)
          .text_color(palette.muted)
          .child(detail)
          .children(self.approval_line(host, cx)),
      )
      .child(cell(WIDTHS[6], 12.0, 12.0).text_color(color).child(status))
      .child(
        cell(WIDTHS[7], 0.0, 20.0)
          .flex()
          .flex_col()
          .gap(px(4.0))
          .items_end()
          .child(actions)
          .when(is_asking && !note.is_empty(), |cell| {
            cell.child(
              div()
                .id(SharedString::from(format!("servers: note {name}")))
                .text_color(palette.muted)
                .text_right()
                .text_size(palette.text_size(18.0))
                .aria_label(note.clone())
                .child(note)
                .test_support(),
            )
          }),
      )
  }

  fn server_table(&self, is_narrow: bool, width: Pixels, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    // The box about an approval stays in view while the table scrolls under it.
    let details_width = (width - px(PAGE_EDGES + 40.0)).min(px(760.0));
    let columns = [
      ("Order", 20.0),
      ("Gem", 12.0),
      ("Host", 12.0),
      ("Address", 12.0),
      ("Source", 12.0),
      ("Detail", 12.0),
      ("Status", 12.0),
    ];
    let table = div()
      .id("servers")
      .when_some(self.approvals.table(), |table, focus| table.track_focus(focus))
      .child(
        div()
          .min_w(px(TABLE_WIDTH * self.width_scale().max(1.0)))
          .text_size(palette.text_size(19.0))
          .w_full()
          .child(
            row(palette)
              .border_t_0()
              .min_h(px(44.0))
              .text_color(palette.muted)
              .children(
                columns
                  .into_iter()
                  .zip(WIDTHS)
                  .map(|((label, left), width)| cell(width, left, 12.0).child(label)),
              )
              .child(cell(WIDTHS[7], 12.0, 20.0).text_right().child("Actions")),
          )
          .children(
            self
              .hosts
              .iter()
              .enumerate()
              .flat_map(|(index, host)| {
                let details = self.approval_box(Place::Servers, host, cx).map(|details| {
                  div()
                    .pb(px(12.0))
                    .pl(-self.servers.table.offset().x + px(20.0))
                    .child(div().w(details_width).child(details))
                });
                [Some(self.server_row(index, host, is_narrow, cx)), details]
              })
              .flatten(),
          ),
      );
    panel(palette).child(
      scroll::Across::new("servers-bar", table)
        .track(&self.servers.table)
        .foot(),
    )
  }

  /// Shows the hosts as a change left them, even while Mako is paused.
  fn show_change(&mut self, result: Result<(), mako_monitor::Error>, cx: &mut Context<Self>) {
    if let Err(error) = result {
      self.error = Some(format!("The change was not saved: {error}").into());
    }
    self.settings = self.monitor.settings();
    self.show_hosts();
    self.overview.forget_history();
    self.refresh(cx);
  }

  /// Says why Mako stopped talking to a host. It sits under the name, where a narrow window shows it.
  fn stop_note(&self, host: &HostState, cx: &Context<Self>) -> Option<Div> {
    let Status::Stopped {
      reason,
      stop,
    } = host.status()
    else {
      return None;
    };
    let palette = &self.palette;
    let name = host.host().name();
    let reason = match stop {
      _ if host.host().source() == SourceType::TrueNas && self.settings.waiting().keys.contains(&host.host().id()) => {
        "Stopped. Mako has no saved key for this host. Edit it here, then sign in or paste a key."
      }
      Stop::KeyOwner => "Stopped. Mako needs the name of the account that owns its key.",
      Stop::Other => reason,
      Stop::PlainHttp => "Stopped. The address starts with http://, and Mako sends no key there.",
    };
    let fix = button(
      SharedString::from(format!("fix-{name}")),
      format!("Fix {name}"),
      palette,
    )
    .border_color(palette.warn)
    .on_click({
      let host = host.host().clone();
      cx.listener(move |this, _, window, cx| this.show_form(Some(&host), window, cx))
    })
    .px(px(12.0))
    .text_size(palette.text_size(18.0))
    .child("Fix it")
    .test_support();
    Some(
      div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .items_start()
        .mt(px(6.0))
        .text_size(palette.text_size(18.0))
        .child(
          div()
            .line_height(relative(1.35))
            .text_color(palette.warn)
            .child(reason.to_owned()),
        )
        .child(fix),
    )
  }

  /// A row of the eight gems to pick from.
  fn swatches(
    &self,
    id: &'static str,
    chosen: Gem,
    custom: &Entity<ColorPickerState>,
    pick: impl Fn(&mut Self, Gem, &mut Context<Self>) + Clone + 'static,
    cx: &Context<Self>,
  ) -> Div {
    let palette = &self.palette;
    let is_custom = matches!(chosen, Gem::Custom(_));
    let swatches = div()
      .max_w_full()
      .flex()
      .flex_wrap()
      .gap(px(8.0))
      .children(Gem::ALL.map(|color| {
        let pick = pick.clone();
        let label = color.to_string();
        gem_button(
          SharedString::from(format!("{id}-{label}")),
          label,
          palette.gem(color),
          color == chosen,
          palette,
        )
        .on_click(cx.listener(move |this, _, _, cx| pick(this, color, cx)))
        .test_support()
      }));
    swatches.child(
      div()
        .bg(if is_custom { palette.wash } else { palette.ground })
        .border_2()
        .border_color(if is_custom { palette.accent } else { palette.line })
        .flex()
        .gap(px(8.0))
        .h(crate::widget::scaled(44.0))
        .min_h(px(44.0))
        .items_center()
        .px(px(10.0))
        .text_size(palette.text_size(18.0))
        .child("Custom")
        .child(ColorPicker::new(custom).accessibility_label("Custom gem color")),
    )
  }

  fn trust_certificate(&mut self, name: &str, presented: &str, cx: &mut Context<Self>) {
    let shown = (name.to_owned(), presented.to_owned());
    if self.servers.trusting.as_ref() != Some(&shown) {
      self.servers.trusting = Some(shown);
      cx.notify();
      return;
    }
    self.servers.trusting = None;
    let monitor = self.monitor.clone();
    let trust = cx.background_executor().spawn(async move {
      let (name, fingerprint) = shown;
      monitor.trust_certificate(&name, &fingerprint)
    });
    cx.spawn(async move |this, cx| {
      let result = trust.await;
      let _ = this.update(cx, |this, cx| this.show_change(result, cx));
    })
    .detach();
  }
}

pub struct ServersScreen {
  pub(super) form: Form,
  is_open: bool,
  pub key_notices: KeyNotices,
  /// The host whose gem color is being picked.
  picking: Option<(String, Entity<ColorPickerState>)>,
  /// How far the table is scrolled sideways.
  table: ScrollHandle,
  /// How many times the form was sent.
  pub(crate) tries: u64,
  /// The host whose new certificate the user is asked to confirm, and the fingerprint they were shown.
  trusting: Option<(String, String)>,
  /// The number of the try that the form waits for, and what ends it.
  pub(super) waiting: Option<(u64, Cancel)>,
}

impl ServersScreen {
  pub fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    Self {
      form: Form::new(Gem::default(), None, false, None, window, cx),
      is_open: false,
      key_notices: KeyNotices::default(),
      picking: None,
      table: ScrollHandle::new(),
      trusting: None,
      tries: 0,
      waiting: None,
    }
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.form.focuses(cx).any(|focus| focus.is_focused(window))
  }

  pub fn leave(&mut self) {
    self.picking = None;
    self.trusting = None;
  }

  #[cfg(test)]
  pub fn field_named(&self, label: &str) -> Entity<InputState> {
    let form = &self.form;
    match label {
      "Address" => form.address.clone(),
      label => form.key.field_named(label),
    }
  }

  /// What the form says about the key.
  #[cfg(test)]
  pub fn message(&self) -> Option<String> {
    self.form.key.message()
  }

  #[cfg(all(test, not(target_os = "macos")))]
  pub fn picker(&self) -> Option<Entity<ColorPickerState>> {
    self.picking.as_ref().map(|(_, picker)| picker.clone())
  }

  #[cfg(test)]
  pub fn secret_named(&self, label: &str) -> Option<Entity<SecretField>> {
    self.form.key.secret_named(label)
  }
}

/// The ends of a certificate's SHA-256 fingerprint, which is enough to compare two by eye.
pub(super) fn fingerprint(hex: &str) -> String {
  let bytes: Vec<&str> = (0..hex.len() / 2)
    .filter_map(|at| hex.get(at * 2..at * 2 + 2))
    .collect();
  match bytes[..] {
    [one, two, three, .., four, five] => format!("SHA-256 {one}:{two}:{three}:…:{four}:{five}"),
    _ => hex.to_owned(),
  }
}

/// A picker for a color of the user's own, and what to do with the one they pick.
fn custom_color(
  color: Gem,
  pick: impl Fn(&mut Mako, Gem) -> Result<(), mako_monitor::Error> + 'static,
  window: &mut Window,
  cx: &mut Context<Mako>,
) -> Entity<ColorPickerState> {
  let start = match color {
    Gem::Custom(color) => color,
    _ => 0x88_88_88,
  };
  let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(gpui_kit::rgb(start)));
  cx.subscribe(&picker, move |this, _, event: &ColorPickerEvent, cx| {
    if let ColorPickerEvent::Change(Some(color)) = event {
      // The last byte is how see-through the color is, which a gem never is.
      let result = pick(this, Gem::Custom(hex(color.to_rgb())));
      this.show_change(result, cx);
    }
  })
  .detach();
  picker
}

/// An input with its name above it and a hint below.
fn labelled(label: &'static str, hint: Option<SharedString>, input: impl IntoElement, palette: &Palette) -> Div {
  div()
    .flex()
    .flex_auto()
    .flex_col()
    .gap(px(6.0))
    .w(palette.text_width(300.0))
    .min_w(px(0.0))
    .max_w_full()
    .child(
      div()
        .id(SharedString::from(format!("field {label}")))
        .test_support()
        .text_color(palette.muted)
        .child(label),
    )
    .child(input)
    .children(hint.map(|hint| {
      div()
        .text_color(palette.muted)
        .text_size(palette.text_size(18.0))
        .child(hint)
    }))
}

fn panel_color(name: &str, color: Gem, window: &mut Window, cx: &mut Context<Mako>) -> Entity<ColorPickerState> {
  let name = name.to_owned();
  custom_color(
    color,
    move |this, color| this.monitor.set_color(&name, color),
    window,
    cx,
  )
}
