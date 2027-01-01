//! Read the file off the window thread. Only the second press can ask for a restart.

use std::{
  io::ErrorKind,
  path::{Path, PathBuf},
};

use gpui_kit::{
  Context, Div, InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, base::A11yDisabledExt, div, prelude::FluentBuilder,
};
use mako_config::setup::Refusal;
use mako_monitor::{ImportError, ImportQuestion};

use super::{Answer, Setup, count};
use crate::{
  app::Mako,
  format,
  leave::Way,
  screens::{
    Screen,
    docs_folder::{Pick, typed_path},
  },
  ui::{
    self, Kind, button, button_of,
    field::text_input,
    link,
    notice::{self, Tone, notice},
  },
};

#[derive(Default)]
pub(super) enum Incoming {
  Asking(Box<ImportQuestion>, bool, Vec<usize>),
  Closing,
  Copying,
  Failed(String, String),
  Picking,
  Reading(PathBuf),
  #[default]
  Rest,
  Typed,
}

impl Mako {
  pub(crate) fn begin_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let setup = &mut self.options.setup;
    let Incoming::Asking(question, ..) = &setup.incoming else {
      return;
    };
    let question = question.clone();
    let monitor = self.monitor.clone();
    setup.incoming = Incoming::Copying;
    window.focus(&self.focus, cx);
    cx.notify();
    cx.spawn_in(window, async move |this, cx| {
      let path = question.path.clone();
      let result = cx
        .background_executor()
        .spawn(async move { monitor.ask_import(&question) })
        .await;
      let _ = this.update_in(cx, |this, window, cx| {
        match result {
          Ok(copy) => {
            this.options.setup.incoming = Incoming::Closing;
            this.restart(Some(copy), cx);
          }
          Err(ImportError::Changed) => this.read_setup(path, true, window, cx),
          Err(error) => {
            this.options.setup.incoming = refused(error);
            if this.shows_setup() {
              window.focus(&this.options.setup.title, cx);
            }
          }
        }
        cx.notify();
      });
    })
    .detach();
  }

  pub(crate) fn cancel_question(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
    if matches!(
      self.options.setup.incoming,
      Incoming::Rest | Incoming::Closing | Incoming::Copying
    ) {
      return false;
    }
    self.take_import(Pick::Cancelled, window, cx);
    true
  }

  pub(super) fn incoming(&self, off: bool, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    let setup = &self.options.setup;
    let palette = &self.palette;
    let mut buttons = notice::buttons(None::<Div>);
    let mut facts = div().flex().flex_col().gap(ui::gap::ROW);
    let mut tone = Tone::Plain;
    let mut has_facts = false;
    let mut close = "Cancel";
    let (title, text) = match &setup.incoming {
      Incoming::Asking(question, changed, expanded) => {
        let plan = question.plan();
        let (hosts, rules, places) = (&plan.hosts, &plan.rules, &plan.destinations);
        let empty = plan.servers.is_empty() && plan.places.is_empty() && plan.watch.is_empty();
        let fresh = hosts.go.is_empty()
          && hosts.stay.is_empty()
          && rules.go.is_empty()
          && places.go.is_empty()
          && places.stay.is_empty();
        let title = if *changed {
          "The setup changed while this was open. Look again"
        } else if empty {
          "This file is empty. Remove every host, rule and destination here?"
        } else if fresh {
          "Fill this Mako with the setup in the file?"
        } else {
          "Replace this setup with the one in the file?"
        };
        tone = if empty {
          Tone::Bad
        } else if *changed {
          Tone::Warning
        } else {
          Tone::Ask
        };
        let label = if empty { "Remove all of it" } else { "Replace it" };
        buttons = buttons.child(
          button_of(Kind::Sure, "import-yes", label, palette)
            .when(off, |b| ui::off(b, palette))
            .when(!off, |b| {
              b.on_click(cx.listener(|this, _, window, cx| this.leave(Way::Import, window, cx)))
            })
            .child(label)
            .a11y_disabled(off)
            .test_support(),
        );
        let mut lines = Vec::new();
        if *changed {
          lines.push("Mako did nothing yet. These are the new facts.".to_owned());
        }
        let export = question.export();
        lines.push(format!(
          "{}, saved {} at {} by Mako {}.",
          file(&question.path),
          format::local_day(export.saved_at).strftime("%-d %b %Y"),
          format::time(export.saved_at, self.settings.clock()),
          plain(&export.mako, 200)
        ));
        if fresh {
          lines.push("Nothing goes.".into());
        } else {
          lines.push(format!(
            "Going: {}, {} and {}.",
            count(hosts.go.len(), "host"),
            count(rules.go.len(), "rule"),
            count(places.go.len(), "destination")
          ));
        }
        lines.push(format!(
          "Coming: {}, {} and {}. Staying: {}.",
          count(hosts.come.len(), "host"),
          count(rules.come.len(), "rule"),
          count(places.come.len(), "destination"),
          count(hosts.stay.len(), "host")
        ));
        lines.push("Mako saves a copy of this setup first, then closes and opens again. That takes a few seconds, and no alert goes out meanwhile.".into());
        if off {
          lines.push("Mako cannot reach a watcher that can save now, so it cannot import.".into());
        }
        let lost = plan.lost();
        if !lost.is_empty() {
          facts = facts.child(
            div()
              .text_color(palette.warn)
              .child(format!("What the copy cannot bring back: {}.", lost.join(", "))),
          );
        }
        let gone = hosts
          .go
          .iter()
          .map(|name| {
            self
              .settings
              .hosts()
              .iter()
              .find(|host| host.name() == name)
              .map_or_else(
                || name.clone(),
                |host| format!("{name} ({:?}, {})", host.source(), host.address()),
              )
          })
          .collect::<Vec<_>>();
        for (at, (head, names)) in [
          ("Hosts that go, with their key and history", &gone),
          ("Rules that go", &rules.go),
          ("Destinations that go", &places.go),
          ("Hosts that come", &hosts.come),
          ("Hosts that keep their key, approval and history", &hosts.stay),
          ("Rules that come", &rules.come),
          ("Destinations that come", &places.come),
          ("Destinations that keep their address or key", &places.stay),
        ]
        .into_iter()
        .enumerate()
        {
          if names.is_empty() {
            continue;
          }
          let all = expanded.contains(&at);
          let mut text = names
            .iter()
            .take(if all { names.len() } else { 3 })
            .map(|name| plain(name, 200))
            .collect::<Vec<_>>()
            .join(", ");
          if !all && names.len() > 3 {
            text += &format!(" and {} more", names.len() - 3);
          }
          let mut row = div().flex().flex_col().items_start().gap(ui::gap::TIGHT).child(
            div()
              .text_color(if at < 3 { palette.warn } else { palette.strong })
              .child(head),
          );
          let whole = plain(
            &names
              .iter()
              .take(if all { names.len() } else { 3 })
              .map(|name| plain(name, 1000))
              .collect::<Vec<_>>()
              .join(", "),
            1000,
          );
          row = row.child(
            div()
              .id(SharedString::from(format!("import-list-{at}")))
              .aria_label(text.clone())
              .tooltip(ui::tooltip(whole, palette))
              .child(text)
              .test_support(),
          );
          if names.len() > 3 {
            let label = if all {
              "Show fewer".to_owned()
            } else {
              format!("Show all {}", names.len())
            };
            row = row.child(
              link(SharedString::from(format!("import-more-{at}")), label, palette)
                .aria_expanded(all)
                .on_click(cx.listener(move |this, _, _, cx| {
                  if let Incoming::Asking(_, _, expanded) = &mut this.options.setup.incoming {
                    if all {
                      expanded.retain(|n| *n != at);
                    } else {
                      expanded.push(at);
                    }
                    cx.notify();
                  }
                }))
                .test_support(),
            );
          }
          facts = facts.child(row);
        }
        let mut notes = Vec::new();
        if let Some(themes) = &plan.themes
          && !themes.notes.is_empty()
        {
          let text = themes
            .notes
            .iter()
            .map(|line| plain(line, 300))
            .collect::<Vec<_>>()
            .join("\n");
          facts = facts.child(div().text_color(palette.strong).child("Themes")).child(
            div()
              .id("import-themes")
              .aria_label(text.clone())
              .child(text)
              .test_support(),
          );
        }
        if plan.shorter
          && let Some(history) = &plan.options.history
        {
          notes.push(format!(
            "History gets shorter. The file keeps {} days and you keep {}. Older readings go within the hour.",
            history.days(),
            self.settings.history().days()
          ));
        }
        if plan.alerts > 0 {
          notes.push(format!(
            "Open alerts: {}. Each ends and starts again if its trouble is still there.",
            plan.alerts
          ));
        }
        if let Some((from, to)) = &plan.renamed {
          notes.push(format!(
            "This computer: {} gets the name {} and keeps its history.",
            plain(from, 200),
            plain(to, 200)
          ));
        }
        for key in &plan.keys {
          notes.push(format!(
            "“{}” stays on {}. Delete it in the TrueNAS web interface.",
            plain(&key.name, 200),
            plain(&key.address, 200)
          ));
        }
        for approval in &plan.approvals {
          notes.push(format!(
            "The agent on {} goes on knowing this Mako.",
            plain(&approval.host, 200)
          ));
        }
        for (name, why) in &plan.changed {
          notes.push(format!("{}: {} Give its key or address again.", plain(name, 200), why));
        }
        for name in &plan.outside {
          notes.push(format!("Set outside Mako: {name} stays as it is."));
        }
        let wait = &plan.waiting;
        let keys = plan
          .servers
          .iter()
          .filter(|server| {
            server.value().source == mako_config::SourceType::TrueNas && wait.keys.contains(&server.id())
          })
          .count();
        if keys > 0 || !wait.destinations.is_empty() || wait.outside || !wait.approvals.is_empty() {
          notes.push(format!(
            "What needs you afterwards: {} and {}. Approvals and the outside address can wait.",
            count(keys, "TrueNAS key"),
            count(wait.destinations.len(), "destination")
          ));
        }
        facts = facts.children(notes);
        has_facts = true;
        (title.to_owned(), lines.join("\n"))
      }
      Incoming::Failed(title, text) => {
        tone = Tone::Warning;
        close = "Close";
        buttons = buttons.child(
          button("import-retry", "Pick another file", palette)
            .on_click(cx.listener(|this, _, window, cx| this.pick_import(window, cx)))
            .child("Pick another file")
            .test_support(),
        );
        (title.clone(), format!("{text} Nothing changed."))
      }
      Incoming::Picking => ("Waiting for the file window…".into(), String::new()),
      Incoming::Reading(path) => (format!("Reading {}…", file(path)), String::new()),
      Incoming::Typed => {
        buttons = buttons.child(
          button("import-read", "Read the file", palette)
            .on_click(cx.listener(|this, _, window, cx| this.typed_import(window, cx)))
            .child("Read the file")
            .test_support(),
        );
        (
          "This desktop offers no file window. Type where the file is".into(),
          String::new(),
        )
      }
      _ => return None,
    };
    buttons = buttons.child(
      button("import-cancel", close, palette)
        .on_click(cx.listener(|this, _, window, cx| this.take_import(Pick::Cancelled, window, cx)))
        .child(close)
        .test_support(),
    );
    let is_busy = matches!(setup.incoming, Incoming::Picking | Incoming::Reading(_));
    let role = if matches!(setup.incoming, Incoming::Asking(..)) {
      Role::AlertDialog
    } else {
      Role::Alert
    };
    let input =
      matches!(setup.incoming, Incoming::Typed).then(|| text_input(&setup.typed, "Where the file is", false, palette));
    let summary = (!text.is_empty()).then(|| {
      div()
        .id("import-summary")
        .aria_label(text.clone())
        .child(text)
        .test_support()
    });
    let question = if is_busy {
      notice::waiting("import-question", title, palette)
    } else {
      notice("import-question", tone, title.clone(), [""; 0], palette)
        .aria_label(title)
        .role(role)
    };
    Some(
      question
        .test_support()
        .track_focus(&setup.title)
        .children(summary)
        .children(input)
        .child(buttons)
        .when(has_facts, |question| question.child(facts)),
    )
  }

  pub(super) fn pick_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.options.setup.answer = Answer::Rest;
    self.options.setup.incoming = Incoming::Picking;
    cx.notify();
    if cfg!(test) {
      return;
    }
    let picking = cx.prompt_for_paths(PathPromptOptions {
      directories: false,
      files: true,
      multiple: false,
      prompt: Some("Import".into()),
    });
    cx.spawn_in(window, async move |this, cx| {
      let pick = Pick::from_answer(
        picking
          .await
          .ok()
          .map(|answer| answer.map(|paths| paths.and_then(|paths| paths.into_iter().next()))),
      );
      let _ = this.update_in(cx, |this, window, cx| {
        if matches!(this.options.setup.incoming, Incoming::Picking) {
          this.take_import(pick, window, cx);
        }
      });
    })
    .detach();
  }

  pub(crate) fn take_import(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
    let is_shown = self.shows_setup();
    let setup = &mut self.options.setup;
    match pick {
      Pick::Cancelled => {
        setup.incoming = Incoming::Rest;
        if is_shown {
          window.focus(&setup.import, cx);
        }
      }
      Pick::Folder(path) => self.read_setup(path, false, window, cx),
      Pick::NoWindow => {
        setup.incoming = Incoming::Typed;
        if is_shown {
          setup.typed.update(cx, |field, cx| field.focus(window, cx));
        }
      }
    }
    cx.notify();
  }

  pub(super) fn typed_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(path) = typed_path(&self.options.setup.typed.read(cx).value()) {
      self.read_setup(path, false, window, cx);
    } else {
      self.error = Some("Type a path first.".into());
      cx.notify();
    }
  }

  fn read_setup(&mut self, path: PathBuf, changed: bool, window: &mut Window, cx: &mut Context<Self>) {
    let monitor = self.monitor.clone();
    self.options.setup.incoming = Incoming::Reading(path.clone());
    self.options.setup.read += 1;
    let read = self.options.setup.read;
    cx.notify();
    cx.spawn_in(window, async move |this, cx| {
      let result = cx
        .background_executor()
        .spawn(async move { monitor.read_import(&path) })
        .await;
      let _ = this.update_in(cx, |this, window, cx| {
        let is_shown = this.shows_setup();
        let setup = &mut this.options.setup;
        if setup.read != read || !matches!(setup.incoming, Incoming::Reading(_)) || this.screen != Screen::Options {
          return;
        }
        setup.incoming = match result {
          Ok(question) => Incoming::Asking(Box::new(question), changed, Vec::new()),
          Err(error) => refused(error),
        };
        if is_shown {
          window.focus(&setup.title, cx);
        }
        cx.notify();
      });
    })
    .detach();
  }
}

impl Setup {
  pub(crate) fn importing(&self) -> Option<(&'static str, &'static str)> {
    match self.incoming {
      Incoming::Copying => Some(("Saving a copy of this setup…", "Nothing else can be used now.")),
      Incoming::Closing => Some((
        "Mako closes now and opens again",
        "If it does not come back in a minute, open it by hand.",
      )),
      _ => None,
    }
  }

  pub(crate) fn restart_failed(&mut self) {
    if matches!(self.incoming, Incoming::Closing) {
      self.incoming = Incoming::Failed("Not imported: Mako could not restart".into(), String::new());
    }
  }
}

pub(super) fn plain(text: &str, limit: usize) -> String {
  let mut chars = text
    .chars()
    .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'));
  let mut line = chars.by_ref().take(limit).collect::<String>();
  if chars.next().is_some() {
    line.push('…');
  }
  line
}

fn file(path: &Path) -> String {
  plain(&path.file_name().unwrap_or_default().to_string_lossy(), 200)
}

fn refused(error: ImportError) -> Incoming {
  let (title, text) = match error {
    ImportError::Refused(reason) => match reason {
      Refusal::Broken(part) => (
        "Mako cannot read all of this file".into(),
        format!("Check the {}. Export again on the other computer.", plain(&part, 200)),
      ),
      Refusal::Duplicate {
        kind,
        name,
      } => (
        format!("More than one {kind} has the name {}", plain(&name, 200)),
        "Give one of them another name on the other computer, then export again.".into(),
      ),
      Refusal::Newer(version) => (
        format!("A newer Mako wrote this file: {}", plain(&version, 200)),
        "Update this Mako, then import.".into(),
      ),
      Refusal::NotSetup => (
        "This is no setup file of Mako".into(),
        "Pick the file that “Export” made.".into(),
      ),
      Refusal::Open(e) if e.kind() == ErrorKind::NotFound => (
        "Mako cannot open the file: it is not there".into(),
        "Is the drive or the share still there?".into(),
      ),
      Refusal::Open(e) => (
        format!("Mako cannot open the file: {e}"),
        "Change its rights, or pick another.".into(),
      ),
      Refusal::TooLarge => (
        "This file is too large".into(),
        "A setup file has 16 MiB at most, 200 hosts, 100 rules and 20 destinations.".into(),
      ),
    },
    ImportError::Monitor(mako_monitor::Error::AnotherWindow) => (
      "Another Mako is open".into(),
      "Close every other Mako, also one with other settings, then try again.".into(),
    ),
    ImportError::Export(mako_monitor::ExportError::Place(e)) | ImportError::File(e) => (
      "Not imported: the copy of this setup could not be saved".into(),
      e.to_string(),
    ),
    _ => ("Not imported".into(), plain(&error.to_string(), 300)),
  };
  Incoming::Failed(title, text)
}
