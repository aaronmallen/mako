use std::io::ErrorKind;

use gpui_kit::{Anchor, FocusHandle, InteractiveElement, Role, ScrollHandle, Stateful, base::A11yDisabledExt};
use mako_config::{File, ListedTheme, OwnTheme, ThemeError, check_name};

use super::*;
use crate::{
  palette::{Palette, hex},
  scroll,
  ui::{
    self, Kind, button_of,
    field::{named, picker, text_input},
    menu::{self, Row, menu},
  },
};

enum Action {
  Copy { label: String, text: Vec<u8> },
  Remove { name: String, source: Vec<u8> },
}

pub(crate) struct Choices {
  action: Option<(bool, Action)>,
  busy: bool,
  copy: [FocusHandle; 2],
  error: Option<(bool, String)>,
  files: Option<Result<Vec<ListedTheme>, ErrorKind>>,
  pub(super) filter: Entity<InputState>,
  folder_error: Option<String>,
  loading: bool,
  pub(super) name: Entity<InputState>,
  pub(crate) open: Option<bool>,
  previews: Vec<Result<[Palette; 2], ThemeError>>,
  scroll: ScrollHandle,
  select: [FocusHandle; 2],
}

impl Choices {
  pub(super) fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Narrow by name"));
    cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change) {
        this.options.themes.scroll.set_offset(Default::default());
        cx.notify();
      }
    })
    .detach();
    let name = cx.new(|cx| InputState::new(window, cx));
    cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change) {
        this.options.themes.error = None;
        cx.notify();
      }
    })
    .detach();
    Self {
      action: None,
      busy: false,
      copy: std::array::from_fn(|_| cx.focus_handle().tab_index(0).tab_stop(true)),
      error: None,
      files: None,
      filter,
      folder_error: None,
      loading: false,
      name,
      open: None,
      previews: Vec::new(),
      scroll: ScrollHandle::new(),
      select: std::array::from_fn(|_| cx.focus_handle().tab_index(0).tab_stop(true)),
    }
  }

  pub(crate) fn cancel(&mut self, window: &mut Window, cx: &mut Context<Mako>) -> bool {
    if !self.busy
      && let Some((dark, action)) = self.action.take()
    {
      let handles = if matches!(action, Action::Copy { .. }) {
        &self.copy
      } else {
        &self.select
      };
      window.focus(&handles[usize::from(dark)], cx);
      self.error = None;
      cx.notify();
      return true;
    }
    false
  }

  pub(crate) fn leave(&mut self) {
    self.action = None;
    self.error = None;
    self.open = None;
  }

  fn entries(&self) -> &[ListedTheme] {
    match &self.files {
      Some(Ok(files)) => files,
      _ => &[],
    }
  }
}

impl Mako {
  pub(crate) fn list_themes(&mut self, cx: &mut Context<Self>) {
    if self.options.themes.loading {
      return;
    }
    self.options.themes.loading = true;
    let files = self.monitor.themes();
    let list = cx.background_executor().spawn(async move {
      let answer = files.list().map_err(|error| error.kind());
      let previews = answer
        .iter()
        .flatten()
        .map(|file| {
          file
            .theme
            .as_ref()
            .map(|theme| [false, true].map(|dark| Palette::from_theme(theme, dark)))
            .map_err(|error| *error)
        })
        .collect();
      (Some(answer), previews)
    });
    cx.spawn(async move |this, cx| {
      let (answer, previews) = list.await;
      let _ = this.update(cx, |this, cx| {
        let choices = &mut this.options.themes;
        choices.loading = false;
        if choices.files != answer {
          choices.files = answer;
          choices.previews = previews;
          cx.notify();
        }
      });
    })
    .detach();
  }

  pub(super) fn theme_option(&self, dark: bool, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let choices = &self.options.themes;
    let (mode, key, hint) = if dark {
      let files = self.monitor.themes();
      let folder = files.folder();
      let path = std::env::home_dir()
        .and_then(|home| folder.strip_prefix(home).ok())
        .map_or_else(|| folder.to_owned(), |rest| std::path::Path::new("~").join(rest));
      (
        "dark",
        "theme_dark",
        format!(
          "Used in dark mode. Files in {}, in the format of btop",
          display(&path.to_string_lossy())
        ),
      )
    } else {
      ("light", "theme_light", "Used in light mode".into())
    };
    let label = format!("Theme for {mode}");
    let outside = File::is_set_outside(key);
    let name = self.settings.theme(dark);
    let shown = display(name);
    let open = choices.open == Some(dark);
    let preview = self.themes.palette(dark);
    let warning = self.themes.issue(dark).map(|issue| {
      let own = if dark { "Mako Dark" } else { "Mako Light" };
      let until = match issue {
        None => "it is there",
        Some(ThemeError::Gone) => "it is back",
        Some(ThemeError::TooLarge) => "it is smaller",
        _ => "it can",
      };
      let reason = issue.map_or_else(|| "is still being read".to_string(), |error| error.to_string());
      format!("The theme “{shown}” {reason}. Mako shows {own} until {until}.")
    });
    let select_label = format!("{label}: {shown}");
    let picked = div()
      .flex()
      .gap(ui::gap::WORD)
      .items_center()
      .min_w(px(0.0))
      .child(div().min_w(px(0.0)).child(shown))
      .child(swatches(&preview, palette));
    let select = picker(SharedString::from(key), select_label, picked, open && !outside, palette)
      .when(!outside, |button| {
        button.on_click(cx.listener(move |this, _, window, cx| {
          this.options.font.open = false;
          this.options.orb.open = false;
          let choices = &mut this.options.themes;
          choices.leave();
          choices.open = (!open).then_some(dark);
          let search = !open && choices.entries().len() + 2 >= 9;
          choices.filter.update(cx, |input, cx| {
            input.set_value("", window, cx);
            if search {
              input.focus(window, cx);
            }
          });
          choices.scroll.set_offset(Default::default());
          if !search {
            window.focus(&choices.select[usize::from(dark)], cx);
          }
          cx.notify();
        }))
      })
      .test_support()
      .track_focus(&choices.select[usize::from(dark)])
      .when(outside, |button| ui::off(button, palette))
      .a11y_disabled(outside);
    let list = (open && !outside).then(|| self.theme_list(dark, cx));
    let close = cx.listener(|this, (), _, cx| {
      this.options.themes.open = None;
      cx.notify();
    });
    let select = menu(
      SharedString::from(format!("{key}-menu")),
      select,
      &choices.select[usize::from(dark)],
      Anchor::BottomRight,
      list,
      close,
    );
    let row = self.option_row(label, hint, palette.muted).child(select);
    let mut body = div().flex().flex_col().child(row);
    let mut actions = div()
      .flex()
      .flex_wrap()
      .justify_end()
      .gap(px(8.0))
      .px(px(20.0))
      .pb(px(12.0));
    if outside {
      actions = actions.child(self.outside_tag(key));
    }
    let action = choices
      .action
      .as_ref()
      .filter(|(mode, _)| *mode == dark)
      .map(|(_, action)| action);
    let mut notice = choices
      .error
      .as_ref()
      .filter(|(mode, _)| *mode == dark)
      .map(|(_, error)| error.clone());
    if let Some(Action::Copy {
      label, ..
    }) = action
    {
      let name = choices.name.read(cx).value();
      let invalid = check_name(&name, choices.entries().iter().map(|file| file.name.as_str())).err();
      let label = format!("Name of the copy of {label}");
      body = body.child(
        named(label.clone(), palette)
          .pb(px(8.0))
          .px(px(20.0))
          .child(text_input(&choices.name, label, choices.busy, palette).wrong(invalid.is_some())),
      );
      let blocked = choices.busy || invalid.is_some();
      if let Some(reason) = invalid {
        notice = Some(reason.to_string());
      }
      if choices.busy {
        notice = Some("Making the copy…".into());
      }
      actions = actions
        .child(
          button("make-copy", "Copy and edit", palette)
            .when(!blocked, |button| {
              button.on_click(cx.listener(|this, _, window, cx| this.write_theme(window, cx)))
            })
            .child("Copy and edit")
            .test_support()
            .when(blocked, |button| ui::off(button, palette))
            .a11y_disabled(blocked),
        )
        .child(
          button("cancel-copy", "Cancel", palette)
            .on_click(cx.listener(|this, _, window, cx| {
              this.options.themes.cancel(window, cx);
            }))
            .child("Cancel")
            .test_support()
            .when(choices.busy, |button| ui::off(button, palette))
            .a11y_disabled(choices.busy),
        );
    } else if warning.is_none() || action.is_some() {
      let shown = display(name);
      let copy_id = SharedString::from(format!("{key}-copy"));
      actions = actions.child(
        button(copy_id, format!("Copy {shown}"), palette)
          .track_focus(&choices.copy[usize::from(dark)])
          .on_click(cx.listener(move |this, _, window, cx| this.copy_theme(dark, window, cx)))
          .child("Copy")
          .test_support()
          .when(choices.busy, |button| ui::off(button, palette))
          .a11y_disabled(choices.busy),
      );
      let asking = matches!(action, Some(Action::Remove { .. }));
      if asking
        || choices
          .entries()
          .iter()
          .any(|file| file.name == name && file.theme.is_ok())
      {
        let label = if asking { "Confirm: remove it" } else { "Remove" };
        if !asking {
          actions = actions.child(
            button(
              SharedString::from(format!("{key}-edit")),
              format!("Edit {shown}"),
              palette,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
              let name = this.settings.theme(dark);
              if let Some(file) = this
                .options
                .themes
                .entries()
                .iter()
                .find(|file| file.name == name && file.theme.is_ok())
              {
                this.edit_theme(file.name.clone(), display(name), file.source.clone(), dark, window, cx);
              }
            }))
            .child("Edit")
            .test_support(),
          );
        }
        if asking && notice.is_none() {
          let next = if self.settings.theme(!dark) == name {
            "its own themes for dark and for light."
          } else if dark {
            "Mako Dark in its place."
          } else {
            "Mako Light in its place."
          };
          notice = Some(format!("This deletes the file “{shown}.theme”. Mako takes {next}"));
        }
        actions = actions.child(
          button_of(
            if asking { Kind::Sure } else { Kind::Plain },
            SharedString::from(format!("{key}-remove")),
            format!("{label} {shown}"),
            palette,
          )
          .when(asking, |button| {
            button.on_mouse_down_out(cx.listener(|this, _, _, cx| {
              if !this.options.themes.busy {
                this.options.themes.leave();
                cx.notify();
              }
            }))
          })
          .on_click(cx.listener(move |this, _, window, cx| this.remove_theme(dark, window, cx)))
          .child(label)
          .test_support()
          .when(choices.busy, |button| ui::off(button, palette))
          .a11y_disabled(choices.busy),
        );
      }
    }
    if dark && !matches!(action, Some(Action::Copy { .. })) {
      actions = actions.child(
        button("themes-open", "Open folder", palette)
          .on_click(cx.listener(|this, _, _, cx| this.open_theme_folder(cx)))
          .child("Open folder")
          .test_support(),
      );
    }
    let folder = dark.then(|| choices.folder_error.clone()).flatten();
    let warnings = notice
      .or(warning)
      .map(|text| (format!("{key}-warning"), text))
      .into_iter()
      .chain(folder.map(|text| ("themes-error".to_string(), text)));
    body.child(actions).children(warnings.map(|(id, text)| {
      div()
        .id(SharedString::from(id))
        .aria_label(text.clone())
        .px(px(20.0))
        .pb(px(12.0))
        .text_color(palette.warn)
        .child(text)
        .test_support()
    }))
  }

  fn copy_theme(&mut self, dark: bool, window: &mut Window, cx: &mut Context<Self>) {
    let choices = &mut self.options.themes;
    if choices.busy {
      return;
    }
    let label = display(self.settings.theme(dark));
    let proposed = format!("my {}", label.to_lowercase().trim_start_matches("my "));
    let colors = self
      .themes
      .palette(dark)
      .colors()
      .into_iter()
      .map(|(name, color)| (name, hex(color)))
      .collect();
    let text = mako_config::new_theme(&colors).into_bytes();
    choices.leave();
    choices.action = Some((
      dark,
      Action::Copy {
        label,
        text,
      },
    ));
    choices.name.update(cx, |input, cx| {
      input.set_value(proposed, window, cx);
      input.focus(window, cx);
    });
    cx.notify();
  }

  fn open_theme_folder(&mut self, cx: &mut Context<Self>) {
    let folder = self.monitor.themes().folder().to_owned();
    let create = cx
      .background_executor()
      .spawn(async move { std::fs::create_dir_all(&folder).map(|()| folder) });
    cx.spawn(async move |this, cx| {
      let result = create.await;
      let _ = this.update(cx, |this, cx| {
        this.options.themes.folder_error = match result {
          Ok(folder) => {
            #[cfg(not(test))]
            cx.open_with_system(&folder);
            #[cfg(test)]
            assert!(folder.is_dir());
            None
          }
          Err(error) => Some(format!("Mako cannot open the folder with the themes: {error}.")),
        };
        cx.notify();
      });
    })
    .detach();
  }

  fn pick_theme(&mut self, dark: bool, name: String, window: &mut Window, cx: &mut Context<Self>) {
    if File::is_set_outside(if dark { "theme_dark" } else { "theme_light" }) {
      return;
    }
    self.options.themes.open = None;
    window.focus(&self.options.themes.select[usize::from(dark)], cx);
    self.change_settings(
      |settings| {
        if dark {
          settings.with_theme_dark(Some(name.clone()))
        } else {
          settings.with_theme_light(Some(name.clone()))
        }
      },
      window,
      cx,
    );
    if let Some(file) = self.options.themes.entries().iter().find(|file| file.name == name)
      && let Ok(theme) = &file.theme
    {
      self.themes.preview(dark, &name, theme.clone());
      self.repaint(window, cx);
    }
  }

  fn remove_theme(&mut self, dark: bool, window: &mut Window, cx: &mut Context<Self>) {
    let choices = &mut self.options.themes;
    if choices.busy {
      return;
    }
    let name = self.settings.theme(dark);
    if let Some((
      mode,
      Action::Remove {
        name: asked, ..
      },
    )) = &choices.action
      && *mode == dark
      && name == asked
    {
      self.write_theme(window, cx);
      return;
    }
    choices.leave();
    if let Some(file) = choices
      .entries()
      .iter()
      .find(|file| file.name == name && file.theme.is_ok())
    {
      choices.action = Some((
        dark,
        Action::Remove {
          name: name.into(),
          source: file.source.clone(),
        },
      ));
    }
    cx.notify();
  }

  fn theme_list(&self, dark: bool, cx: &Context<Self>) -> Stateful<Div> {
    let choices = &self.options.themes;
    let palette = &self.palette;
    let files = choices.entries();
    let search = files.len() + 2 >= 9;
    let query = if search {
      choices.filter.read(cx).value().to_lowercase()
    } else {
      String::new()
    };
    let own = OwnTheme::ALL.map(|own| (own.name(), Ok(Palette::own(own == OwnTheme::Dark)), String::new()));
    let entries = files.iter().zip(&choices.previews).map(|(file, preview)| {
      let colors = preview.map(|both| both[usize::from(dark)]);
      let note = match &file.theme {
        Err(ThemeError::OwnName) => "That name belongs to Mako, so the file is not used. Rename it.".into(),
        Err(error) => format!("Broken: {error}."),
        Ok(theme) => lines(theme.bad_lines()),
      };
      (file.name.as_str(), colors, note)
    });
    let mut list = div().id("theme-list").aria_label("Themes").role(Role::ListBox);
    let mut count = 0;
    for (name, colors, note) in own.into_iter().chain(entries) {
      let shown = if matches!(colors, Err(ThemeError::OwnName)) {
        format!("{name} (file)")
      } else {
        display(name)
      };
      if !shown.to_lowercase().contains(&query) {
        continue;
      }
      count += 1;
      let kind = colors
        .as_ref()
        .map_or("", |colors| if colors.is_dark() { "Dark" } else { "Light" });
      let id = SharedString::from(format!("theme: {name}"));
      let name = name.to_owned();
      let state = Row {
        is_picked: colors.is_ok() && name == self.settings.theme(dark),
        ..Row::default()
      };
      let row = menu::row(id, format!("{shown} {kind} {note}"), state, palette)
        .flex_wrap()
        .child(div().max_w_full().child(shown))
        .when_some(colors.ok(), |row, colors| {
          row
            .child(swatches(&colors, palette))
            .child(kind)
            .on_click(cx.listener(move |this, _, window, cx| {
              this.pick_theme(dark, name.clone(), window, cx);
            }))
        })
        .when(!note.is_empty(), |row| {
          row.child(div().w_full().text_color(palette.warn).child(note))
        })
        .test_support()
        .a11y_disabled(colors.is_err());
      list = list.child(row);
    }
    let status = match &choices.files {
      None => Some("Reading the folder…".to_string()),
      Some(Err(error)) => Some(format!("Mako cannot read the folder with the themes: {error}.")),
      _ if count == 0 => Some("No name matches.".into()),
      _ => None,
    };
    menu::list("theme-box", palette)
      .w(palette.text_width(440.0))
      .when(search, |menu| {
        menu.child(
          div()
            .id("theme-filter")
            .flex_none()
            .child(text_input(&choices.filter, "Narrow by name", false, palette))
            .test_support(),
        )
      })
      .child(scroll::upright(
        "themes-bar",
        list.children(status.map(|status| menu::note(status, palette))),
        &choices.scroll,
      ))
  }

  fn write_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let choices = &mut self.options.themes;
    if choices.busy {
      return;
    }
    let Some((dark, action)) = &choices.action else { return };
    let dark = *dark;
    let files = self.monitor.themes();
    let (name, job) = match action {
      Action::Copy {
        text, ..
      } => {
        let name = choices.name.read(cx).value().to_string();
        let text = text.clone();
        (
          name.clone(),
          cx.background_executor().spawn(async move {
            files
              .create(&name, &text)
              .map(|()| false)
              .map_err(|error| format!("The copy was not made: {error}."))
          }),
        )
      }
      Action::Remove {
        name,
        source,
      } => {
        let (name, source) = (name.clone(), source.clone());
        (
          name.clone(),
          cx.background_executor().spawn(async move {
            match files.remove(&name, &source) {
              Ok(None) => Ok(true),
              Ok(Some(_)) => Err("The file changed. Mako removed nothing.".into()),
              Err(error) => Err(format!("The theme was not removed: {error}.")),
            }
          }),
        )
      }
    };
    choices.busy = true;
    cx.notify();
    cx.spawn_in(window, async move |this, cx| {
      let result = job.await;
      let _ = this.update_in(cx, |this, window, cx| {
        let is_shown = this.options.tabs.chosen() == Page::Look;
        let choices = &mut this.options.themes;
        choices.busy = false;
        let removing = matches!(choices.action, Some((_, Action::Remove { .. })));
        if matches!(result, Ok(false))
          && let Some((
            _,
            Action::Copy {
              text, ..
            },
          )) = choices.action.take()
        {
          this.edit_theme(name.clone(), display(&name), text, dark, window, cx);
          return;
        }
        if (removing || result.is_ok()) && choices.action.take().is_some() && is_shown {
          window.focus(&choices.select[usize::from(dark)], cx);
        }
        match result {
          Ok(true) => this.change_settings(
            |mut settings| {
              if settings.theme(true) == name && !File::is_set_outside("theme_dark") {
                settings = settings.with_theme_dark(None);
              }
              if settings.theme(false) == name && !File::is_set_outside("theme_light") {
                settings = settings.with_theme_light(None);
              }
              settings
            },
            window,
            cx,
          ),
          Ok(false) => {}
          Err(error) => choices.error = Some((dark, error)),
        }
        this.list_themes(cx);
        cx.notify();
      });
    })
    .detach();
  }
}

fn display(name: &str) -> String {
  match OwnTheme::named(name) {
    Some(OwnTheme::Dark) => "Mako Dark".into(),
    Some(OwnTheme::Light) => "Mako Light".into(),
    None => name.chars().fold(String::new(), |mut shown, ch| {
      if ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
      {
        shown.extend(ch.escape_unicode());
      } else {
        shown.push(ch);
      }
      shown
    }),
  }
}

fn lines(bad: &[usize]) -> String {
  let Some((last, rest)) = bad.split_last() else {
    return String::new();
  };
  let subject = if rest.is_empty() {
    format!("Line {last}")
  } else {
    format!(
      "Lines {} and {last}",
      rest.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")
    )
  };
  format!("{subject} cannot be read. Mako worked out those colors.")
}

fn swatches(colors: &Palette, palette: &Palette) -> Div {
  div().flex().flex_none().children(
    [
      colors.panel,
      colors.text,
      colors.accent,
      colors.good,
      colors.warn,
      colors.bad,
    ]
    .map(|color| {
      div()
        .w(px(12.0))
        .h(px(18.0))
        .bg(color)
        .border_1()
        .border_color(palette.line)
    }),
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  mod display {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_shows_control_and_direction_marks() {
      assert_eq!(display("red\n\u{202e}abc"), "red\\u{a}\\u{202e}abc");
    }
  }

  mod lines {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_names_each_line_that_failed() {
      assert_eq!(
        lines(&[4, 9]),
        "Lines 4 and 9 cannot be read. Mako worked out those colors."
      );
    }
  }
}
