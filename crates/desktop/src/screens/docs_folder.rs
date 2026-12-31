//! The folder with the docs: how the user picks it, what is wrong with it and whose docs are in it.

use std::{
  collections::{BTreeMap, BTreeSet},
  path::{Path, PathBuf},
};

use gpui_kit::{
  App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, PathPromptOptions,
  Role, SharedString, Stateful, StatefulInteractiveElement, Styled, TestSupportExt, Window,
  base::A11yDisabledExt,
  component::{
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
  },
  div,
  prelude::FluentBuilder,
  px, relative,
};
use mako_docs::{Answer, Holds, Problem};
use mako_monitor::{Docs, Lead, Monitor, Returned};

use super::{Screen, options::Page};
use crate::{
  app::Mako,
  format,
  widget::{button, heading, link, panel, panel_header},
};

/// How many letters of a long path show, from its end.
const PATH_END: usize = 44;
const WAITING: &str =
  "The folder window of your system is open. Mako waits for your pick. Cancel there changes nothing.";
const WARNING: &str = "The files hold addresses and software versions. Keep the folder out of public places, such as a \
                       public Git repository. Mako writes plain files and never commits to Git.";

/// What Mako asks before it changes the folder.
enum Ask {
  Change { folder: PathBuf, holds: Holds },
  Stop,
}

pub struct DocsFolder {
  ask: Option<Ask>,
  has_window: bool,
  is_hosts_open: bool,
  is_path_open: bool,
  /// Whether the folder window of the system is open.
  is_waiting: bool,
  pub now: Docs,
  /// The hosts whose question the user answers by itself.
  split: BTreeSet<String>,
  typed: Entity<InputState>,
  typed_error: Option<SharedString>,
}

impl DocsFolder {
  pub fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let typed = cx.new(|cx| InputState::new(window, cx).placeholder("~/Documents/lab-docs"));
    cx.subscribe_in(&typed, window, |this, _, event: &InputEvent, _, cx| {
      match event {
        InputEvent::Change => this.docs_folder.typed_error = None,
        InputEvent::PressEnter {
          ..
        } => this.use_typed_folder(cx),
        _ => return,
      }
      cx.notify();
    })
    .detach();
    Self {
      ask: None,
      has_window: true,
      is_hosts_open: false,
      is_path_open: false,
      is_waiting: false,
      now: Docs::default(),
      split: BTreeSet::new(),
      typed,
      typed_error: None,
    }
  }

  /// Whether something is wrong with the whole folder.
  pub const fn has_folder_problem(&self) -> bool {
    self.now.problem.is_some()
  }

  /// Whether a box says what is wrong with the folder or with the docs of a host.
  pub fn has_problem(&self) -> bool {
    self.now.problem.is_some() || self.now.hosts.values().any(|docs| docs.problem.is_some())
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.typed.focus_handle(cx).is_focused(window)
  }

  /// Forgets a question that the user did not answer.
  pub fn leave(&mut self) {
    self.ask = None;
  }

  #[cfg(test)]
  pub fn typed(&self) -> Entity<InputState> {
    self.typed.clone()
  }
}

impl Mako {
  /// Asks for a folder on the page of a host, in the place of what needs one.
  pub(super) fn docs_first_use(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let state = &self.docs_folder;
    let (title, why) = if self.screen == Screen::Changes {
      (
        "This is what the agents keep. A docs folder adds the rest",
        "With a folder: the changes of hosts with no agent, your own entries and comments, entries for the whole lab, and a log that stays when an agent is gone.",
      )
    } else {
      (
        "Pick a folder for your docs",
        "Notes and the change log live in a folder of plain files that you pick. Facts and software show without one.",
      )
    };
    let label = if state.has_window {
      "Pick a folder…"
    } else {
      "Pick a folder in Options"
    };
    let is_waiting = state.is_waiting;
    div()
      .id("docs-first-use")
      .aria_label(format!("{title}. {why} {WARNING}"))
      .border_2()
      .border_color(palette.line)
      .border_dashed()
      .flex()
      .flex_col()
      .gap(px(10.0))
      .items_start()
      .line_height(relative(1.4))
      .m(px(20.0))
      .px(px(20.0))
      .py(px(24.0))
      .role(Role::Group)
      .child(div().text_color(palette.strong).child(title))
      .child(div().max_w_full().text_color(palette.muted).child(why))
      .child(div().max_w_full().text_color(palette.muted).child(WARNING))
      .child(
        button("docs-first-pick", label, palette)
          .border_color(palette.accent)
          .when(is_waiting, |button| palette.disabled(button.cursor_default(), 0.4))
          .on_click(cx.listener(|this, _, window, cx| {
            if this.docs_folder.has_window {
              this.pick_folder(cx);
            } else {
              this.options.tabs.open(Page::Docs);
              this.go(Screen::Options, window, cx);
            }
          }))
          .child(label)
          .test_support()
          .a11y_disabled(is_waiting),
      )
      .when(is_waiting, |notice| {
        notice.child(
          div()
            .id("docs-waiting")
            .aria_label(WAITING)
            .max_w_full()
            .role(Role::Status)
            .text_color(palette.strong)
            .child(WAITING)
            .test_support(),
        )
      })
      .test_support()
  }

  /// The group "Docs" in Options.
  pub(super) fn docs_options(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let state = &self.docs_folder;
    let folder = self.settings.docs().as_ref().map(|folder| folder.display().to_string());
    let is_outside = Monitor::has_docs_from_outside();
    let hint = if is_outside {
      "This folder comes from the variable MAKO_DOCS, so it cannot be changed here. Unset the variable to pick a folder \
       in Mako."
    } else if folder.is_some() {
      "Notes and the change log of every host live here, and your entries for the whole lab, all as plain files."
    } else {
      "Notes, the change logs and your entries for the whole lab live in a folder of plain files that you pick. Until then Mako shows facts, software, containers and ports. Changes shows only what connected agents keep."
    };
    let part = || div().border_color(palette.grid).border_t_2().px(px(20.0)).py(px(12.0));
    let row = part()
      .flex()
      .flex_wrap()
      .gap_x(px(24.0))
      .gap_y(px(8.0))
      .items_center()
      .justify_between()
      .child(
        div()
          .flex()
          .flex_1()
          .flex_col()
          .gap(px(4.0))
          .items_start()
          .min_w(palette.text_width(280.0))
          .max_w_full()
          .child(div().text_color(palette.strong).child("Docs folder"))
          .child(
            div()
              .line_height(relative(1.4))
              .max_w_full()
              .text_color(palette.muted)
              .text_size(palette.text_size(18.0))
              .child(hint),
          )
          .children(folder.as_ref().map(|folder| self.docs_path(folder)))
          .children(folder.as_ref().filter(|folder| is_cut(folder)).map(|_| {
            let is_open = state.is_path_open;
            let label = if is_open { "Show less" } else { "Show all of it" };
            link("docs-path-more".into(), label, palette)
              .aria_expanded(is_open)
              .on_click(cx.listener(|this, _, _, cx| {
                this.docs_folder.is_path_open = !this.docs_folder.is_path_open;
                cx.notify();
              }))
              .test_support()
          }))
          .when(is_outside, |words| {
            words.child(
              div()
                .border_2()
                .border_color(palette.line)
                .border_dashed()
                .px(px(10.0))
                .py(px(2.0))
                .text_color(palette.strong)
                .text_size(palette.text_size(18.0))
                .child("Set outside Mako, by MAKO_DOCS"),
            )
          }),
      )
      .child(self.docs_buttons(folder.is_some(), is_outside, cx));
    panel(palette)
      .child(panel_header(palette).border_b_0().child(heading("Docs", 13.0, palette)))
      .child(row)
      .when(!state.has_window && !is_outside, |group| {
        group.child(part().child(self.docs_path_field(cx)))
      })
      .when(state.is_waiting, |group| {
        group.child(
          part()
            .id("docs-waiting")
            .aria_label(WAITING)
            .role(Role::Status)
            .text_color(palette.strong)
            .child(WAITING)
            .test_support(),
        )
      })
      .children(
        state
          .ask
          .as_ref()
          .map(|ask| self.docs_ask(ask, folder.as_deref().unwrap_or_default(), cx)),
      )
      .children(
        self
          .docs_problems(cx)
          .into_iter()
          .map(|problem| problem.mb(px(16.0)).mx(px(20.0)).test_support()),
      )
      .child(
        part()
          .line_height(relative(1.4))
          .text_color(palette.muted)
          .text_size(palette.text_size(18.0))
          .child(WARNING),
      )
  }

  /// Whether something is wrong with the docs folder. Good news of it is no reason to look.
  pub(super) fn docs_need_look(&self) -> bool {
    let folder = self.settings.docs().as_ref();
    folder.is_some_and(|folder| {
      problems(&self.docs_folder.now, folder, true)
        .iter()
        .any(|notice| !notice.is_done)
    })
  }

  /// What is wrong with the docs, for Options and for the docs of a host. Each problem is one box, however many hosts
  /// have it.
  pub(super) fn docs_problems(&self, cx: &Context<Self>) -> Vec<Stateful<Div>> {
    let palette = &self.palette;
    let folder = self.settings.docs().as_ref();
    let Some(folder) = folder else {
      return Vec::new();
    };
    let notices = problems(&self.docs_folder.now, folder, self.screen == Screen::Options)
      .into_iter()
      .enumerate();
    let is_open = self.docs_folder.is_hosts_open;
    notices
      .map(|(index, notice)| {
        let label = if is_open { "Hide the hosts" } else { "Show the hosts" };
        div()
          .id(SharedString::from(format!("docs-problem-{index}")))
          .aria_label(format!("{}. {}", notice.title, notice.body))
          .border_2()
          .border_color(palette.warn)
          .flex()
          .flex_col()
          .gap(px(6.0))
          .items_start()
          .line_height(relative(1.4))
          .px(px(16.0))
          .py(px(12.0))
          .role(Role::Alert)
          .child(div().max_w_full().text_color(palette.warn).child(notice.title))
          .child(div().max_w_full().child(notice.body))
          .when(notice.hosts.len() > 1, |notice_box| {
            notice_box
              .child(
                link(format!("docs-hosts-{index}"), label, palette)
                  .aria_expanded(is_open)
                  .on_click(cx.listener(|this, _, _, cx| {
                    this.docs_folder.is_hosts_open = !this.docs_folder.is_hosts_open;
                    cx.notify();
                  }))
                  .test_support(),
              )
              .when(is_open, |notice_box| {
                let hosts = notice.hosts.join(", ");
                notice_box.child(div().max_w_full().text_color(palette.muted).child(hosts))
              })
          })
          .when(notice.is_done, |notice_box| {
            notice_box.child(
              button("docs-returned", "Dismiss", palette)
                .on_click(cx.listener(|this, _, _, cx| {
                  this.monitor.forget_docs_return();
                  this.follow_docs();
                  cx.notify();
                }))
                .child("Dismiss")
                .test_support(),
            )
          })
      })
      .collect()
  }

  /// The docs in the folder that Mako did not put there, one box for each thing that led to them.
  pub(super) fn docs_questions(&self, cx: &Context<Self>) -> Vec<impl IntoElement + use<>> {
    let mut groups: BTreeMap<(Lead, Option<&String>), Vec<&String>> = BTreeMap::new();
    for (name, docs) in &self.docs_folder.now.hosts {
      if let Some(question) = &docs.question {
        let alone = self.docs_folder.split.contains(name).then_some(name);
        groups.entry((question.lead, alone)).or_default().push(name);
      }
    }
    let groups = groups.into_iter();
    groups
      .map(|((lead, _), names)| self.docs_question(lead, names.into_iter().cloned().collect(), cx))
      .collect()
  }

  /// Takes over how the docs folder does. It returns whether that changed anything.
  pub(crate) fn follow_docs(&mut self) -> bool {
    let now = self.monitor.docs();
    if now == self.docs_folder.now {
      return false;
    }
    let is_asked = |name: &String| now.hosts.get(name).is_some_and(|docs| docs.question.is_some());
    self.docs_folder.split.retain(is_asked);
    self.docs_folder.now = now;
    true
  }

  pub(crate) fn path_input(&self, input: &Entity<InputState>, label: &'static str) -> Div {
    let palette = &self.palette;
    div()
      .bg(palette.ground)
      .border_2()
      .border_color(palette.line)
      .flex_1()
      .min_w(palette.text_width(280.0))
      .max_w_full()
      .child(
        Input::new(input)
          .appearance(false)
          .aria_label(label)
          .h(crate::widget::scaled(40.0))
          .min_h(px(40.0))
          .text_size(palette.text_size(19.0)),
      )
  }

  /// Opens the folder window of the system.
  pub(crate) fn pick_folder(&mut self, cx: &mut Context<Self>) {
    if self.docs_folder.is_waiting || Monitor::has_docs_from_outside() {
      return;
    }
    self.docs_folder.ask = None;
    self.docs_folder.is_waiting = true;
    cx.notify();
    // A test must not open a window on the desktop of whoever runs it.
    if cfg!(test) {
      return;
    }
    let picking = cx.prompt_for_paths(PathPromptOptions {
      directories: true,
      files: false,
      multiple: false,
      prompt: Some("Use this folder".into()),
    });
    cx.spawn(async move |this, cx| {
      let pick = Pick::from_answer(
        picking
          .await
          .ok()
          .map(|answer| answer.map(|folders| folders.and_then(|folders| folders.into_iter().next()))),
      );
      let _ = this.update(cx, |this, cx| this.take_pick(pick, cx));
    })
    .detach();
  }

  /// Takes what the user picked. A first folder counts at once, and another one only after a question.
  pub(crate) fn take_pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
    self.docs_folder.is_waiting = false;
    match pick {
      Pick::Cancelled => {}
      Pick::Folder(folder) => self.look_into(folder, false, cx),
      Pick::NoWindow => self.docs_folder.has_window = false,
    }
    cx.notify();
  }

  fn answer_docs(&mut self, hosts: Vec<String>, answer: Answer, cx: &mut Context<Self>) {
    // The box goes away at once. When the answer cannot be saved, the monitor still has the question.
    for host in &hosts {
      if let Some(docs) = self.docs_folder.now.hosts.get_mut(host) {
        docs.question = None;
      }
    }
    if let Err(error) = self.monitor.answer_docs(&hosts, answer) {
      self.error = Some(format!("The answer was not saved: {error}").into());
    }
    cx.notify();
  }

  fn docs_ask(&self, ask: &Ask, now: &str, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let (title, body, note, yes) = match ask {
      Ask::Change {
        folder,
        holds,
      } => {
        let holds = match holds {
          Holds::Docs(hosts) => {
            format!("This folder holds docs from Mako for {hosts} of your hosts. Mako uses them.")
          }
          Holds::Lab(0) => "This folder holds a log of the whole lab from Mako, and no docs of a host. Mako uses the log and adds a folder for each host.".into(),
          Holds::Lab(hosts) => format!("This folder holds docs from Mako for {hosts} of your hosts, and a log of the whole lab. Mako uses them."),
          Holds::Nothing => "This folder is empty, so every host starts with no notes there.".into(),
          Holds::Other => "This folder holds other files. Mako adds a folder for each host beside them and touches \
                           nothing else."
            .into(),
        };
        (
          format!("Use {}?", folder.display()),
          format!("Mako moves nothing. It uses what the new folder holds and leaves {now} as it is. {holds}"),
          "Changes that agents keep come back by themselves.",
          "Use this folder",
        )
      }
      Ask::Stop => (
        format!("Stop using {now}?"),
        "The files stay where they are. Until you pick a folder again, Mako shows no notes and no log of a host, and Changes shows only what connected agents keep.".into(),
        "Facts, software, containers and ports still show.",
        "Stop using it",
      ),
    };
    div()
      .id("docs-ask")
      .aria_label(format!("{title} {body} {note}"))
      .border_2()
      .border_color(palette.accent)
      .flex()
      .flex_col()
      .gap(px(8.0))
      .line_height(relative(1.4))
      .mb(px(16.0))
      .mx(px(20.0))
      .px(px(16.0))
      .py(px(14.0))
      .role(Role::AlertDialog)
      .child(div().text_color(palette.strong).child(title))
      .child(body)
      .child(div().text_color(palette.muted).child(note))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(8.0))
          .child(
            button("docs-ask-yes", yes, palette)
              .border_color(palette.accent)
              .on_click(cx.listener(|this, _, _, cx| match this.docs_folder.ask.take() {
                Some(Ask::Change {
                  folder, ..
                }) => this.set_folder(Some(folder), cx),
                Some(Ask::Stop) => this.set_folder(None, cx),
                None => {}
              }))
              .child(yes)
              .test_support(),
          )
          .child(
            button("docs-ask-no", "Cancel", palette)
              .on_click(cx.listener(|this, _, _, cx| {
                this.docs_folder.ask = None;
                cx.notify();
              }))
              .child("Cancel")
              .test_support(),
          ),
      )
      .test_support()
  }

  fn docs_buttons(&self, has_folder: bool, is_outside: bool, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let is_off = self.docs_folder.is_waiting;
    let choice = |id: &'static str, label: &'static str, act: fn(&mut Self, &mut Context<Self>)| {
      button(id, label, palette)
        .when(is_off, |button| palette.disabled(button.cursor_default(), 0.4))
        .when(!is_off, |button| {
          button.on_click(cx.listener(move |this, _, _, cx| act(this, cx)))
        })
        .child(label)
    };
    div()
      .flex()
      .flex_wrap()
      .gap(px(8.0))
      .when(has_folder, |buttons| {
        buttons.child(
          button("docs-open", "Open folder", palette)
            .on_click(cx.listener(|this, _, _, cx| {
              if let Some(folder) = this.settings.docs() {
                cx.open_with_system(folder);
              }
            }))
            .child("Open folder")
            .test_support(),
        )
      })
      .when(!is_outside && !has_folder, |buttons| {
        buttons.child(
          choice("docs-pick", "Pick a folder…", Self::pick_folder)
            .border_color(palette.accent)
            .test_support()
            .a11y_disabled(is_off),
        )
      })
      .when(!is_outside && has_folder, |buttons| {
        let stop = |this: &mut Self, cx: &mut Context<Self>| {
          this.docs_folder.ask = Some(Ask::Stop);
          cx.notify();
        };
        buttons
          .child(
            choice("docs-change", "Change…", Self::pick_folder)
              .test_support()
              .a11y_disabled(is_off),
          )
          .child(
            choice("docs-stop", "Stop using it", stop)
              .test_support()
              .a11y_disabled(is_off),
          )
      })
  }

  /// The path of the folder. A long one is cut at its front, so that its end shows.
  fn docs_path(&self, folder: &str) -> impl IntoElement + use<> {
    let shown = if is_cut(folder) && !self.docs_folder.is_path_open {
      let skipped = folder.chars().count() - PATH_END;
      format!("…{}", folder.chars().skip(skipped).collect::<String>())
    } else {
      folder.to_owned()
    };
    let whole = SharedString::from(folder.to_owned());
    div()
      .id("docs-path")
      .aria_label(whole.clone())
      .max_w_full()
      .role(Role::Label)
      .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
      .child(shown)
      .test_support()
  }

  /// The field for a desktop that has no folder window.
  fn docs_path_field(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let label = "This desktop offers no folder window. Type the path of the folder";
    div()
      .flex()
      .flex_col()
      .gap(px(6.0))
      .child(div().text_color(palette.muted).child(label))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(8.0))
          .child(self.path_input(&self.docs_folder.typed, label))
          .child(
            button("docs-use-path", "Use this path", palette)
              .on_click(cx.listener(|this, _, _, cx| this.use_typed_folder(cx)))
              .child("Use this path")
              .test_support(),
          ),
      )
      .children(self.docs_folder.typed_error.clone().map(|error| {
        div()
          .id("docs-path-error")
          .aria_label(error.clone())
          .role(Role::Alert)
          .text_color(palette.warn)
          .child(error)
          .test_support()
      }))
  }

  fn docs_question(&self, lead: Lead, names: Vec<String>, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let (first, count) = (names[0].clone(), names.len());
    let is_many = count > 1;
    let who = if is_many {
      format!("{count} of your hosts ({})", names.join(", "))
    } else {
      first.clone()
    };
    let title = if is_many {
      format!("Docs for {count} of your hosts are in the folder already")
    } else {
      format!("Docs named {first} are in the folder already")
    };
    let lead = match lead {
      Lead::Added => format!("You added {who}."),
      Lead::Local => format!("This computer is named {who}."),
      Lead::Picked => format!("The folder you picked holds docs for {who}."),
      Lead::Renamed => format!("You renamed a host to {who}."),
    };
    let body = format!(
      "{lead} This Mako did not put those docs there. They may belong to a host that was removed, or to another \
       computer with the same name in a Mako that shares the folder."
    );
    let note = if is_many {
      "Apart means that Mako keeps new docs beside them, such as \"pi (2)\".".to_owned()
    } else {
      format!("Apart means that Mako keeps new docs beside them, as \"{first} (2)\".")
    };
    let answers = [
      (
        "use",
        if is_many { "Use them all" } else { "Use these docs" },
        Answer::Use,
      ),
      (
        "apart",
        if is_many {
          "Keep all apart"
        } else {
          "Keep new ones apart"
        },
        Answer::KeepApart,
      ),
    ];
    let answers = answers.map(|(id, label, answer)| {
      let names = names.clone();
      button(
        SharedString::from(format!("docs-{id}-{first}")),
        format!("{label}: {who}"),
        palette,
      )
      .on_click(cx.listener(move |this, _, _, cx| this.answer_docs(names.clone(), answer, cx)))
      .child(label)
      .test_support()
    });
    panel(palette)
      .id(SharedString::from(format!("docs-question-{first}")))
      .aria_label(format!("{title}. {body} {note}"))
      .border_color(palette.accent)
      .gap(px(8.0))
      .line_height(relative(1.4))
      .px(px(20.0))
      .py(px(14.0))
      .role(Role::Group)
      .child(div().text_color(palette.strong).child(title))
      .child(body)
      .child(div().text_color(palette.muted).child(note))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(8.0))
          .children(answers)
          .when(is_many, |buttons| {
            buttons.child(
              button("docs-split", "Decide one by one", palette)
                .on_click(cx.listener(move |this, _, _, cx| {
                  this.docs_folder.split.extend(names.iter().cloned());
                  cx.notify();
                }))
                .child("Decide one by one")
                .test_support(),
            )
          }),
      )
      .test_support()
  }

  /// Looks what a folder holds, away from the screen, since a share can be slow. Then Mako uses it, or asks first.
  fn look_into(&mut self, folder: PathBuf, is_typed: bool, cx: &mut Context<Self>) {
    let monitor = self.monitor.clone();
    let path = folder.clone();
    let looking = cx.background_executor().spawn(async move { monitor.docs_in(&path) });
    cx.spawn(async move |this, cx| {
      let holds = looking.await;
      let _ = this.update(cx, |this, cx| {
        match holds {
          Ok(_) if this.settings.docs().is_none() => this.set_folder(Some(folder), cx),
          Ok(_) if this.settings.docs().as_ref() == Some(&folder) => {}
          Ok(holds) => {
            this.docs_folder.ask = Some(Ask::Change {
              folder,
              holds,
            });
          }
          Err(unfit) if is_typed => this.docs_folder.typed_error = Some(unfit.to_string().into()),
          Err(unfit) => this.error = Some(format!("Mako cannot use {}. {unfit}", folder.display()).into()),
        }
        cx.notify();
      });
    })
    .detach();
  }

  fn set_folder(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
    match self.monitor.update_settings(|settings| settings.with_docs(folder)) {
      Ok(settings) => self.settings = settings,
      Err(error) => self.error = Some(format!("The settings were not saved: {error}").into()),
    }
    self.docs_folder.is_path_open = false;
    self.docs_folder.is_hosts_open = false;
    // What was wrong with the old folder says nothing about this one.
    self.docs_folder.now = Docs::default();
    self.docs.forget();
    self.follow_notes(cx);
    self.follow_log(cx);
    cx.notify();
  }

  fn use_typed_folder(&mut self, cx: &mut Context<Self>) {
    let Some(folder) = typed_path(&self.docs_folder.typed.read(cx).value()) else {
      self.docs_folder.typed_error = Some("Type a path first.".into());
      cx.notify();
      return;
    };
    self.look_into(folder, true, cx);
  }
}

/// How the system answered when Mako asked for a folder.
pub enum Pick {
  Cancelled,
  Folder(PathBuf),
  /// This desktop has no window to pick a folder in.
  NoWindow,
}

impl Pick {
  pub(crate) fn from_answer<E: std::fmt::Display>(answer: Option<Result<Option<PathBuf>, E>>) -> Self {
    match answer {
      Some(Ok(Some(path))) => Self::Folder(path),
      Some(Ok(None)) | None => Self::Cancelled,
      Some(Err(error)) => {
        log::warn!("this desktop gives no file window: {error}");
        Self::NoWindow
      }
    }
  }
}

/// One box about the docs folder.
#[derive(Debug, Default, Eq, PartialEq)]
struct ProblemNotice {
  body: String,
  /// The hosts that it covers, when those are not all of them.
  hosts: Vec<String>,
  /// Whether it tells what happened and not what is wrong, so that the user puts it away.
  is_done: bool,
  title: String,
}

pub(crate) fn typed_path(text: &str) -> Option<PathBuf> {
  let typed = text.trim();
  if typed.is_empty() {
    return None;
  }
  Some(match typed.strip_prefix('~') {
    Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => dir_spec::home().map_or_else(
      || PathBuf::from(typed),
      |home| home.join(rest.trim_start_matches(['/', '\\'])),
    ),
    _ => PathBuf::from(typed),
  })
}

/// A few names in a sentence.
fn all(names: &[String]) -> String {
  match names {
    [] => String::new(),
    [name] => name.clone(),
    [names @ .., last] => format!("{} and {last}", names.join(", ")),
  }
}

fn is_cut(path: &str) -> bool {
  path.chars().count() > PATH_END + 2
}

fn lab_problem(problem: &Problem) -> ProblemNotice {
  let (title, body) = match problem {
    Problem::Broken(_) => (
      "Mako cannot read lab-log.md any more",
      "It holds your entries for the whole lab, and somebody changed it by hand. Mako leaves it alone. Mend \
       it in another program. If you rename it, Mako starts a new one, and the old entries stay in the file \
       you renamed. The docs of your hosts are not touched."
        .into(),
    ),
    Problem::Newer => (
      "lab-log.md was written by a newer Mako",
      "This Mako leaves it alone and shows no entries for the whole lab. The docs of your hosts are not \
       touched. Update Mako to use it again."
        .into(),
    ),
    Problem::ReadOnly => (
      "Mako may read lab-log.md but not write to it",
      "Its entries show on Changes, and you cannot write new ones there. The docs of your hosts are not \
       touched."
        .into(),
    ),
    Problem::InTheWay(_) => (
      "A folder named lab-log.md is in the way",
      "Mako keeps your entries for the whole lab in a file of that name. It leaves the folder alone and \
       cannot write such entries. Rename the folder, and Mako makes the file. The docs of your hosts are \
       not touched."
        .into(),
    ),
    _ => (
      "Mako cannot use lab-log.md",
      format!(
        "{} The docs of your hosts are not touched.",
        format::sentence(&problem.to_string())
      ),
    ),
  };
  ProblemNotice {
    body,
    title: title.into(),
    ..ProblemNotice::default()
  }
}

/// What is wrong with the docs, each problem once.
fn problems(docs: &Docs, folder: &Path, options: bool) -> Vec<ProblemNotice> {
  if let Some(problem) = &docs.problem {
    return vec![words(problem, folder, &[])];
  }
  let mut notices: Vec<ProblemNotice> = docs.returned.iter().map(returned).collect();
  let mut found: Vec<(&Problem, Vec<String>)> = Vec::new();
  for (name, docs) in &docs.hosts {
    // A folder that goes away in the middle is gone for all of them a moment later.
    let problem = docs
      .problem
      .as_ref()
      .filter(|problem| !matches!(problem, Problem::Gone | Problem::Unanswered));
    let Some(problem) = problem else {
      continue;
    };
    match found.iter_mut().find(|(known, _)| *known == problem) {
      Some((_, hosts)) => hosts.push(name.clone()),
      None => found.push((problem, vec![name.clone()])),
    }
  }
  notices.extend(found.into_iter().map(|(problem, hosts)| words(problem, folder, &hosts)));
  if options && let Some(problem) = &docs.lab.problem {
    notices.push(lab_problem(problem));
  }
  let mut copies = if options { docs.lab.copies.clone() } else { Vec::new() };
  copies.extend(docs.hosts.iter().flat_map(|(name, docs)| {
    let folder = docs.folder.as_deref().and_then(Path::file_name);
    let folder = folder.map_or_else(|| name.clone(), |folder| folder.to_string_lossy().into_owned());
    docs.copies.iter().map(move |copy| format!("{folder}/{copy}"))
  }));
  if let [first, rest @ ..] = copies.as_slice() {
    let left = "Mako joins nothing and deletes nothing.";
    notices.push(if rest.is_empty() {
      ProblemNotice {
        body: format!("{first}. A sync tool may have left it. {left} Look at it yourself."),
        title: if options && !docs.lab.copies.is_empty() {
          "A second copy of lab-log.md is in the docs folder"
        } else {
          "A second copy of a file is in the docs folder"
        }
        .into(),
        ..ProblemNotice::default()
      }
    } else {
      ProblemNotice {
        body: format!(
          "{}. A sync tool may have left them. {left} Look at them yourself.",
          copies.join(", ")
        ),
        title: if options && !docs.lab.copies.is_empty() {
          format!("Second copies of {} files are in the docs folder", copies.len())
        } else {
          format!("{} second copies of files are in the docs folder", copies.len())
        },
        ..ProblemNotice::default()
      }
    });
  }
  notices
}

fn returned(returned: &Returned) -> ProblemNotice {
  let was = |names: &[String]| if names.len() == 1 { "was" } else { "were" };
  let (renamed, removed) = (&returned.renamed, &returned.removed);
  let mut happened = Vec::new();
  let mut done = Vec::new();
  if !renamed.is_empty() {
    happened.push(format!("{} {} renamed", all(renamed), was(renamed)));
    done.push(format!("renamed the docs of {}", all(renamed)));
  }
  if !removed.is_empty() {
    happened.push(format!("{} {} removed", all(removed), was(removed)));
    done.push(format!("left the docs of {} where they are", all(removed)));
  }
  ProblemNotice {
    body: format!(
      "While it was gone, {}. Mako has now {}.",
      happened.join(" and "),
      done.join(" and ")
    ),
    is_done: true,
    title: "The docs folder is back".into(),
    ..ProblemNotice::default()
  }
}

/// The words about one problem of these hosts, or of the whole folder.
fn words(problem: &Problem, folder: &Path, hosts: &[String]) -> ProblemNotice {
  let of = |file: &str| match hosts {
    [host] => format!("{host}/{file}"),
    hosts => format!("{file} for {} hosts", hosts.len()),
  };
  let is_many = hosts.len() > 1;
  let (title, body) = match problem {
    Problem::Broken(file) => (
      if is_many {
        format!("Mako cannot read {}", of(file))
      } else {
        format!("Mako cannot read {} any more", of(file))
      },
      if is_many {
        "The files were changed by hand. Mako leaves them alone. Rename or delete them, and Mako writes new ones."
      } else {
        "The file was changed by hand. Mako leaves it alone. Rename or delete it, and Mako writes a new one."
      }
      .to_owned(),
    ),
    Problem::Busy(file) => (
      format!("{} changes each time that Mako tries", of(file)),
      "Another program writes to it again and again. Mako changed nothing in it and tries again by itself.".into(),
    ),
    Problem::Full => (
      "The disk with the docs folder is full".into(),
      "Mako cannot save. What it has to write waits until there is room.".into(),
    ),
    Problem::Gone | Problem::Unanswered => (
      format!("Mako cannot find the docs folder: {}", folder.display()),
      "A drive may be unplugged or a share not mounted. Mako makes no new folder in its place. Notes and the log come \
       back when the folder does."
        .into(),
    ),
    Problem::InTheWay(file) => (
      format!("A folder named {file} is in the way"),
      "Mako needs that name for a file. It leaves the folder alone. Rename the folder, and Mako makes the file.".into(),
    ),
    Problem::Newer => (
      "These docs were written by a newer Mako".into(),
      "This Mako shows them and writes nothing, so that it breaks nothing. Update Mako to write again.".into(),
    ),
    Problem::Other(reason) => (
      "Mako cannot use the docs folder".into(),
      format!("{} Mako tries again by itself.", format::sentence(reason)),
    ),
    Problem::ReadOnly => (
      "Mako may read the docs folder but not write to it".into(),
      "Notes and the log show. What Mako has to write waits until it may.".into(),
    ),
    Problem::TooLarge(file) => (
      format!("{} is too large", of(file)),
      "Mako leaves it alone. Rename or delete it, and Mako writes a new one.".into(),
    ),
  };
  ProblemNotice {
    body,
    hosts: hosts.to_vec(),
    is_done: false,
    title,
  }
}
