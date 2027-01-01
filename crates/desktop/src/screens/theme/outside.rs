use mako_config::ThemeError;

use super::*;

impl Editor {
  fn take_file(&mut self, source: Vec<u8>, window: &mut Window, cx: &mut Context<Mako>) {
    let Some(colors) = colors(&source, self.dark) else {
      return;
    };
    self.source = source;
    self.saved = false;
    self.error = None;
    self.outside = Outside::default();
    for (field, color) in self.fields.iter_mut().zip(colors) {
      field.saved = color;
      field.set(color, window, cx);
    }
    self.outside.note = Some("The file changed outside Mako. These are its new colors.");
  }
}

impl Mako {
  pub(crate) fn follow_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(editor) = &mut self.theme_editor else { return };
    if editor.saving || editor.outside.reading.is_some() || editor.outside.ask {
      return;
    }
    let name = editor.name.clone();
    let files = self.monitor.themes();
    let read = cx.background_executor().spawn(async move { files.source(&name) });
    editor.outside.reading = Some(cx.spawn_in(window, async move |this, cx| {
      let answer = read.await;
      let _ = this.update_in(cx, |this, window, cx| {
        let Some(editor) = &mut this.theme_editor else { return };
        editor.outside.reading = None;
        match answer {
          Err(ThemeError::Gone) => {
            if editor.outside.gone {
              return;
            }
            editor.outside.changed = None;
            editor.outside.gone = true;
            editor.outside.note = Some("The file is gone. Save writes it again.");
          }
          Err(_) => {
            editor.outside.note = Some("Mako cannot read the file now.");
          }
          Ok(now) if now == editor.source => {
            if editor.outside.changed.is_none()
              && !editor.outside.gone
              && editor.outside.note != Some("Mako cannot read the file now.")
            {
              return;
            }
            editor.outside = Outside::default();
          }
          Ok(now) if editor.outside.changed.as_ref() == Some(&now) => return,
          Ok(now) => {
            editor.outside = Outside::default();
            editor.error = None;
            if same_colors(&editor.source, &now, editor.dark) {
              editor.source = now;
            } else if Theme::parse(&now).is_err() {
              editor.outside.changed = Some(now);
              editor.outside.note = Some("The file changed while you edited, and Mako cannot read it now");
            } else if editor.dirty() {
              editor.outside.conflict(now);
              this.scroll.set_offset(Default::default());
            } else {
              editor.take_file(now, window, cx);
            }
          }
        }
        cx.notify();
      });
    }));
  }

  pub(super) fn theme_question(&self, cx: &Context<Self>) -> Option<Div> {
    let editor = self.theme_editor.as_ref()?;
    if !editor.outside.ask || editor.saving {
      return None;
    }
    let p = &self.palette;
    let other = colors(editor.outside.changed.as_ref()?, editor.dark);
    let mut question = panel(p).p(px(14.0)).gap(px(8.0)).border_color(p.warn);
    if let Some(colors) = &other {
      for (field, color) in editor.fields.iter().zip(colors) {
        if field.color != *color {
          let text = format!(
            "{}: #{:06x} here, #{color:06x} in the file.",
            label(field.key),
            field.color
          );
          question = question.child(
            div()
              .id(SharedString::from(format!("diff-{}", field.key)))
              .aria_label(text.clone())
              .child(text)
              .test_support(),
          );
        }
      }
    } else {
      question = question.child("Mako cannot show what differs. “Keep mine” writes over it.");
    }
    let invalid = editor.fields.iter().any(|field| field.invalid);
    Some(
      question.child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(8.0))
          .child(
            button("theme-mine", "Keep mine", p)
              .when(!invalid, |b| {
                b.on_click(cx.listener(|this, _, window, cx| this.save_theme(true, window, cx)))
              })
              .child("Keep mine")
              .test_support()
              .when(invalid, |b| ui::off(b, p))
              .a11y_disabled(invalid),
          )
          .when(other.is_some(), |row| {
            row.child(
              button("theme-theirs", "Take the file’s", p)
                .on_click(cx.listener(|this, _, window, cx| {
                  let editor = this.theme_editor.as_mut().unwrap();
                  if let Some(now) = editor.outside.changed.take() {
                    editor.take_file(now, window, cx);
                    if let Some(way) = editor.leave.take() {
                      this.go_on(way, window, cx);
                    }
                    cx.notify();
                  }
                }))
                .child("Take the file’s")
                .test_support(),
            )
          })
          .child(
            button("theme-continue", "Keep editing", p)
              .on_click(cx.listener(|this, _, _, cx| {
                let editor = this.theme_editor.as_mut().unwrap();
                editor.leave = None;
                editor.outside.ask = false;
                editor.outside.note = Some("The file changed outside Mako. Save asks which one stands.");
                cx.notify();
              }))
              .child("Keep editing")
              .test_support(),
          ),
      ),
    )
  }
}

#[derive(Default)]
pub(super) struct Outside {
  pub ask: bool,
  pub changed: Option<Vec<u8>>,
  pub gone: bool,
  pub note: Option<&'static str>,
  pub reading: Option<Task<()>>,
}

impl Outside {
  pub fn conflict(&mut self, now: Vec<u8>) {
    self.ask = true;
    self.changed = Some(now);
    self.note = Some("The file changed while you edited. Mako saved nothing");
  }
}

pub(super) fn same_colors(before: &[u8], after: &[u8], dark: bool) -> bool {
  colors(before, dark).is_some_and(|before| Some(before) == colors(after, dark))
}

fn colors(source: &[u8], dark: bool) -> Option<Vec<u32>> {
  let theme = Theme::parse(source).ok()?;
  Some(
    Palette::from_theme(&theme, dark)
      .colors()
      .into_iter()
      .map(|(_, color)| hex(color))
      .collect(),
  )
}
