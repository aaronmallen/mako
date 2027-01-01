use gpui_kit::{
  Context, Div, ParentElement, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, div, px,
};
use mako_monitor::LeftKey;

use crate::{
  app::Mako,
  ui::{
    notice::{Tone, words},
    row::{lined, row},
  },
  widget::{button, panel},
};

/// The notices about keys that Mako made and that are still in TrueNAS. Each one stays until the user dismisses it.
#[derive(Default)]
pub struct KeyNotices {
  next: u64,
  shown: Vec<Notice>,
}

impl KeyNotices {
  /// Adds a notice, with what else went wrong on the way.
  pub fn add(&mut self, key: LeftKey, error: Option<String>) {
    self.push(key, error, false);
  }

  /// Adds a notice for a key that a sign-in made, or may have made, before it failed.
  pub fn add_doubtful(&mut self, key: LeftKey) {
    self.push(key, None, true);
  }

  fn push(&mut self, key: LeftKey, error: Option<String>, is_doubtful: bool) {
    self.next += 1;
    self.shown.push(Notice {
      error,
      id: self.next,
      is_doubtful,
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
    let count = (last > 0).then(|| {
      let title = format!("{} notices about keys in TrueNAS", shown.len());
      let dismiss = dismiss(
        "dismiss-keys".into(),
        "Dismiss all notices about keys".into(),
        "Dismiss all",
      )
      .on_click(cx.listener(|this, _, _, cx| {
        this.servers.key_notices.shown.clear();
        cx.notify();
      }))
      .test_support();
      row(words(Tone::Warning, title, palette), dismiss, palette)
    });
    let notices = shown.iter().enumerate().map(|(at, notice)| {
      let LeftKey {
        address,
        name,
      } = &notice.key;
      let id = notice.id;
      let (title, text) = if notice.is_doubtful {
        (
          "A key may still be in TrueNAS",
          format!(
            "A sign-in to {address} stopped part way. If TrueNAS made “{name}”, it is still there and Mako does not \
             use it. Look for it in the TrueNAS web interface and delete it."
          ),
        )
      } else {
        (
          "A key is still in TrueNAS",
          format!(
            "Mako no longer uses “{name}” at {address}, but TrueNAS still has it. Delete it in the TrueNAS web \
             interface."
          ),
        )
      };
      let error = notice.error.clone();
      let text = words(Tone::Warning, title, palette)
        .child(text)
        .children(error.map(|error| div().text_color(palette.bad).child(error)));
      let dismiss = dismiss(
        format!("dismiss-key-{at}").into(),
        format!("Dismiss the notice about {address}"),
        "Dismiss",
      )
      .on_click(cx.listener(move |this, _, _, cx| {
        this.servers.key_notices.shown.retain(|notice| notice.id != id);
        cx.notify();
      }))
      .test_support();
      row(text, dismiss, palette)
    });
    Some(panel(palette).children(lined(count.into_iter().chain(notices), palette)))
  }
}

struct Notice {
  error: Option<String>,
  id: u64,
  /// Whether Mako cannot tell if TrueNAS has the key.
  is_doubtful: bool,
  key: LeftKey,
}
