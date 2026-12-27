use gpui_kit::{
  Context, Div, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, div,
  prelude::FluentBuilder, px, relative,
};
use mako_monitor::LeftKey;

use crate::{
  app::Mako,
  widget::{button, panel},
};

/// The notices about keys that Mako made and that are still in TrueNAS. Each one stays until the user dismisses it.
#[derive(Default)]
pub struct KeyNotices {
  next: u64,
  shown: Vec<Notice>,
}

struct Notice {
  error: Option<String>,
  id: u64,
  key: LeftKey,
}

impl KeyNotices {
  /// Adds a notice, with what else went wrong on the way.
  pub fn add(&mut self, key: LeftKey, error: Option<String>) {
    self.next += 1;
    self.shown.push(Notice {
      error,
      id: self.next,
      key,
    });
  }

  #[cfg(test)]
  pub fn keys(&self) -> Vec<&LeftKey> {
    self.shown.iter().map(|notice| &notice.key).collect()
  }
}

impl Mako {
  pub(crate) fn key_notices(&self, cx: &Context<Self>) -> Option<Div> {
    let palette = &self.palette;
    let shown = &self.servers.key_notices.shown;
    let last = shown.len().checked_sub(1)?;
    let dismiss = |id: SharedString, name: String, label: &'static str| {
      button(id, name, palette).flex_none().px(px(16.0)).child(label)
    };
    let row = || {
      div()
        .border_color(palette.grid)
        .flex()
        .flex_wrap()
        .gap_x(px(20.0))
        .gap_y(px(12.0))
        .items_center()
        .px(px(20.0))
        .py(px(14.0))
    };
    let count = row()
      .border_b_2()
      .py(px(10.0))
      .child(
        div()
          .flex_1()
          .text_color(palette.warn)
          .child(format!("{} notices about keys in TrueNAS", shown.len())),
      )
      .child(
        dismiss(
          "dismiss-keys".into(),
          "Dismiss all notices about keys".into(),
          "Dismiss all",
        )
        .on_click(cx.listener(|this, _, _, cx| {
          this.servers.key_notices.shown.clear();
          cx.notify();
        }))
        .test_support(),
      );
    let notices = shown.iter().enumerate().map(|(at, notice)| {
      let LeftKey {
        address,
        name,
      } = &notice.key;
      let id = notice.id;
      row()
        .when(at < last, |row| row.border_b_2())
        .child(
          div()
            .flex()
            .flex_1()
            .flex_col()
            .gap(px(4.0))
            .line_height(relative(1.4))
            .min_w(px(320.0))
            .child(div().text_color(palette.warn).child("A key is still in TrueNAS"))
            .child(format!(
              "Mako no longer uses “{name}” at {address}, but TrueNAS still has it. Delete it in the TrueNAS web \
               interface."
            ))
            .children(
              notice
                .error
                .clone()
                .map(|error| div().text_color(palette.bad).child(error)),
            ),
        )
        .child(
          dismiss(
            format!("dismiss-key-{at}").into(),
            format!("Dismiss the notice about {address}"),
            "Dismiss",
          )
          .on_click(cx.listener(move |this, _, _, cx| {
            this.servers.key_notices.shown.retain(|notice| notice.id != id);
            cx.notify();
          }))
          .test_support(),
        )
        .into_any_element()
    });
    Some(
      panel(palette)
        .border_color(palette.warn)
        .when(last > 0, |panel| panel.child(count))
        .children(notices),
    )
  }
}
