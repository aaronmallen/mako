//! A list that opens at a button.

use std::rc::Rc;

use gpui_kit::{
  Anchor, AnyElement, App, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent,
  MouseButton, MouseDownEvent, ParentElement, RenderOnce, Role, SharedString, Stateful, StatefulInteractiveElement,
  Styled, TestSupportExt, Window, actions, div, prelude::FluentBuilder, px,
};

use super::{button::pressed, corner, gap, layer, text};
use crate::{
  palette::Palette,
  ui::{self, scaled},
};

actions!(menu, [Next, Previous]);

const CONTEXT: &str = "Menu";
/// The most height of a list.
const HIGHEST: f32 = 320.0;

/// What shows that the list should close.
type Close = Rc<dyn Fn(&(), &mut Window, &mut App)>;

/// How a row of a list stands.
#[derive(Clone, Copy, Default)]
pub struct Row {
  /// The arrow keys are on it, while a field or the button has the keyboard.
  pub is_active: bool,
  /// Nobody can pick it now. The caller gives it no click, and says why in words.
  pub is_off: bool,
  /// It is what is in force.
  pub is_picked: bool,
}

#[derive(IntoElement)]
pub struct Menu {
  button: AnyElement,
  close: Close,
  corner: Anchor,
  focus: FocusHandle,
  id: ElementId,
  list: Option<Stateful<Div>>,
}

impl RenderOnce for Menu {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let Self {
      button,
      close,
      corner,
      focus,
      id,
      list,
    } = self;
    let rows = window.use_keyed_state(id, cx, |_, cx| cx.focus_handle());
    let rows = rows.read(cx).clone();
    let menu = div().max_w_full().min_w(px(0.0)).relative().child(button);
    menu.when_some(list, |menu, list| {
      let (held, on_press) = (rows.clone(), close.clone());
      let list = layer::by(corner, 1, move |target, window| {
        let room = window.viewport_size();
        list
          .max_h((room.height - 2.0 * layer::EDGE).min(px(HIGHEST)))
          .max_w(room.width - 2.0 * layer::EDGE)
          .on_mouse_down_out(move |event: &MouseDownEvent, window, cx| {
            // A press on the button closes the list by itself.
            if !target.contains(&event.position) {
              on_press(&(), window, cx);
            }
          })
          .test_support()
          .track_focus(&held)
          .into_any_element()
      });
      menu
        .capture_key_down({
          let (button, close) = (focus.clone(), close.clone());
          move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
              close(&(), window, cx);
              window.focus(&button, cx);
              cx.stop_propagation();
            }
          }
        })
        .key_context(CONTEXT)
        .on_action({
          let (button, close, rows) = (focus.clone(), close.clone(), rows.clone());
          move |_: &Next, window, cx| {
            if !rows.contains_focused(window, cx) {
              window.focus(&rows, cx);
            }
            window.focus_next(cx);
            if rows.contains_focused(window, cx) {
              return;
            }
            let after = window.focused(cx);
            window.focus(&button, cx);
            window.focus_next(cx);
            // Where nothing stands between the button and the rows, the first step was the right one.
            if let Some(after) = after.filter(|_| rows.contains_focused(window, cx)) {
              window.focus(&after, cx);
            }
            close(&(), window, cx);
          }
        })
        .on_action(move |_: &Previous, window, cx| {
          let was_inside = rows.contains_focused(window, cx);
          window.focus_prev(cx);
          if !was_inside {
            close(&(), window, cx);
          } else if !rows.contains_focused(window, cx) {
            window.focus(&focus, cx);
          }
        })
        .child(list)
    })
  }
}

/// Gives Tab its way through an open list. gpui reaches a layer after the whole page, so the list puts itself right
/// after its button.
pub fn bind(cx: &mut App) {
  cx.bind_keys([
    KeyBinding::new("tab", Next, Some(CONTEXT)),
    KeyBinding::new("shift-tab", Previous, Some(CONTEXT)),
  ]);
}

/// The box of a list, which takes its rows, a field that narrows them or both. The caller gives it a width, and it is
/// never wider than the window.
pub fn list(id: impl Into<ElementId>, palette: &Palette) -> Stateful<Div> {
  layer::surface(palette)
    .id(id)
    .gap(gap::WORD)
    .occlude()
    // A press beside the rows leaves the keyboard where it is.
    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    // This also keeps a scroll bar clear of the round corners.
    .p(gap::WORD)
    .text_color(palette.text)
    .text_size(text::BUTTON)
}

/// A button, and the list that hangs from this lower corner of it while there is one. A press elsewhere, Esc and a Tab
/// that leaves the list call `close`. Esc gives the keyboard to `focus`, which is that of the button.
pub fn menu(
  id: impl Into<ElementId>,
  button: impl IntoElement,
  focus: &FocusHandle,
  corner: Anchor,
  list: Option<Stateful<Div>>,
  close: impl Fn(&(), &mut Window, &mut App) + 'static,
) -> Menu {
  Menu {
    button: button.into_any_element(),
    close: Rc::new(close),
    corner,
    focus: focus.clone(),
    id: id.into(),
    list,
  }
}

/// What stands in a list that has no rows.
pub fn note(text: impl Into<SharedString>, palette: &Palette) -> Div {
  div()
    .px(gap::ROW)
    .py(gap::WORD)
    .text_color(palette.muted)
    .child(text.into())
}

/// A row that somebody can pick. The label is what a screen reader says, and the caller adds what it shows.
pub fn row(id: impl Into<ElementId>, label: impl Into<SharedString>, state: Row, palette: &Palette) -> Stateful<Div> {
  let wash = palette.wash;
  pressed(id, label, palette)
    .aria_selected(state.is_picked)
    .h_auto()
    .justify_start()
    .px(gap::ROW)
    .py(scaled(8.0))
    .role(Role::ListBoxOption)
    .rounded(corner::BOX)
    .text_color(if state.is_picked { palette.strong } else { palette.text })
    .w_full()
    .whitespace_normal()
    .when(state.is_active, |row| row.border_color(palette.strong))
    .when(state.is_picked, |row| row.bg(wash))
    .when(!state.is_off, |row| row.hover(move |style| style.bg(wash)))
    .when(state.is_off, |row| ui::off(row, palette))
}
