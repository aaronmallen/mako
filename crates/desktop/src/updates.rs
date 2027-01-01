use std::{ffi::OsString, path::Path, rc::Rc, sync::Arc, thread, time::Duration};

use gpui_kit::{
  AnyElement, App, Context, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels, Role,
  ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Task, TestSupportExt, Window,
  component::tooltip::Tooltip, div, point, prelude::FluentBuilder, px, relative,
};
use mako_config::InstallUpdates;
use mako_updater::{Check, Download, Progress, Release, Updater};
use tokio::sync::{Mutex, oneshot};

use crate::{
  app::Mako,
  format,
  leave::Way,
  markdown::{Document, View},
  scroll,
  ui::icon::{LARGE, UPDATE, icon},
  widget::button,
};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// The least and the most height of the notes in the banner.
const NOTES_LEAST: Pixels = px(96.0);
const NOTES_MOST: Pixels = px(360.0);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
/// The wrapped header and banner take 300 pixels. Leave the page its top padding and a line.
const ROOM: Pixels = px(300.0 + 24.0 + 28.0);
/// How often Mako looks at whether a day has passed since the last check.
const WAKE_INTERVAL: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy)]
pub enum Action {
  Cancel,
  Check,
  Dismiss,
  Install,
  Later,
  News,
  Notes,
  OpenPage,
  Restart,
}

/// What the keyboard reaches in the banner.
pub struct Banner {
  /// The button that leads to what is new in this version.
  pub(crate) news: FocusHandle,
  pub(crate) notes: FocusHandle,
  /// The button that opens and closes the notes. Its name changes with each press, and the focus stays on it.
  toggle: FocusHandle,
}

impl Banner {
  pub fn new(cx: &App) -> Self {
    let stop = || cx.focus_handle().tab_index(0).tab_stop(true);
    Self {
      news: stop(),
      notes: stop(),
      toggle: stop(),
    }
  }
}

impl Mako {
  /// Asks for the newest release, unless the setting is off or Mako asked less than a day ago.
  pub(crate) fn check_daily(&mut self, cx: &mut Context<Self>) {
    let checked_at = self.updates.checked_at;
    let is_due = checked_at.is_none_or(|at| mako_model::now() - at >= DAY_MS);
    if !self.settings.check_for_updates() || !is_due {
      return;
    }
    if matches!(self.updates.phase, Phase::Current | Phase::Failed(_) | Phase::Idle) {
      self.check_for_updates(cx);
    } else {
      self.learn_newest(cx);
    }
  }

  /// A copy names the pending import. Its restart must run the same version.
  pub(crate) fn restart(&mut self, copy: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
    let importing = copy.is_some();
    if let Some(copy) = copy {
      self.updates.task = Task::ready(());
      self.updates.phase = self.updates.release().cloned().map_or(Phase::Idle, Phase::Available);
      self.updates.is_shown = true;
      let monitor = self.monitor.clone();
      cx.spawn(async move |this, cx| {
        cx.background_executor().timer(Duration::from_secs(10)).await;
        let result = cx
          .background_executor()
          .spawn(async move { monitor.cancel_import(&copy) })
          .await;
        let _ = this.update(cx, |this, cx| {
          this.options.setup.restart_failed();
          this.error = Some(match result {
            Ok(()) => "Mako did not restart. Nothing changed.".into(),
            Err(error) => format!("Mako did not restart and could not cancel the import: {error}").into(),
          });
          cx.notify();
        });
      })
      .detach();
    }
    if importing || self.updates.install(true) {
      if let Some(path) = self.updates.updater.as_ref().and_then(Updater::path)
        && cfg!(target_os = "linux")
      {
        // The program that runs now sits in a folder that goes away with it. The AppImage is what must start.
        cx.set_restart_path(path.to_owned());
      }
      if !cfg!(test) || !importing {
        cx.restart();
      }
    } else if let Phase::Failed(error) = &self.updates.phase {
      self.error = Some(error.clone());
    }
    cx.notify();
  }

  pub(crate) fn run_update_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
    match action {
      Action::Cancel => {
        if let Some(release) = self.updates.release().cloned() {
          self.updates.task = Task::ready(());
          self.updates.phase = Phase::Available(release);
          self.updates.is_shown = true;
        }
      }
      Action::Check => self.check_for_updates(cx),
      Action::Dismiss => self.updates.dismiss(),
      Action::Install => {
        if let Some(release) = self.updates.release().cloned() {
          self.updates.is_shown = true;
          self.download_update(release, cx);
        }
      }
      Action::Later => {
        self.updates.is_shown = false;
        self.updates.shows_notes = false;
      }
      Action::News => {
        // The focus comes back here when the user stays to save something.
        window.focus(&self.banner.news, cx);
        self.leave(Way::News, window, cx);
      }
      Action::Notes => {
        self.updates.shows_notes = !self.updates.shows_notes;
        self.updates.notes_scroll.set_offset(point(px(0.0), px(0.0)));
      }
      Action::OpenPage => {
        if let Some(release) = self.updates.release() {
          cx.open_url(&release.page());
        }
      }
      Action::Restart => self.leave(Way::Restart, window, cx),
    }
    cx.notify();
  }

  /// Checks for updates now and then once a day, for as long as the setting is on.
  pub(crate) fn start_update_checks(&self, cx: &Context<Self>) {
    cx.spawn(async move |this, cx| {
      loop {
        if this.update(cx, Self::check_daily).is_err() {
          return;
        }
        cx.background_executor().timer(WAKE_INTERVAL).await;
      }
    })
    .detach();
  }

  /// Follows a change of the setting. Once it is off, Mako forgets the newest version, and takes none from a check that
  /// still runs. Once it is on, Mako asks at once.
  pub(crate) fn switch_update_checks(&mut self, cx: &mut Context<Self>) {
    if self.settings.check_for_updates() {
      self.updates.checked_at = None;
      self.check_daily(cx);
    } else {
      self.updates.forget_newest();
    }
  }

  pub(crate) fn update_banner(&self, window: &Window, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    let palette = &self.palette;
    let updates = &self.updates;
    let version = updates.release().map(Release::version).unwrap_or_default();
    let mut progress = None;
    let is_quiet = self.settings.install_updates() == InstallUpdates::OnQuit && !updates.is_shown;
    let (title, detail, actions) = match &updates.phase {
      Phase::Available(_) if updates.is_shown => {
        let notes = if updates.shows_notes {
          "Hide notes"
        } else {
          "What’s new"
        };
        let mut actions = vec![self.install_action()];
        if updates.notes.is_some() {
          actions.push((notes, Action::Notes));
        }
        actions.push(("Later", Action::Later));
        (
          format!("Mako {version} is available"),
          if updates.can_install() {
            format!("You have {}.", Updater::VERSION)
          } else {
            format!(
              "You have {}, which does not install updates by itself.",
              Updater::VERSION
            )
          },
          actions,
        )
      }
      Phase::DownloadFailed(_, error) if updates.is_shown => (
        "The update did not download".to_owned(),
        format!("{error}. Nothing was changed."),
        vec![("Try again", Action::Install), ("Later", Action::Later)],
      ),
      Phase::Downloading(_, done) if !is_quiet => {
        progress = done.percent();
        (
          format!("Downloading Mako {version}"),
          progress.map_or_else(String::new, |percent| format!("{percent}%")),
          vec![("Cancel", Action::Cancel)],
        )
      }
      Phase::Ready(..) if updates.is_shown => (
        format!("Mako {version} is ready to install"),
        "Restart to finish. Monitoring stops for a few seconds.".to_owned(),
        vec![("Restart now", Action::Restart), ("Later", Action::Later)],
      ),
      _ if updates.is_updated => (
        format!("Mako was updated to {}", Updater::VERSION),
        String::new(),
        if self.help.news.is_some() {
          vec![("See what’s new", Action::News), ("Dismiss", Action::Dismiss)]
        } else {
          vec![("Dismiss", Action::Dismiss)]
        },
      ),
      _ => return None,
    };
    let notes = updates
      .notes
      .as_ref()
      .filter(|_| updates.shows_notes && matches!(updates.phase, Phase::Available(_)))
      .map(|notes| self.update_notes(notes, version, window));
    Some(
      div()
        .id("update-banner")
        .bg(palette.wash)
        .border_b_2()
        .border_color(palette.line)
        .flex()
        .flex_none()
        .flex_wrap()
        .gap_x(px(16.0))
        .gap_y(px(8.0))
        .items_center()
        .px(px(24.0))
        .py(px(10.0))
        .child(icon(&UPDATE, LARGE, palette.accent_ink))
        .child(
          div()
            .id("update-title")
            .aria_label(title.clone())
            .max_w_full()
            .role(Role::Status)
            .text_color(palette.strong)
            .child(title)
            .test_support(),
        )
        .child(div().max_w_full().child(detail))
        .children(progress.map(|percent| {
          div()
            .bg(palette.ground)
            .border_2()
            .border_color(palette.line)
            .h(px(14.0))
            .w(px(204.0))
            .child(div().bg(palette.accent).h_full().w(relative(percent as f32 / 100.0)))
        }))
        .child(
          div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .max_w_full()
            .ml_auto()
            .children(self.update_buttons("banner", actions, cx)),
        )
        .children(notes),
    )
  }

  /// The button in the header that brings back a banner put off until later.
  pub(crate) fn update_chip(&self, cx: &Context<Self>) -> Option<AnyElement> {
    let palette = &self.palette;
    let version = self.updates.release().map(Release::version).unwrap_or_default();
    let (label, state) = match self.updates.phase {
      #[cfg(test)]
      _ if self.header_layout.is_some() => ("Restart to update", "ready"),
      Phase::Available(_) | Phase::DownloadFailed(..) => ("Update", "available"),
      Phase::Ready(..) => ("Restart to update", "ready"),
      _ => return None,
    };
    let is_shown = self.updates.is_shown;
    #[cfg(test)]
    let is_shown = is_shown && self.header_layout.is_none();
    (!is_shown).then(|| {
      let spoken = if state == "ready" {
        format!("Restart to update Mako to {version}")
      } else {
        format!("Update Mako to {version}")
      };
      let hint = SharedString::from(format!("Mako {version} is {state}"));
      button("update-chip", spoken, palette)
        .max_w_full()
        .whitespace_normal()
        .h_auto()
        .min_h(px(44.0 * self.text_scale.max(1.0)))
        .bg(palette.wash)
        .border_color(palette.accent)
        .occlude()
        .on_click(cx.listener(|this, _, _, cx| {
          this.updates.is_shown = true;
          cx.notify();
        }))
        .px(px(12.0))
        .text_color(palette.accent_ink)
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
        .child(icon(&UPDATE, LARGE, palette.accent_ink))
        .child(div().min_w(px(0.0)).child(label))
        .test_support()
        .into_any_element()
    })
  }

  /// The version, what is known about newer ones, whether that is a failure, and the buttons that fit, for the options
  /// screen.
  pub(crate) fn update_status(&self, cx: &Context<Self>) -> (String, String, bool, Vec<AnyElement>) {
    let updates = &self.updates;
    let check = ("Check now", Action::Check);
    let (status, actions) = match &updates.phase {
      Phase::Available(release) => (
        format!("Version {} is available", release.version()),
        vec![self.install_action(), check],
      ),
      Phase::Checking => ("Checking…".to_owned(), Vec::new()),
      Phase::Current => (format!("Mako is up to date. {}", self.checked_at()), vec![check]),
      Phase::DownloadFailed(release, error) => (
        format!("Mako {} was not downloaded: {error}", release.version()),
        vec![("Try again", Action::Install)],
      ),
      Phase::Downloading(release, progress) => (
        match progress.percent() {
          None => format!("Downloading {}", release.version()),
          Some(percent) => format!("Downloading {}: {percent}%", release.version()),
        },
        vec![("Cancel", Action::Cancel)],
      ),
      Phase::Failed(error) => {
        let last = updates
          .answered_at
          .map(|at| format!(". Last checked at {}", self.moment(at)));
        (
          format!("{error}{}", last.unwrap_or_default()),
          vec![("Try again", Action::Check)],
        )
      }
      Phase::Idle if updates.is_updated => ("Updated just now".to_owned(), vec![check]),
      Phase::Idle => ("Not checked yet".to_owned(), vec![check]),
      Phase::Ready(release, _) => (
        format!("Version {} is downloaded. Restart to finish", release.version()),
        vec![("Restart now", Action::Restart)],
      ),
    };
    let buttons = self.update_buttons("options", actions, cx);
    let is_bad = matches!(updates.phase, Phase::DownloadFailed(..) | Phase::Failed(_));
    (format!("Mako {}", Updater::VERSION), status, is_bad, buttons)
  }

  fn check_for_updates(&mut self, cx: &mut Context<Self>) {
    let Some(updater) = self.updates.updater.clone() else {
      return;
    };
    let number = self.updates.begin_check();
    self.updates.phase = Phase::Checking;
    self.updates.shows_notes = false;
    let check = cx.background_executor().spawn(async move {
      let check = updater.check();
      let notes = read_notes(&check);
      (check, notes)
    });
    self.updates.task = cx.spawn(async move |this, cx| {
      let (check, notes) = check.await;
      let _ = this.update(cx, |this, cx| this.take_check(number, check, notes, cx));
    });
    cx.notify();
  }

  fn checked_at(&self) -> String {
    let at = self.updates.answered_at.unwrap_or_else(mako_model::now);
    if mako_model::now() - at < 60_000 {
      "Checked just now".to_owned()
    } else {
      format!("Checked at {}", self.moment(at))
    }
  }

  fn download_update(&mut self, release: Release, cx: &mut Context<Self>) {
    let progress = Arc::new(Progress::default());
    self.updates.phase = Phase::Downloading(release.clone(), progress.clone());
    self.updates.shows_notes = false;
    let transfer = self.updates.transfer.clone();
    // A cancel drops this task. The thread may go on to the end of the file, and nobody takes what it returns. The next
    // download waits until then.
    self.updates.task = cx.spawn(async move |this, cx| {
      let ticker = cx.spawn({
        let this = this.clone();
        async move |cx| {
          while this.update(cx, |_, cx| cx.notify()).is_ok() {
            cx.background_executor().timer(PROGRESS_INTERVAL).await;
          }
        }
      });
      let turn = transfer.lock_owned().await;
      #[cfg(test)]
      let _ = this.update(cx, |this, _| this.updates.transfers += 1);
      let (send, receive) = oneshot::channel();
      let new = release.clone();
      // When no thread starts, or it panics, `receive` gives an error.
      let _worker = thread::Builder::new().spawn(move || {
        let _turn = turn;
        let _ = send.send(new.download(&progress).map_err(|error| error.to_string()));
      });
      let result = receive.await.unwrap_or_else(|_| Err("the download stopped".into()));
      drop(ticker);
      let _ = this.update(cx, |this, cx| {
        this.updates.phase = match result {
          Ok(download) => Phase::Ready(release, Box::new(download)),
          Err(error) => {
            log::error!("cannot download {}: {error}", release.version());
            this.updates.is_shown = true;
            Phase::DownloadFailed(release, error.into())
          }
        };
        cx.notify();
      });
    });
    cx.notify();
  }

  fn install_action(&self) -> (&'static str, Action) {
    if self.updates.can_install() {
      ("Update now", Action::Install)
    } else {
      ("Open the release page", Action::OpenPage)
    }
  }

  /// Asks for the newest version alone, while Mako has an update of its own in hand.
  fn learn_newest(&mut self, cx: &Context<Self>) {
    let Some(updater) = self.updates.updater.clone() else {
      return;
    };
    let number = self.updates.begin_check();
    let check = cx.background_executor().spawn(async move { updater.check() });
    cx.spawn(async move |this, cx| {
      let result = check.await;
      let _ = this.update(cx, |this, cx| {
        this.take_newest(number, result.newest);
        cx.notify();
      });
    })
    .detach();
  }

  fn moment(&self, at: i64) -> String {
    format::moment(at, mako_model::now(), self.settings.clock())
  }

  fn take_check(&mut self, number: usize, check: Check, notes: Option<Document>, cx: &mut Context<Self>) {
    self.take_newest(number, check.newest);
    let result = check.release;
    if result.is_ok() {
      self.updates.answered_at = Some(mako_model::now());
    }
    match result {
      Ok(Some(release)) => {
        let is_quiet = self.settings.install_updates() == InstallUpdates::OnQuit && self.updates.can_install();
        self.updates.is_shown = !is_quiet;
        self.updates.notes = notes;
        if is_quiet {
          self.download_update(release, cx);
        } else {
          self.updates.phase = Phase::Available(release);
        }
      }
      Ok(None) => self.updates.phase = Phase::Current,
      Err(error) => {
        log::warn!("cannot check for updates: {error}");
        self.updates.phase = Phase::Failed(format!("Mako cannot check for updates: {error}").into());
      }
    }
    cx.notify();
  }

  fn take_newest(&mut self, number: usize, newest: Option<String>) {
    if self.settings.check_for_updates() {
      self.updates.take_newest(number, newest);
    }
  }

  fn update_buttons(
    &self,
    place: &'static str,
    actions: Vec<(&'static str, Action)>,
    cx: &Context<Self>,
  ) -> Vec<AnyElement> {
    let palette = &self.palette;
    actions
      .into_iter()
      .map(|(label, action)| {
        let is_main = matches!(
          action,
          Action::Install | Action::News | Action::OpenPage | Action::Restart
        );
        button(SharedString::from(format!("{place}: {label}")), label, palette)
          .max_w_full()
          .whitespace_normal()
          .when(palette.face.custom, |b| {
            b.h_auto().min_h(px(44.0 * self.text_scale.max(1.0)))
          })
          .on_click(cx.listener(move |this, _, window, cx| this.run_update_action(action, window, cx)))
          .px(px(16.0))
          .when(is_main, |button| {
            button.bg(palette.accent).text_color(palette.on_accent)
          })
          .child(label)
          .test_support()
          .when(matches!(action, Action::News), |button| {
            button.track_focus(&self.banner.news)
          })
          .when(matches!(action, Action::Notes), |button| {
            button.track_focus(&self.banner.toggle)
          })
          .into_any_element()
      })
      .collect()
  }

  /// The notes of the release on offer. They scroll in a box of their own, so that the buttons and the page stay.
  fn update_notes(&self, notes: &Document, version: &str, window: &Window) -> Div {
    let palette = &self.palette;
    let has_focus = self.banner.notes.is_focused(window) && window.last_input_was_keyboard();
    let room = (window.viewport_size().height - ROOM).clamp(NOTES_LEAST, NOTES_MOST);
    let view = View {
      drawings: None,
      copied: None,
      id: "update-note",
      // The view copies the code itself.
      on_copy: Rc::new(|_, _, _| {}),
      palette,
    };
    let area = div()
      .id("update-notes")
      .aria_label(format!("What is new in Mako {version}"))
      .max_h(room - px(4.0))
      .role(Role::Region)
      .tab_index(0)
      .track_focus(&self.banner.notes)
      .child(
        view
          .render(notes, notes.len())
          .gap(px(10.0))
          .line_height(relative(1.4))
          .px(px(14.0))
          .py(px(10.0))
          .text_size(palette.text_size(20.0)),
      );
    scroll::upright("update-notes-bar", area, &self.updates.notes_scroll)
      .bg(palette.panel)
      .border_2()
      .border_color(if has_focus { palette.strong } else { palette.line })
      .w_full()
  }
}

enum Phase {
  Available(Release),
  Checking,
  /// Nothing newer was found.
  Current,
  DownloadFailed(Release, SharedString),
  Downloading(Release, Arc<Progress>),
  Failed(SharedString),
  Idle,
  Ready(Release, Box<Download>),
}

/// What Mako knows about newer versions of itself.
pub struct Updates {
  /// When a check last got an answer.
  answered_at: Option<i64>,
  /// When Mako last asked for the newest release, by itself or for the user.
  pub(crate) checked_at: Option<i64>,
  /// How many checks have started.
  checks: usize,
  /// Cleared when the user puts the banner off until later.
  is_shown: bool,
  /// Whether this is the first start of a new version, until the user dismisses that news.
  is_updated: bool,
  /// The newest version that is out, for the agents as much as for Mako. Absent while the automatic check is off.
  newest: Option<String>,
  /// The check that `newest` comes from. An answer to an earlier one changes nothing.
  newest_check: usize,
  /// What is new in the release that the last check found.
  notes: Option<Document>,
  pub(crate) notes_scroll: ScrollHandle,
  phase: Phase,
  shows_notes: bool,
  task: Task<()>,
  /// Held by the thread that downloads a release, also after a cancel, so that there is never more than one.
  transfer: Arc<Mutex<()>>,
  /// How many transfers began.
  #[cfg(test)]
  pub(crate) transfers: usize,
  /// Absent in tests, which must not reach for the network.
  updater: Option<Updater>,
}

impl Updates {
  /// Compares this version with the one that ran last, which it keeps in a file in this folder.
  pub fn new(folder: Option<&Path>) -> Self {
    let is_updated = folder.is_some_and(|folder| {
      let path = folder.join("version");
      let last = std::fs::read_to_string(&path).ok();
      let is_new = last.as_deref().map(str::trim) != Some(Updater::VERSION);
      if is_new
        && let Err(error) = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&path, Updater::VERSION))
      {
        log::warn!("cannot remember which version ran: {error}");
        return false;
      }
      is_new && last.is_some()
    });
    Self {
      is_updated,
      updater: Some(Updater::new()),
      ..Self::off()
    }
  }

  /// Updates that never check for anything.
  pub fn off() -> Self {
    Self {
      answered_at: None,
      checked_at: None,
      checks: 0,
      is_shown: true,
      is_updated: false,
      newest: None,
      newest_check: 0,
      notes: None,
      notes_scroll: ScrollHandle::new(),
      phase: Phase::Idle,
      shows_notes: false,
      task: Task::ready(()),
      transfer: Arc::default(),
      #[cfg(test)]
      transfers: 0,
      updater: None,
    }
  }

  /// Ends the news that this version is new.
  pub(crate) const fn dismiss(&mut self) {
    self.is_updated = false;
  }

  /// Installs an update that is waiting, when Mako quits.
  pub fn finish(&mut self) {
    self.install(false);
  }

  /// Whether an agent at this version is behind the newest release, as far as Mako knows.
  pub(crate) fn is_behind(&self, version: &str) -> bool {
    let newest = self.newest.as_ref();
    newest.is_some_and(|newest| mako_updater::is_older(version, newest))
  }

  pub(crate) fn newest(&self) -> Option<&str> {
    self.newest.as_deref()
  }

  /// Counts a check that starts now, and returns its number.
  fn begin_check(&mut self) -> usize {
    self.checked_at = Some(mako_model::now());
    self.checks += 1;
    self.checks
  }

  fn can_install(&self) -> bool {
    self.updater.as_ref().is_some_and(Updater::can_install)
  }

  /// Forgets the newest version, and takes none from a check that runs now.
  fn forget_newest(&mut self) {
    self.newest = None;
    self.newest_check = self.checks;
  }

  fn install(&mut self, starts_again: bool) -> bool {
    match std::mem::replace(&mut self.phase, Phase::Idle) {
      Phase::Ready(release, download) => match download.install(starts_again) {
        Ok(()) => return true,
        Err(error) => {
          log::error!("cannot install {}: {error}", release.version());
          self.phase = Phase::Failed(format!("Mako {} was not installed: {error}", release.version()).into());
        }
      },
      phase => self.phase = phase,
    }
    false
  }

  /// Whether there is a newer version that is not installed yet.
  pub(crate) const fn is_waiting(&self) -> bool {
    self.release().is_some()
  }

  const fn release(&self) -> Option<&Release> {
    match &self.phase {
      Phase::Available(release)
      | Phase::DownloadFailed(release, _)
      | Phase::Downloading(release, _)
      | Phase::Ready(release, _) => Some(release),
      Phase::Checking | Phase::Current | Phase::Failed(_) | Phase::Idle => None,
    }
  }

  /// Keeps the version that a check found. A check that failed found none.
  fn take_newest(&mut self, number: usize, newest: Option<String>) {
    if newest.is_some() && number > self.newest_check {
      self.newest = newest;
      self.newest_check = number;
    }
  }

  #[cfg(all(test, not(target_os = "macos")))]
  pub fn with(updater: Updater) -> Self {
    Self {
      updater: Some(updater),
      ..Self::off()
    }
  }

  #[cfg(all(test, not(target_os = "macos")))]
  pub const fn is_updated(&self) -> bool {
    self.is_updated
  }

  #[cfg(test)]
  pub(crate) fn set_newest(&mut self, version: Option<&str>) {
    self.newest = version.map(ToOwned::to_owned);
  }

  #[cfg(all(test, not(target_os = "macos")))]
  pub const fn set_updated(&mut self) {
    self.is_updated = true;
  }
}

/// What a Mako that restarts passes on, so that it uses the same settings file. The new one can start in another folder.
pub fn restart_arguments(config: Option<&Path>) -> Vec<OsString> {
  config.map_or_else(Vec::new, |config| {
    let config = std::path::absolute(config).unwrap_or_else(|_| config.into());
    vec!["--config".into(), config.into()]
  })
}

/// The notes of the release that a check found, ready to show.
fn read_notes(check: &Check) -> Option<Document> {
  let release = check.release.as_ref().ok()?.as_ref()?;
  release.notes().map(Document::parse).filter(|notes| notes.len() > 0)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod restart_arguments {
    use clap::Parser;
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_nothing_without_a_settings_file() {
      assert_eq!(restart_arguments(None), [""; 0]);
    }

    #[test]
    fn it_names_the_settings_file_by_its_whole_path() {
      let whole = std::env::current_dir().unwrap().join("my lab").join("config.toml");
      for config in [Path::new("my lab/config.toml"), &whole] {
        let arguments = restart_arguments(Some(config));
        assert_eq!(arguments, [OsString::from("--config"), whole.clone().into()]);
        let cli = crate::Cli::try_parse_from(std::iter::once("mako".into()).chain(arguments)).unwrap();
        assert_eq!(cli.config.as_deref(), Some(whole.as_path()));
      }
    }
  }

  mod updates {
    use super::*;

    mod take_newest {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_takes_nothing_from_a_check_older_than_the_last_answer() {
        let mut updates = Updates::off();
        let (first, second) = (updates.begin_check(), updates.begin_check());
        updates.take_newest(second, Some("26.12.3".into()));
        updates.take_newest(first, Some("26.12.2".into()));
        assert_eq!(updates.newest(), Some("26.12.3"));
        let third = updates.begin_check();
        updates.take_newest(third, None);
        assert_eq!(updates.newest(), Some("26.12.3"));
      }

      #[test]
      fn it_takes_nothing_from_a_check_older_than_the_switch() {
        let mut updates = Updates::off();
        let before = updates.begin_check();
        updates.forget_newest();
        updates.take_newest(before, Some("26.12.2".into()));
        assert_eq!(updates.newest(), None);
        let after = updates.begin_check();
        updates.take_newest(after, Some("26.12.3".into()));
        assert_eq!(updates.newest(), Some("26.12.3"));
      }
    }
  }
}
