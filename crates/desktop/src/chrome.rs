use gpui_kit::{
  Context, Decorations, Div, InteractiveElement, MouseButton, MouseDownEvent, ParentElement, Rgba, Role, Stateful,
  StatefulInteractiveElement, Styled, TestSupportExt, TitlebarOptions, Window, WindowButton, WindowControlArea,
  WindowDecorations, WindowOptions, div, prelude::FluentBuilder, px,
};

use crate::{
  app::Mako,
  icon::{CLOSE, DOT, Icon, MAXIMIZE, MINIMIZE, pixels},
  leave::Way,
  palette::Palette,
};

/// What a window button does.
#[derive(Clone, Copy)]
enum Action {
  Close,
  Maximize,
  Minimize,
}

impl Action {
  const fn area(self) -> WindowControlArea {
    match self {
      Self::Close => WindowControlArea::Close,
      Self::Maximize => WindowControlArea::Max,
      Self::Minimize => WindowControlArea::Min,
    }
  }

  const fn icon(self) -> &'static Icon {
    match self {
      Self::Close => &CLOSE,
      Self::Maximize => &MAXIMIZE,
      Self::Minimize => &MINIMIZE,
    }
  }

  const fn id(self) -> &'static str {
    match self {
      Self::Close => "window-close",
      Self::Maximize => "window-maximize",
      Self::Minimize => "window-minimize",
    }
  }

  const fn label(self) -> &'static str {
    match self {
      Self::Close => "Close window",
      Self::Maximize if cfg!(target_os = "macos") => "Zoom window",
      Self::Maximize => "Maximize window",
      Self::Minimize => "Minimize window",
    }
  }

  fn run(self, mako: &mut Mako, window: &mut Window, cx: &mut Context<Mako>) {
    match self {
      Self::Close => mako.leave(Way::CloseWindow, window, cx),
      Self::Maximize => window.zoom_window(),
      Self::Minimize => window.minimize_window(),
    }
  }
}

/// The system whose window buttons to draw.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
  Linux {
    left: [Option<WindowButton>; 3],
    right: [Option<WindowButton>; 3],
  },
  Mac,
  /// The system draws a window bar of its own.
  None,
  Windows,
}

impl Layout {
  pub fn of(window: &Window, cx: &Context<Mako>) -> Self {
    if cfg!(target_os = "macos") {
      return if window.is_fullscreen() { Self::None } else { Self::Mac };
    }
    if cfg!(target_os = "windows") {
      return Self::Windows;
    }
    match window.window_decorations() {
      Decorations::Client {
        ..
      } => cx.button_layout().map_or(
        Self::Linux {
          left: [None; 3],
          right: [
            Some(WindowButton::Minimize),
            Some(WindowButton::Maximize),
            Some(WindowButton::Close),
          ],
        },
        |buttons| Self::Linux {
          left: buttons.left,
          right: buttons.right,
        },
      ),
      Decorations::Server => Self::None,
    }
  }
}

/// Makes the header move the window, as a system title bar would.
pub fn drag_area(header: Stateful<Div>, cx: &Context<Mako>) -> Stateful<Div> {
  header
    .window_control_area(WindowControlArea::Drag)
    .on_mouse_down(
      MouseButton::Left,
      cx.listener(|this, event: &MouseDownEvent, window, _| {
        this.is_moving = event.click_count == 1;
        if event.click_count == 2 {
          if cfg!(target_os = "macos") {
            window.titlebar_double_click();
          } else if cfg!(target_os = "linux") {
            window.zoom_window();
          }
        }
      }),
    )
    .on_mouse_move(cx.listener(|this, _, window, _| {
      if std::mem::take(&mut this.is_moving) {
        window.start_window_move();
      }
    }))
    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.is_moving = false))
    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.is_moving = false))
    .when(cfg!(target_os = "linux"), |header| {
      header.on_mouse_down(MouseButton::Right, |event, window, _| {
        window.show_window_menu(event.position)
      })
    })
}

/// Hides the buttons macOS draws, because the header has its own. In full screen the header has none, so they return.
pub fn hide_system_buttons(#[cfg_attr(not(target_os = "macos"), expect(unused_variables))] window: &Window) {
  #[cfg(target_os = "macos")]
  window.set_native_titlebar_visibility(window.is_fullscreen());
}

/// The buttons left of the header: on macOS, and on a Linux desktop that wants some there.
pub fn left_buttons(layout: Layout, palette: &Palette, window: &Window, cx: &Context<Mako>) -> Option<Div> {
  if let Layout::Linux {
    left, ..
  } = layout
  {
    return linux_buttons(left, palette, window, cx).map(|buttons| buttons.pl(px(24.0)));
  }
  (layout == Layout::Mac).then(|| {
    let dot = |action: Action, color: Rgba| {
      control(action, cx)
        .h(px(44.0))
        .hover(|button| button.opacity(0.8))
        .w(px(20.0))
        .child(pixels(&DOT, px(14.0), move |_, _| [Some(color.into()), None]))
        .test_support()
    };
    div()
      .flex()
      .flex_none()
      .gap(px(6.0))
      .pl(px(24.0))
      .py(px(12.0))
      .child(dot(Action::Close, palette.bad))
      .child(dot(Action::Minimize, palette.warn))
      .child(dot(Action::Maximize, palette.good))
  })
}

/// The window settings that let Mako draw its own window bar.
pub fn options() -> WindowOptions {
  WindowOptions {
    app_owns_titlebar_drag: true,
    titlebar: Some(TitlebarOptions {
      appears_transparent: true,
      title: Some("Mako".into()),
      ..TitlebarOptions::default()
    }),
    window_decorations: Some(WindowDecorations::Client),
    ..WindowOptions::default()
  }
}

/// The buttons right of the header on Windows and Linux. A Linux desktop says which ones it wants and in what order.
pub fn right_buttons(layout: Layout, palette: &Palette, window: &Window, cx: &Context<Mako>) -> Option<Div> {
  match layout {
    Layout::Linux {
      right, ..
    } => linux_buttons(right, palette, window, cx).map(|buttons| buttons.pl(px(32.0)).pr(px(24.0))),
    Layout::Mac | Layout::None => None,
    Layout::Windows => {
      let buttons = [Action::Minimize, Action::Maximize, Action::Close];
      Some(
        div()
          .flex()
          .flex_none()
          .pl(px(32.0))
          .children(buttons.map(|action| boxed(action, palette, cx).min_h(px(44.0)).w(px(46.0)).test_support())),
      )
    }
  }
}

/// A button that lights up under the pointer, red when it closes the window.
fn boxed(action: Action, palette: &Palette, cx: &Context<Mako>) -> Stateful<Div> {
  let (bad, ink, wash) = (palette.bad, palette.close_ink(), palette.wash);
  control(action, cx)
    .text_color(palette.text)
    .hover(move |button| match action {
      Action::Close => button.bg(bad).text_color(ink),
      Action::Maximize | Action::Minimize => button.bg(wash),
    })
    .child(pixels(action.icon(), px(22.0), |_, color| [Some(color), None]))
}

fn control(action: Action, cx: &Context<Mako>) -> Stateful<Div> {
  div()
    .id(action.id())
    .aria_label(action.label())
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .occlude()
    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    .role(Role::Button)
    .map(|button| {
      // Windows acts on these areas itself, which is what gives its maximize button the snap menu.
      if cfg!(target_os = "windows") {
        button.window_control_area(action.area())
      } else {
        button.on_click(cx.listener(move |this, _, window, cx| action.run(this, window, cx)))
      }
    })
}

fn linux_buttons(
  wanted: impl IntoIterator<Item = Option<WindowButton>>,
  palette: &Palette,
  window: &Window,
  cx: &Context<Mako>,
) -> Option<Div> {
  let supported = window.window_controls();
  let buttons: Vec<_> = wanted
    .into_iter()
    .flatten()
    .filter_map(|button| match button {
      WindowButton::Close => Some(Action::Close),
      WindowButton::Maximize => supported.maximize.then_some(Action::Maximize),
      WindowButton::Minimize => supported.minimize.then_some(Action::Minimize),
    })
    .map(|action| {
      boxed(action, palette, cx)
        .border_2()
        .border_color(palette.line)
        .size(px(36.0))
        .test_support()
    })
    .collect();
  (!buttons.is_empty()).then(|| {
    div()
      .flex()
      .flex_none()
      .gap(px(8.0))
      .items_start()
      .py(px(16.0))
      .children(buttons)
  })
}
