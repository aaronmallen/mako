use std::io::ErrorKind;

use gpui_kit::{InteractiveElement, ScrollHandle, base::A11yDisabledExt};
use mako_config::{File, ListedTheme, OwnTheme, ThemeError};

use super::*;
use crate::{palette::Palette, scroll};

pub(crate) struct Choices {
  files: Option<Result<Vec<ListedTheme>, ErrorKind>>,
  pub(super) filter: Entity<InputState>,
  folder_error: Option<String>,
  loading: bool,
  pub(crate) open: Option<bool>,
  previews: Vec<Result<[Palette; 2], ThemeError>>,
  scroll: ScrollHandle,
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
    Self {
      files: None,
      filter,
      folder_error: None,
      loading: false,
      open: None,
      previews: Vec::new(),
      scroll: ScrollHandle::new(),
    }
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
    let select = button(SharedString::from(key), format!("{label}: {shown}"), palette)
      .aria_expanded(open)
      .max_w_full()
      .child(div().min_w(px(0.0)).truncate().child(shown))
      .child(swatches(&preview, palette))
      .child("▾")
      .when(!outside, |button| {
        button.on_click(cx.listener(move |this, _, window, cx| {
          let choices = &mut this.options.themes;
          choices.open = (!open).then_some(dark);
          let search = !open && choices.entries().len() + 2 >= 9;
          choices.filter.update(cx, |input, cx| {
            input.set_value("", window, cx);
            if search {
              input.focus(window, cx);
            }
          });
          choices.scroll.set_offset(Default::default());
          cx.notify();
        }))
      })
      .test_support()
      .a11y_disabled(outside);
    let row = self.option_row(label, hint, palette.muted).child(select);
    let mut body = div().flex().flex_col().child(row);
    if open && !outside {
      body = body.child(self.theme_list(dark, cx));
    }
    let mut actions = div()
      .flex()
      .flex_wrap()
      .justify_end()
      .gap(px(8.0))
      .px(px(20.0))
      .pb(px(12.0));
    if outside {
      let tag = format!("Set outside Mako, by MAKO_{}", key.to_uppercase());
      actions = actions.child(
        div()
          .id(SharedString::from(format!("{key}-outside")))
          .aria_label(tag.clone())
          .text_color(palette.muted)
          .child(tag)
          .test_support(),
      );
    }
    if dark {
      actions = actions.child(
        button("themes-open", "Open folder", palette)
          .on_click(cx.listener(|this, _, _, cx| this.open_theme_folder(cx)))
          .child("Open folder")
          .test_support(),
      );
    }
    let folder = dark.then(|| choices.folder_error.clone()).flatten();
    let warnings = warning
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
    window.focus(&self.focus, cx);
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

  fn theme_list(&self, dark: bool, cx: &Context<Self>) -> Div {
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
    let mut list = div().id("theme-list").max_h(px(280.0));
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
      let row = button(id, format!("{shown} {kind} {note}"), palette)
        .h_auto()
        .min_h(px(44.0))
        .w_full()
        .flex_wrap()
        .py(px(6.0))
        .border_color(palette.ground)
        .whitespace_normal()
        .justify_start()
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
    div().flex().justify_end().px(px(20.0)).pb(px(12.0)).child(
      div()
        .w(px(440.0))
        .max_w_full()
        .bg(palette.ground)
        .border_2()
        .border_color(palette.line)
        .when(search, |menu| {
          menu.child(
            div()
              .id("theme-filter")
              .child(
                Input::new(&choices.filter)
                  .aria_label("Narrow by name")
                  .text_size(palette.text_size(19.0)),
              )
              .test_support(),
          )
        })
        .child(scroll::upright("themes-bar", list.children(status), &choices.scroll)),
    )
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
