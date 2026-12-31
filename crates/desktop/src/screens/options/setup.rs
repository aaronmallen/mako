use std::{io::ErrorKind, path::PathBuf};

use gpui_kit::{
  AppContext, Context, Div, Entity, FocusHandle, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled,
  TestSupportExt, Window,
  base::A11yDisabledExt,
  component::input::{InputEvent, InputState},
  div,
  prelude::FluentBuilder,
  px,
};
use mako_monitor::{Counts, ExportError, WatcherState};

use crate::{
  app::Mako,
  screens::{
    Screen,
    docs_folder::{Pick, typed_path},
  },
  widget::button,
};

const WARNING: &str = "The file holds the addresses of your hosts. Keep it out of public places. It holds no key, no password, no docs and no history.";

enum Answer {
  Failed(String, String, Retry),
  Rest,
  Saved(PathBuf, Counts),
  Saving,
  Typed(Option<String>, Option<PathBuf>),
  Window(String),
}

impl Answer {
  fn busy(&self) -> bool {
    matches!(self, Self::Saving | Self::Window(_))
  }
}

impl Mako {
  pub(crate) fn list_copies(&mut self, cx: &mut Context<Self>) {
    let folder = self.monitor.copies_folder();
    let looking = cx.background_executor().spawn(async move {
      let count = folder
        .read_dir()
        .ok()?
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json") && entry.path().is_file())
        .count();
      (count > 0).then_some((count, folder))
    });
    cx.spawn(async move |this, cx| {
      let copies = looking.await;
      let _ = this.update(cx, |this, cx| {
        this.options.setup.copies = copies;
        cx.notify();
      });
    })
    .detach();
  }

  pub(super) fn setup_options(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let setup = &self.options.setup;
    let watcher = self.alerts.watcher();
    let unavailable = match watcher.state() {
      WatcherState::Watching if watcher.shown().as_ref().is_some_and(|shown| !shown.is_old) => None,
      WatcherState::Connecting => Some("Mako is still connecting to the watcher"),
      WatcherState::CannotRead(_) => Some("The watcher cannot use its file"),
      WatcherState::MakoTooOld => Some("This Mako is too old for the watcher that runs"),
      WatcherState::Stopped => Some("The watcher stopped by a fault"),
      _ => Some("Mako cannot reach the watcher"),
    };
    let off = setup.answer.busy() || unavailable.is_some();
    let row = div()
      .flex()
      .flex_wrap()
      .gap(px(8.0))
      .items_center()
      .child(
        div()
          .flex_1()
          .min_w(palette.text_width(300.0))
          .max_w_full()
          .child(
            div()
              .text_color(palette.strong)
              .child("Hosts, options, layouts and alert rules in one file"),
          )
          .child(
            div()
              .id("setup-warning")
              .aria_label(WARNING)
              .text_color(palette.muted)
              .text_size(palette.text_size(18.0))
              .child(WARNING)
              .test_support(),
          ),
      )
      .child(
        button("setup-export", "Export", palette)
          .track_focus(&setup.export)
          .when(off, |b| palette.disabled(b.cursor_default(), 0.4))
          .when(!off, |b| {
            b.on_click(cx.listener(|this, _, window, cx| this.pick_export(window, cx)))
          })
          .child("Export")
          .test_support()
          .a11y_disabled(off),
      );
    let mut body = div().flex().flex_col().gap(px(10.0)).p(px(16.0)).child(row);
    if let Some((count, path)) = &setup.copies {
      let text = if *count == 1 {
        "1 copy of an older setup is in …/mako/setups.".into()
      } else {
        format!("{count} copies of older setups are in …/mako/setups.")
      };
      let path = path.clone();
      body = body.child(
        div().flex().flex_wrap().gap(px(8.0)).items_center().child(text).child(
          button("setup-copies", "Folder of the copies", palette)
            .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&path)))
            .child("Folder of the copies"),
        ),
      );
    }
    let mut buttons = div().flex().flex_wrap().gap(px(8.0));
    let mut close = true;
    let (title, line, color) = match &setup.answer {
      Answer::Rest => {
        let Some(title) = unavailable else {
          return self.group("Move this setup", [body]);
        };
        close = false;
        buttons = buttons.child(
          button("setup-alerts", "Go to Alerts", palette)
            .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Alerts, window, cx)))
            .child("Go to Alerts"),
        );
        let line = match watcher.state() {
          WatcherState::Connecting => "The alert rules live there, so neither button works until it answers.",
          WatcherState::MakoTooOld => "Update Mako, then try again.",
          _ => "The alert rules live there, so neither button works now. Alerts says what to do.",
        };
        (title.to_owned(), line.to_owned(), palette.warn)
      }
      Answer::Window(name) => {
        close = false;
        (
          "Waiting for the file window…".into(),
          format!("Mako suggests the name {name}."),
          palette.line,
        )
      }
      Answer::Saving => {
        close = false;
        ("Saving the setup…".into(), String::new(), palette.line)
      }
      Answer::Saved(path, counts) => {
        let path = path.clone();
        let text = path.display().to_string();
        buttons = buttons.child(
          button("setup-folder", "Open its folder", palette)
            .on_click(cx.listener(move |_, _, _, cx| {
              if let Some(folder) = path.parent() {
                cx.open_with_system(folder);
              }
            }))
            .child("Open its folder"),
        );
        let title = if *counts == Counts::default() {
          "Saved: the options and layouts. There is no host, rule or destination yet".into()
        } else {
          format!(
            "Saved: {}, {} and {}",
            count(counts.hosts, "host"),
            count(counts.rules, "rule"),
            count(counts.destinations, "destination")
          )
        };
        (title, text, palette.good)
      }
      Answer::Typed(error, existing) => {
        let label = if existing.is_some() {
          "Confirm: write over it"
        } else {
          "Save"
        };
        buttons = buttons.child(
          button("setup-save", label, palette)
            .on_click(cx.listener(|this, _, window, cx| this.typed_export(window, cx)))
            .child(label)
            .test_support(),
        );
        if existing.is_some() {
          (
            "A file with that name is there already".into(),
            "Press again to write over it.".into(),
            palette.warn,
          )
        } else if let Some(error) = error {
          (error.clone(), String::new(), palette.warn)
        } else {
          (
            "This desktop offers no file window. Type where the file goes".into(),
            String::new(),
            palette.line,
          )
        }
      }
      Answer::Failed(title, reason, retry) => {
        let label = match retry {
          Retry::Close => None,
          Retry::Pick => Some("Pick another place"),
          Retry::Save(_) => Some("Try again"),
          Retry::Servers => Some("Go to Servers"),
        };
        if let Some(label) = label {
          let retry = retry.clone();
          buttons = buttons.child(
            button("setup-retry", label, palette)
              .on_click(cx.listener(move |this, _, window, cx| match &retry {
                Retry::Close => (),
                Retry::Pick => this.pick_export(window, cx),
                Retry::Save(path) => this.save_export(path.clone(), false, window, cx),
                Retry::Servers => this.go(Screen::Servers, window, cx),
              }))
              .child(label),
          );
        }
        (title.clone(), reason.clone(), palette.bad)
      }
    };
    let typed = matches!(setup.answer, Answer::Typed(..));
    if close {
      let label = if typed { "Cancel" } else { "Close" };
      buttons = buttons.child(
        button("setup-close", label, palette)
          .on_click(cx.listener(|this, _, window, cx| this.take_export(Pick::Cancelled, window, cx)))
          .child(label)
          .test_support(),
      );
    }
    let answer = div()
      .flex()
      .flex_col()
      .gap(px(8.0))
      .border_2()
      .border_color(color)
      .py(px(14.0))
      .px(px(16.0))
      .child(
        div()
          .id("setup-answer")
          .track_focus(&setup.title)
          .aria_label(title.clone())
          .text_color(palette.strong)
          .child(title)
          .test_support(),
      )
      .when(!line.is_empty(), |d| d.child(line))
      .when(typed, |d| d.child(self.path_input(&setup.typed, "Where the file goes")))
      .child(buttons);
    self.group("Move this setup", [body.child(answer)])
  }

  pub(crate) fn take_export(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
    let setup = &mut self.options.setup;
    match pick {
      Pick::Cancelled => {
        setup.answer = Answer::Rest;
        window.focus(&setup.export, cx);
      }
      Pick::NoWindow => {
        setup.answer = Answer::Typed(None, None);
        setup.typed.update(cx, |input, cx| input.focus(window, cx));
      }
      Pick::Folder(path) => self.save_export(path, false, window, cx),
    }
    cx.notify();
  }

  fn pick_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.options.setup.answer.busy() {
      return;
    }
    let Some(home) = dir_spec::home() else {
      return self.take_export(Pick::NoWindow, window, cx);
    };
    let name = format!("mako-setup-{}.json", &mako_docs::stamp(mako_model::now())[..10]);
    self.options.setup.answer = Answer::Window(name.clone());
    cx.notify();
    if cfg!(test) {
      return;
    }
    let picking = cx.prompt_for_new_path(&home, Some(&name));
    cx.spawn_in(window, async move |this, cx| {
      let pick = Pick::from_answer(picking.await.ok());
      let _ = this.update_in(cx, |this, window, cx| this.take_export(pick, window, cx));
    })
    .detach();
  }

  fn save_export(&mut self, path: PathBuf, check: bool, window: &mut Window, cx: &mut Context<Self>) {
    if matches!(self.options.setup.answer, Answer::Saving) {
      return;
    }
    self.options.setup.answer = Answer::Saving;
    cx.notify();
    let monitor = self.monitor.clone();
    let saving = cx.background_executor().spawn(async move {
      if check {
        if path.is_dir() {
          return Answer::Typed(Some("That is a folder. Add a name for the file.".into()), None);
        }
        if path.parent().is_some_and(|p| !p.as_os_str().is_empty() && !p.is_dir()) {
          return Answer::Typed(Some("That folder does not exist".into()), None);
        }
        if path.exists() {
          return Answer::Typed(None, Some(path));
        }
      }
      match monitor.export(&path) {
        Ok(counts) => Answer::Saved(path, counts),
        Err(error) => failed(error, path, monitor.settings().hosts()),
      }
    });
    cx.spawn_in(window, async move |this, cx| {
      let answer = saving.await;
      let _ = this.update_in(cx, |this, window, cx| {
        this.options.setup.answer = answer;
        if this.screen == Screen::Options {
          window.focus(&this.options.setup.title, cx);
        }
        cx.notify();
      });
    })
    .detach();
  }

  fn typed_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let setup = &mut self.options.setup;
    let Answer::Typed(_, existing) = &setup.answer else {
      return;
    };
    let Some(path) = typed_path(&setup.typed.read(cx).value()) else {
      setup.answer = Answer::Typed(Some("Type a path first.".into()), None);
      cx.notify();
      return;
    };
    let check = existing.as_ref() != Some(&path);
    self.save_export(path, check, window, cx);
  }
}

#[derive(Clone)]
enum Retry {
  Close,
  Pick,
  Save(PathBuf),
  Servers,
}

pub struct Setup {
  answer: Answer,
  copies: Option<(usize, PathBuf)>,
  export: FocusHandle,
  title: FocusHandle,
  pub(crate) typed: Entity<InputState>,
}

impl Setup {
  pub(super) fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let typed = cx.new(|cx| InputState::new(window, cx).placeholder("~/Documents/mako-setup.json"));
    cx.subscribe_in(&typed, window, |this, _, event: &InputEvent, window, cx| {
      match event {
        InputEvent::Change if matches!(this.options.setup.answer, Answer::Typed(..)) => {
          this.options.setup.answer = Answer::Typed(None, None)
        }
        InputEvent::PressEnter {
          ..
        } => this.typed_export(window, cx),
        _ => return,
      }
      cx.notify();
    })
    .detach();
    Self {
      answer: Answer::Rest,
      copies: None,
      export: cx.focus_handle().tab_index(0).tab_stop(true),
      title: cx.focus_handle(),
      typed,
    }
  }
}

fn count(n: usize, noun: &str) -> String {
  format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn failed(error: ExportError, path: PathBuf, hosts: &[mako_config::Host]) -> Answer {
  let old = "The old file, if there was one, is still there.";
  let (reason, detail, retry) = match &error {
    ExportError::Place(e) => match e.kind() {
      ErrorKind::StorageFull => ("the disk is full".into(), old, Retry::Save(path)),
      ErrorKind::PermissionDenied => ("no right to write in that place".into(), old, Retry::Pick),
      ErrorKind::NotFound => (
        "the place is gone".into(),
        "Is the drive or the share still there?",
        Retry::Pick,
      ),
      ErrorKind::Unsupported => (
        "that place cannot keep the file for you alone".into(),
        "Others could read the addresses of your hosts there. Some shares and sticks are like that.",
        Retry::Pick,
      ),
      _ => (error.to_string(), old, Retry::Pick),
    },
    ExportError::Config(_) if hosts.len() > 200 => (
      format!("a setup file holds 200 hosts at most, and there are {}", hosts.len()),
      "Remove some on Servers first.",
      Retry::Close,
    ),
    ExportError::Config(_) => {
      if let Some(host) = hosts.iter().find(|host| host.validate().is_err()) {
        (
          format!("the address of {} holds a password", host.name()),
          "Mako does not write it into a file. Take it out on Servers, then export again.",
          Retry::Servers,
        )
      } else {
        (error.to_string(), old, Retry::Close)
      }
    }
    _ => (error.to_string(), old, Retry::Pick),
  };
  Answer::Failed(format!("Not saved: {reason}"), detail.into(), retry)
}
