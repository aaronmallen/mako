//! The ways out of a page. Each asks first when something that the user typed is not saved.

use gpui_kit::{App, Context, Window};

use crate::{
  Quit,
  app::Mako,
  screens::{Screen, alerts::form::Form, docs::Leave},
};

impl Mako {
  /// Asks before the window closes and before Mako quits. A system that shuts down goes past this and waits for nothing.
  pub(crate) fn watch_ways_out(window: &Window, cx: &mut Context<Self>) {
    let this = cx.weak_entity();
    window.on_window_should_close(cx, {
      let this = this.clone();
      move |window, cx| this.update(cx, |this, cx| this.may_close(window, cx)).unwrap_or(true)
    });
    let handle = window.window_handle();
    App::on_action(cx, move |_: &Quit, cx| {
      let this = this.clone();
      // The window is busy with the key that asked for this.
      cx.defer(move |cx| {
        let is_open = handle.update(cx, |_, window, cx| {
          this.update(cx, |this, cx| this.leave(Way::Quit, window, cx)).is_ok()
        });
        if !is_open.unwrap_or_default() {
          cx.quit();
        }
      });
    });
  }

  /// Goes this way without a question.
  pub(crate) fn go_on(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
    #[cfg(test)]
    self.gone.push(match way {
      Way::CloseWindow => "close",
      Way::Form(_) => "form",
      Way::Import => "import",
      Way::News => "news",
      Way::Quit => "quit",
      Way::Restart => "restart",
      Way::Screen(_) => "screen",
      Way::Up => "up",
    });
    match way {
      Way::CloseWindow => window.remove_window(),
      Way::Form(form) => self.show_alert_form(*form, window, cx),
      Way::Import => self.begin_import(window, cx),
      Way::News => {
        self.updates.dismiss();
        // Help starts with the news, so its top has them in view.
        self.show_screen(Screen::Help, window, cx);
        window.focus(self.help.title(), cx);
      }
      Way::Quit => cx.quit(),
      Way::Restart => self.restart(None, cx),
      Way::Screen(screen) => self.show_screen(screen, window, cx),
      Way::Up => {}
    }
  }

  /// Goes this way, or asks first and goes there once the user settled what to do with what they typed.
  pub(crate) fn leave(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
    if self.options.setup.importing().is_some() || !self.save_redraw(cx) || !self.settle_size(cx) {
      return;
    }
    let Some(way) = self.hold_for_theme(way, window, cx) else {
      return;
    };
    let Some(way) = self.hold_for_form(way, window, cx) else {
      return;
    };
    let from_docs = match &way {
      Way::CloseWindow => Some(Leave::Close),
      Way::Form(_) | Way::Up => None,
      Way::Import => Some(Leave::Import),
      Way::News => Some(Leave::News),
      Way::Quit => Some(Leave::Quit),
      Way::Restart => Some(Leave::Restart),
      Way::Screen(screen) => Some(Leave::Go(screen.clone())),
    };
    if from_docs.is_none_or(|leave| self.may_leave(leave, window, cx)) {
      self.go_on(way, window, cx);
    }
  }

  /// Whether the system may close the window now. Otherwise the window asks what to do first.
  pub(crate) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
    self.options.setup.importing().is_none()
      && self.save_redraw(cx)
      && self.settle_size(cx)
      && self.hold_for_theme(Way::CloseWindow, window, cx).is_some()
      && self.hold_for_form(Way::CloseWindow, window, cx).is_some()
      && self.may_leave(Leave::Close, window, cx)
  }
}

/// What the user asked for that takes them away from what they typed.
pub enum Way {
  CloseWindow,
  /// Another form on the same page.
  Form(Box<Form>),
  Import,
  /// To what is new in this version, in Help.
  News,
  Quit,
  /// The restart that puts in an update of Mako.
  Restart,
  Screen(Screen),
  /// Out of the form, and no further.
  Up,
}
