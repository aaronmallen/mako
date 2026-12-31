mod outside;
mod sample;

use gpui_kit::{
  App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, Task, TestSupportExt, Window,
  base::A11yDisabledExt,
  component::{
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    input::{Input, InputEvent, InputState},
  },
  div,
  prelude::FluentBuilder,
  px, rgb,
};
use mako_config::{Theme, recolor};

use super::Screen;
use crate::{
  app::Mako,
  leave::Way,
  palette::{Palette, hex},
  widget::{button, heading, panel},
};

/// The words about each color, by group.
const GROUPS: [(&str, &[Words]); 4] = [
  (
    "Surfaces",
    &[
      (
        "main_bg",
        "Panel",
        "The background of every panel, the header and lists",
      ),
      ("mako_ground", "Page", "The page behind the panels, buttons and fields"),
      (
        "selected_bg",
        "Marked row",
        "A row under the pointer or picked, and counts",
      ),
      (
        "cpu_box",
        "Edge",
        "Edges of panels, buttons and fields, and marked text",
      ),
      ("div_line", "Inner line", "Lines inside panels, graph lines, empty bars"),
      ("mako_shadow", "Shadow", "The hard shadow of a panel"),
    ],
  ),
  (
    "Text",
    &[
      ("main_fg", "Text", "Normal text"),
      (
        "title",
        "Strong text",
        "Titles, names, and the edge of what has the keyboard",
      ),
      ("inactive_fg", "Quiet text", "Hints, labels, and what is off"),
      (
        "mako_accent_ink",
        "Accent text",
        "Links, the open tab’s name, icons of panels",
      ),
      ("mako_on_accent", "Text on the accent", "The name of a chosen button"),
    ],
  ),
  (
    "Accent and states",
    &[
      ("hi_fg", "Accent", "The chosen button, bars, the open tab, the caret"),
      ("mako_good", "Good", "Live, connected, what came"),
      ("mako_warn", "Warning", "Notices, unsaved changes, what needs a look"),
      ("mako_bad", "Bad", "Failures, what went, the close button"),
    ],
  ),
  (
    "Hosts",
    &[
      ("mako_gem_blue", "Host: blue", HOST),
      ("mako_gem_gold", "Host: gold", HOST),
      ("mako_gem_green", "Host: green", HOST),
      ("mako_gem_pink", "Host: pink", HOST),
      ("mako_gem_coral", "Host: coral", HOST),
      ("mako_gem_lime", "Host: lime", HOST),
      ("mako_gem_teal", "Host: teal", HOST),
      ("mako_gem_bone", "Host: bone", HOST),
    ],
  ),
];
const HOST: &str = "Gem and lines of a host with this color";

pub(crate) struct Editor {
  announce: Option<Task<()>>,
  dark: bool,
  error: Option<String>,
  fields: Vec<Field>,
  label: String,
  leave: Option<Way>,
  name: String,
  outside: outside::Outside,
  pub(crate) sample_scroll: gpui_kit::ScrollHandle,
  saved: bool,
  saving: bool,
  source: Vec<u8>,
}

impl Editor {
  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self
      .fields
      .iter()
      .any(|field| field.input.focus_handle(cx).is_focused(window))
  }

  fn dirty(&self) -> bool {
    self.fields.iter().any(Field::changed)
  }
}

struct Field {
  color: u32,
  input: Entity<InputState>,
  invalid: bool,
  key: &'static str,
  picker: Entity<ColorPickerState>,
  saved: u32,
}

impl Field {
  fn changed(&self) -> bool {
    self.invalid || self.color != self.saved
  }

  fn set(&mut self, color: u32, window: &mut Window, cx: &mut Context<Mako>) {
    self.color = color;
    self.invalid = false;
    self
      .input
      .update(cx, |input, cx| input.set_value(format!("#{color:06x}"), window, cx));
    self
      .picker
      .update(cx, |picker, cx| picker.set_value(rgb(color), window, cx));
  }
}

impl Mako {
  pub(crate) fn edit_theme(
    &mut self,
    name: String,
    label: String,
    source: Vec<u8>,
    dark: bool,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let Ok(theme) = Theme::parse(&source) else { return };
    let fields = Palette::from_theme(&theme, dark)
      .colors()
      .into_iter()
      .enumerate()
      .map(|(index, (key, value))| {
        let color = hex(value);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(format!("#{color:06x}")));
        let picker = cx.new(|cx| ColorPickerState::new(window, cx).default_value(rgb(color)));
        cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
          if !matches!(event, InputEvent::Change) {
            return;
          }
          let Some(editor) = &mut this.theme_editor else { return };
          let field = &mut editor.fields[index];
          let value = input.read(cx).value();
          let parsed = value
            .trim()
            .strip_prefix('#')
            .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|s| u32::from_str_radix(s, 16).ok());
          field.invalid = parsed.is_none();
          if let Some(color) = parsed {
            field.color = color;
            field
              .picker
              .update(cx, |picker, cx| picker.set_value(rgb(color), window, cx));
          }
          editor.error = None;
          editor.saved = false;
          if editor.dirty() && editor.outside.changed.is_none() && !editor.outside.gone {
            editor.outside.note = None;
          }
          editor.announce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
              .timer(std::time::Duration::from_millis(350))
              .await;
            let _ = this.update(cx, |this, cx| {
              if let Some(editor) = &mut this.theme_editor {
                editor.announce = None;
                cx.notify();
              }
            });
          }));
          cx.notify();
        })
        .detach();
        cx.subscribe_in(&picker, window, move |this, _, event: &ColorPickerEvent, window, cx| {
          if let ColorPickerEvent::Change(Some(color)) = event
            && let Some(editor) = &mut this.theme_editor
            && !editor.saving
          {
            editor.fields[index].set(hex(color.to_rgb()), window, cx);
            cx.notify();
          }
        })
        .detach();
        Field {
          color,
          input,
          invalid: false,
          key,
          picker,
          saved: color,
        }
      })
      .collect();
    self.theme_editor = Some(Editor {
      announce: None,
      dark,
      error: None,
      fields,
      label,
      leave: None,
      name,
      outside: outside::Outside::default(),
      sample_scroll: gpui_kit::ScrollHandle::new(),
      saved: false,
      saving: false,
      source,
    });
    self.show_screen(Screen::Theme, window, cx);
    self.theme_editor.as_ref().unwrap().fields[0]
      .input
      .update(cx, |input, cx| input.focus(window, cx));
  }

  pub(crate) fn hold_for_theme(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) -> Option<Way> {
    if let Some(editor) = &mut self.theme_editor
      && (editor.dirty() || editor.saving)
    {
      editor.leave = Some(way);
      window.focus(&self.focus, cx);
      cx.notify();
      return None;
    }
    Some(way)
  }

  pub(crate) fn render_theme(&self, cx: &Context<Self>) -> Div {
    let editor = self.theme_editor.as_ref().unwrap();
    let p = &self.palette;
    let mut page = div().flex().flex_col().gap(px(16.0));
    if let Some(question) = self.theme_question(cx) {
      page = page.child(question);
    }
    for (title, colors) in GROUPS {
      let mut group = panel(p).child(div().p(px(16.0)).child(heading(title, 15.0, p)));
      for (index, field) in editor.fields.iter().enumerate() {
        let Some(&(_, label, hint)) = colors.iter().find(|(key, ..)| *key == field.key) else {
          continue;
        };
        let mut row = div()
          .flex()
          .flex_wrap()
          .items_center()
          .gap(px(10.0))
          .border_t_2()
          .border_color(p.grid)
          .p(px(12.0))
          .child(
            div()
              .flex_1()
              .min_w(px(210.0))
              .child(div().text_color(p.strong).child(label))
              .child(div().text_size(p.text_size(18.0)).text_color(p.muted).child(hint)),
          )
          .child(ColorPicker::new(&field.picker).accessibility_label(format!("Pick the color of {label}")))
          .child(
            div()
              .id(field.key)
              .w(px(150.0))
              .border_2()
              .border_color(if field.invalid { p.warn } else { p.line })
              .child(
                Input::new(&field.input)
                  .aria_label(format!("{label}, as # and six digits"))
                  .disabled(editor.saving)
                  .text_size(p.text_size(19.0)),
              )
              .test_support(),
          );
        if field.changed() && !editor.saving {
          row = row.child(
            button(
              SharedString::from(format!("back-{}", field.key)),
              format!("Put {label} back to #{:06x}", field.saved),
              p,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
              let field = &mut this.theme_editor.as_mut().unwrap().fields[index];
              field.set(field.saved, window, cx);
              cx.notify();
            }))
            .child("Put back")
            .test_support(),
          );
        }
        if field.invalid {
          let reason = if field.input.read(cx).value().is_empty() {
            format!("Type a color, such as #6cc6ff. The sample keeps #{:06x}.", field.color)
          } else {
            "That is not a color. Type # and six digits, such as #6cc6ff.".into()
          };
          row = row.child(div().w_full().text_color(p.warn).child(reason));
        }
        if let Some(warning) = editor.warning(index, p, cx) {
          row = row.child(warning);
        }
        group = group.child(row);
      }
      page = page.child(group);
    }
    page
  }

  pub(crate) fn theme_bar(&self, cx: &Context<Self>) -> Option<Div> {
    let editor = self.theme_editor.as_ref()?;
    let p = &self.palette;
    let invalid = editor.fields.iter().filter(|field| field.invalid).count();
    let dirty = editor.dirty();
    let blocked = (!dirty && !editor.outside.gone && editor.outside.changed.is_none()) || invalid > 0 || editor.saving;
    let (ink, status) = if editor.saving {
      (p.muted, "Saving…".into())
    } else if editor.leave.is_some() {
      (p.warn, "This theme is not saved".into())
    } else if let Some(error) = &editor.error {
      (p.bad, error.clone())
    } else if let Some(note) = editor.outside.note {
      (p.warn, note.into())
    } else if invalid == 1 {
      (p.warn, "One color cannot be read yet.".into())
    } else if invalid > 1 {
      (p.warn, format!("{invalid} colors cannot be read yet."))
    } else if dirty {
      (p.warn, "Not saved yet".into())
    } else if editor.saved
      && ![true, false]
        .iter()
        .any(|dark| self.settings.theme(*dark) == editor.name)
    {
      (p.good, "Saved. Pick it in Options to use it.".into())
    } else if editor.saved {
      (p.good, "Saved.".into())
    } else {
      (p.muted, "No changes".into())
    };
    let save = if editor.error.is_some() { "Try again" } else { "Save" };
    let count = editor.count();
    Some(
      div()
        .flex()
        .flex_none()
        .flex_wrap()
        .gap(px(10.0))
        .items_center()
        .bg(p.panel)
        .p(px(12.0))
        .child(
          button("theme-back", "Options", p)
            .on_click(cx.listener(|this, _, window, cx| this.go(Screen::Options, window, cx)))
            .child("← Options")
            .test_support(),
        )
        .child(div().max_w_full().text_color(p.strong).child(editor.label.clone()))
        .child(
          div()
            .id("theme-contrast")
            .aria_label(count.clone())
            .text_color(p.muted)
            .text_size(p.text_size(18.0))
            .child(count)
            .test_support(),
        )
        .child(
          div()
            .id("theme-status")
            .aria_label(status.clone())
            .text_color(ink)
            .flex_1()
            .min_w(px(180.0))
            .child(status)
            .test_support(),
        )
        .child(
          button("theme-save", save, p)
            .when(!blocked, |b| {
              b.border_color(p.accent)
                .on_click(cx.listener(|this, _, window, cx| this.save_theme(false, window, cx)))
            })
            .child(save)
            .test_support()
            .a11y_disabled(blocked),
        )
        .child(
          button("theme-discard", "Discard", p)
            .when(dirty && !editor.saving, |b| {
              b.on_click(cx.listener(|this, _, window, cx| {
                let editor = this.theme_editor.as_mut().unwrap();
                for field in &mut editor.fields {
                  if field.changed() {
                    field.set(field.saved, window, cx);
                  }
                }
                editor.error = None;
                editor.outside = outside::Outside::default();
                if let Some(way) = editor.leave.take() {
                  this.go_on(way, window, cx);
                }
                cx.notify();
              }))
            })
            .child("Discard")
            .test_support()
            .a11y_disabled(!dirty || editor.saving),
        )
        .when(editor.leave.is_some(), |bar| {
          bar.child(
            button("theme-keep", "Keep editing", p)
              .on_click(cx.listener(|this, _, _, cx| {
                this.theme_editor.as_mut().unwrap().leave = None;
                cx.notify();
              }))
              .child("Keep editing")
              .test_support(),
          )
        }),
    )
  }

  fn save_theme(&mut self, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
    let editor = self.theme_editor.as_mut().unwrap();
    if editor.saving || editor.fields.iter().any(|field| field.invalid) {
      return;
    }
    if !confirmed && editor.outside.changed.is_some() {
      editor.outside.ask = true;
      self.scroll.set_offset(Default::default());
      cx.notify();
      return;
    }
    let colors = editor.fields.iter().map(|field| (field.key, field.color)).collect();
    let name = editor.name.clone();
    let mut source = editor.outside.changed.clone().unwrap_or_else(|| editor.source.clone());
    let dark = editor.dark;
    let files = self.monitor.themes();
    editor.outside.reading = None;
    editor.saving = true;
    cx.notify();
    let job = cx.background_executor().spawn(async move {
      for _ in 0..2 {
        let text = recolor(&source, &colors).map_err(|error| format!("Not saved: the file {error}."))?;
        match files.save(&name, &source, &text) {
          Ok(None) => return Ok(Ok(text)),
          Ok(Some(now)) if !confirmed && outside::same_colors(&source, &now, dark) => {
            source = now;
          }
          Ok(Some(now)) => return Ok(Err(now)),
          Err(error) => return Err(format!("Not saved: {error}. Your colors are still here.")),
        }
      }
      Err("The file keeps changing. Try again.".into())
    });
    cx.spawn_in(window, async move |this, cx| {
      let result = job.await;
      let _ = this.update_in(cx, |this, window, cx| {
        let Some(editor) = &mut this.theme_editor else { return };
        editor.saving = false;
        let leave = editor.leave.take();
        match result {
          Err(error) => editor.error = Some(error),
          Ok(Err(now)) => {
            editor.outside.conflict(now);
            editor.error = None;
            this.scroll.set_offset(Default::default());
          }
          Ok(Ok(text)) => {
            editor.outside = outside::Outside::default();
            editor.error = None;
            editor.saved = true;
            editor.source = text;
            for field in &mut editor.fields {
              field.saved = field.color;
            }
            if let Ok(theme) = Theme::parse(&editor.source) {
              for dark in [false, true] {
                this.themes.preview(dark, &editor.name, theme.clone());
              }
              this.repaint(window, cx);
            }
            if let Some(way) = leave {
              this.go_on(way, window, cx);
            }
          }
        }
        cx.notify();
      });
    })
    .detach();
  }
}

/// The key of a color in a theme file, its name and its use.
type Words = (&'static str, &'static str, &'static str);

/// The name of the color with this key in a theme file.
fn label(key: &str) -> &'static str {
  let mut colors = GROUPS.iter().flat_map(|(_, colors)| *colors);
  colors.find(|(name, ..)| *name == key).map_or("", |(_, label, _)| label)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod label {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_names_each_color() {
      let mut names: Vec<_> = Palette::dark().colors().iter().map(|(key, _)| label(key)).collect();
      assert_eq!(
        names.len(),
        GROUPS.iter().map(|(_, colors)| colors.len()).sum::<usize>()
      );
      assert!(!names.contains(&""));
      names.sort_unstable();
      names.dedup();
      assert_eq!(names.len(), 23);
      assert_eq!(label("mako_on_accent"), "Text on the accent");
    }
  }
}
