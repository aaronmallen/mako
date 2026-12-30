use std::{cell::Cell, ops::Range, rc::Rc};

use gpui_kit::{
  App, Bounds, ClipboardEntry, ClipboardItem, Context, ElementInputHandler, Entity, EntityInputHandler, EventEmitter,
  FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
  MouseUpEvent, ParentElement, Pixels, Point, Role, SharedString, StatefulInteractiveElement, Styled, TextRun,
  UTF16Selection, Window, canvas,
  component::input::{
    Backspace, Delete, DeleteToBeginningOfLine, DeleteToEndOfLine, DeleteToNextWordEnd, DeleteToPreviousWordStart,
    Enter, InputEvent, MoveEnd, MoveHome, MoveLeft, MoveRight, MoveToEnd, MoveToNextWord, MoveToPreviousWord,
    MoveToStart, Paste, SelectAll, SelectToEnd, SelectToEndOfLine, SelectToNextWordEnd, SelectToPreviousWordStart,
    SelectToStart, SelectToStartOfLine,
  },
  div, fill, point, px, size,
};
use mako_model::Secret;
use zeroize::{Zeroize, Zeroizing};

use crate::palette::Palette;

/// What the field shows in the place of each character.
const HIDDEN: &str = "*";
/// The most that the field holds. No secret that Mako takes is longer than 4,000 characters. The rest of the room is
/// there so that a form can say how long a text is that does not fit.
const MOST: usize = 10_000;

/// A field for a secret, which never shows it and keeps no undo. The input of the kit cannot do that: it shares its
/// text with its undo history and with each frame it draws.
///
/// The field overwrites its text when it is cleared, taken or dropped, and at each edit. It cannot reach the copies
/// that others hold: the clipboard and its history, the key presses and the text that the system and the window
/// library pass along, what an input method remembers, and memory that the system wrote to the disk.
pub struct SecretField {
  /// The other end of what is selected. It is the caret when nothing is.
  anchor: usize,
  caret: usize,
  characters: Zeroizing<Vec<char>>,
  focus: FocusHandle,
  is_locked: bool,
  is_saved: bool,
  is_selecting: bool,
  /// Whether the spaces around a pasted text are part of the secret.
  keeps_spaces: bool,
  /// What an input method is still composing.
  marked: Option<Range<usize>>,
  view: Rc<Cell<View>>,
}

impl SecretField {
  /// Makes an empty field. `is_saved` says that the watcher has a secret already, which the field never gets.
  pub fn new(is_saved: bool, cx: &mut Context<Self>) -> Self {
    Self {
      anchor: 0,
      caret: 0,
      characters: Zeroizing::default(),
      focus: cx.focus_handle().tab_index(0).tab_stop(true),
      is_locked: false,
      is_saved,
      is_selecting: false,
      keeps_spaces: false,
      marked: None,
      view: Rc::default(),
    }
  }

  /// Overwrites what was typed.
  pub fn clear(&mut self, cx: &mut Context<Self>) {
    self.characters.zeroize();
    (self.anchor, self.caret, self.marked) = (0, 0, None);
    cx.notify();
  }

  /// How many characters were typed, up to 10,000.
  pub fn length(&self) -> usize {
    self.characters.len()
  }

  /// A copy of what was typed, for a form to check.
  pub fn secret(&self) -> Option<Secret> {
    // Room for the widest characters, since a text that has to grow leaves its old memory as it was.
    let mut text = String::with_capacity(self.characters.len() * 4);
    text.extend(self.characters.iter());
    (!text.is_empty()).then(|| Secret::new(text))
  }

  /// Stops all changes while a form saves.
  pub fn set_locked(&mut self, is_locked: bool, cx: &mut Context<Self>) {
    self.is_locked = is_locked;
    cx.notify();
  }

  pub fn state(&self) -> SecretState {
    match (self.characters.is_empty(), self.is_saved) {
      (false, _) => SecretState::Typed,
      (true, false) => SecretState::Empty,
      (true, true) => SecretState::Saved,
    }
  }

  /// Keeps the spaces around a pasted text, for a password that can have some.
  pub const fn with_spaces(mut self) -> Self {
    self.keeps_spaces = true;
    self
  }

  fn delete(&mut self, to: usize, cx: &mut Context<Self>) {
    if self.anchor == self.caret {
      self.anchor = to.min(self.characters.len());
    }
    self.replace(self.selected(), "", cx);
  }

  fn insert_pasted(&mut self, item: ClipboardItem, cx: &mut Context<Self>) {
    for entry in item.into_entries() {
      if let ClipboardEntry::String(mut entry) = entry {
        let text = if self.keeps_spaces {
          entry.text.as_str()
        } else {
          entry.text.trim()
        };
        self.replace(self.selected(), text, cx);
        entry.text.zeroize();
      }
    }
  }

  fn move_to(&mut self, caret: usize, selects: bool, cx: &mut Context<Self>) {
    self.caret = caret.min(self.characters.len());
    if !selects {
      self.anchor = self.caret;
    }
    cx.notify();
  }

  /// Puts a text in the place of a range. A line break or another control character is left out.
  fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
    if self.is_locked {
      return;
    }
    let end = range.end.min(self.characters.len());
    let start = range.start.min(end);
    let room = MOST - (self.characters.len() - (end - start));
    let added = text.chars().filter(|typed| !typed.is_control()).take(room);
    // A new list with room for all, so the old one is overwritten and none has to grow.
    let mut characters = Zeroizing::new(Vec::with_capacity(MOST - room + text.len().min(room)));
    characters.extend(self.characters[..start].iter().copied().chain(added));
    let caret = characters.len();
    characters.extend_from_slice(&self.characters[end..]);
    self.characters = characters;
    (self.anchor, self.caret, self.marked) = (caret, caret, None);
    cx.emit(InputEvent::Change);
    cx.notify();
  }

  fn selected(&self) -> Range<usize> {
    self.anchor.min(self.caret)..self.anchor.max(self.caret)
  }

  #[cfg(test)]
  pub fn check_caret(&self) {
    let view = self.view.get();
    let x = view.x(self.caret);
    assert!(x >= view.area.left() && x < view.area.right());
    assert_eq!(view.index(x), self.caret);
  }

  /// How many characters the field has memory for.
  #[cfg(test)]
  pub fn reserved(&self) -> usize {
    self.characters.capacity()
  }
}

impl EntityInputHandler for SecretField {
  fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
    !self.is_locked
  }

  fn bounds_for_range(
    &mut self,
    range: Range<usize>,
    _: Bounds<Pixels>,
    _: &mut Window,
    _: &mut Context<Self>,
  ) -> Option<Bounds<Pixels>> {
    let view = self.view.get();
    let left = point(view.x(range.start), view.area.top());
    Some(Bounds::from_corners(left, point(view.x(range.end), view.area.bottom())))
  }

  fn character_index_for_point(
    &mut self,
    point: Point<Pixels>,
    _: &mut Window,
    _: &mut Context<Self>,
  ) -> Option<usize> {
    Some(self.view.get().index(point.x).min(self.characters.len()))
  }

  fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
    self.marked.clone()
  }

  fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
    self.insert_pasted(item, cx);
  }

  fn replace_and_mark_text_in_range(
    &mut self,
    range: Option<Range<usize>>,
    text: &str,
    _: Option<Range<usize>>,
    _: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let range = range.or(self.marked.clone()).unwrap_or(self.selected());
    let start = range.start;
    self.replace(range, text, cx);
    self.marked = (start < self.caret).then_some(start..self.caret);
  }

  fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
    let range = range.or(self.marked.clone()).unwrap_or(self.selected());
    self.replace(range, text, cx);
  }

  fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
    Some(UTF16Selection {
      range: self.selected(),
      reversed: self.caret < self.anchor,
    })
  }

  /// Gives the system what the field shows. So each place that the system names counts characters, not UTF-16 units.
  fn text_for_range(
    &mut self,
    range: Range<usize>,
    adjusted: &mut Option<Range<usize>>,
    _: &mut Window,
    _: &mut Context<Self>,
  ) -> Option<String> {
    let end = range.end.min(self.characters.len());
    let range = range.start.min(end)..end;
    let text = HIDDEN.repeat(range.len());
    *adjusted = Some(range);
    Some(text)
  }

  fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
    Some(self.characters.len())
  }

  fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
    self.marked = None;
  }
}

impl EventEmitter<InputEvent> for SecretField {}

impl Focusable for SecretField {
  fn focus_handle(&self, _: &App) -> FocusHandle {
    self.focus.clone()
  }
}

/// What a secret field holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecretState {
  Empty,
  /// Nothing was typed, and the watcher has one.
  Saved,
  Typed,
}

/// Where the last frame drew the characters.
#[derive(Clone, Copy, Default)]
struct View {
  area: Bounds<Pixels>,
  /// The first character that shows, once there are more than fit.
  first: usize,
  /// The width of one character.
  step: Pixels,
}

impl View {
  fn index(&self, x: Pixels) -> usize {
    if self.step <= px(0.0) {
      return 0;
    }
    self.first + ((x - self.area.left()) / self.step).round().max(0.0) as usize
  }

  fn x(&self, index: usize) -> Pixels {
    let x = self.area.left() + self.step * index.saturating_sub(self.first) as f32;
    x.min(self.area.right())
  }
}

/// Draws the field. An empty one shows the placeholder, and one whose secret the watcher has says so.
pub fn secret_input(
  field: &Entity<SecretField>,
  label: SharedString,
  placeholder: SharedString,
  palette: &Palette,
  window: &Window,
  cx: &App,
) -> impl IntoElement + use<> {
  let (state, is_locked, count) = {
    let field = field.read(cx);
    (field.state(), field.is_locked, field.length())
  };
  let placeholder = match (placeholder, state) {
    (text, SecretState::Saved) if text.is_empty() => "Saved, not shown".into(),
    (text, _) => text,
  };
  let (focus, ring, dim) = (field.read(cx).focus.clone(), palette.strong, palette.muted);
  // Each key does what it does in the other fields. No key for a word tells where a word ends.
  type Edit = fn(&mut SecretField, &mut Context<SecretField>);
  let on = |edit: Edit| window.listener_for(field, move |field: &mut SecretField, (), _, cx| edit(field, cx));
  macro_rules! keys {
    ($element:expr, $($action:ty => $edit:expr),+ $(,)?) => {
      $element$(.on_action({
        let edit = on($edit);
        move |_: &$action, window, cx| edit(&(), window, cx)
      }))+
    };
  }
  let element = div()
    .id(("secret-field", field.entity_id()))
    .key_context("Input")
    .track_focus(&focus)
    .role(Role::PasswordInput)
    .aria_label(label)
    .aria_placeholder(placeholder.clone())
    .aria_value(HIDDEN.repeat(count));
  let element = keys!(element,
    Backspace => |field, cx| field.delete(field.caret.saturating_sub(1), cx),
    Delete => |field, cx| field.delete(field.caret + 1, cx),
    DeleteToBeginningOfLine => |field, cx| field.delete(0, cx),
    DeleteToEndOfLine => |field, cx| field.delete(MOST, cx),
    DeleteToNextWordEnd => |field, cx| field.delete(MOST, cx),
    DeleteToPreviousWordStart => |field, cx| field.delete(0, cx),
    Enter => |_, cx| cx.emit(InputEvent::PressEnter { secondary: false, shift: false }),
    MoveEnd => |field, cx| field.move_to(MOST, false, cx),
    MoveHome => |field, cx| field.move_to(0, false, cx),
    MoveLeft => |field, cx| {
      let selected = field.selected();
      let to = if selected.is_empty() { selected.start.saturating_sub(1) } else { selected.start };
      field.move_to(to, false, cx);
    },
    MoveRight => |field, cx| {
      let selected = field.selected();
      let to = if selected.is_empty() { selected.end + 1 } else { selected.end };
      field.move_to(to, false, cx);
    },
    MoveToEnd => |field, cx| field.move_to(MOST, false, cx),
    MoveToNextWord => |field, cx| field.move_to(MOST, false, cx),
    MoveToPreviousWord => |field, cx| field.move_to(0, false, cx),
    MoveToStart => |field, cx| field.move_to(0, false, cx),
    Paste => |field, cx| {
      if let Some(item) = cx.read_from_clipboard() {
        field.insert_pasted(item, cx);
      }
    },
    SelectAll => |field, cx| {
      field.anchor = 0;
      field.move_to(MOST, true, cx);
    },
    SelectToEnd => |field, cx| field.move_to(MOST, true, cx),
    SelectToEndOfLine => |field, cx| field.move_to(MOST, true, cx),
    SelectToNextWordEnd => |field, cx| field.move_to(MOST, true, cx),
    SelectToPreviousWordStart => |field, cx| field.move_to(0, true, cx),
    SelectToStart => |field, cx| field.move_to(0, true, cx),
    SelectToStartOfLine => |field, cx| field.move_to(0, true, cx),
  );
  element
    // The kit keeps its actions for these two keys to itself.
    .on_key_down(window.listener_for(field, |field, event: &KeyDownEvent, _, cx| {
      let stroke = &event.keystroke;
      match stroke.key.as_str() {
        "left" if stroke.modifiers.shift => field.move_to(field.caret.saturating_sub(1), true, cx),
        "right" if stroke.modifiers.shift => field.move_to(field.caret + 1, true, cx),
        _ => {}
      }
    }))
    .on_mouse_down(
      MouseButton::Left,
      window.listener_for(field, |field, event: &MouseDownEvent, window, cx| {
        window.focus(&field.focus, cx);
        field.is_selecting = true;
        field.move_to(field.view.get().index(event.position.x), event.modifiers.shift, cx);
      }),
    )
    .on_mouse_move(window.listener_for(field, |field, event: &MouseMoveEvent, _, cx| {
      if field.is_selecting && event.pressed_button == Some(MouseButton::Left) {
        field.move_to(field.view.get().index(event.position.x), true, cx);
      }
    }))
    .on_mouse_up(
      MouseButton::Left,
      window.listener_for(field, |field, _: &MouseUpEvent, _, _| field.is_selecting = false),
    )
    .on_mouse_up_out(
      MouseButton::Left,
      window.listener_for(field, |field, _: &MouseUpEvent, _, _| field.is_selecting = false),
    )
    .bg(palette.ground)
    .border_2()
    .border_color(palette.line)
    .cursor_text()
    .focus(move |style| style.border_color(ring))
    .overflow_hidden()
    .h(crate::widget::scaled(44.0))
    .min_h(px(44.0))
    .px(px(12.0))
    .text_color(if is_locked { palette.muted } else { palette.text })
    .text_size(palette.text_size(19.0))
    .w_full()
    .child(characters(field.clone(), placeholder, dim, *palette))
}

/// Draws one sign for each character, as many as fit around the caret, and takes what the user types.
fn characters(
  field: Entity<SecretField>,
  placeholder: SharedString,
  dim: gpui_kit::Rgba,
  palette: Palette,
) -> impl IntoElement {
  canvas(
    |_, _, _| (),
    move |area, (), window, cx| {
      let style = window.text_style();
      let font_size = style.font_size.to_pixels(window.rem_size());
      let line = |text: SharedString, color: gpui_kit::Hsla, window: &Window| {
        let run = TextRun {
          background_color: None,
          color,
          font: style.font(),
          len: text.len(),
          strikethrough: None,
          underline: None,
        };
        window.text_system().shape_line(text, font_size, &[run], None)
      };
      let step = line(HIDDEN.into(), style.color, window).width;
      let (count, caret, selected, focus, view) = {
        let field = field.read(cx);
        let view = field.view.clone();
        (field.length(), field.caret, field.selected(), field.focus.clone(), view)
      };
      // One place stays free for the caret after the last character.
      let fits = ((area.size.width / step).floor() as usize).max(2) - 1;
      let shown = View {
        area,
        first: caret.saturating_sub(fits),
        step,
      };
      view.set(shown);
      window.handle_input(&focus, ElementInputHandler::new(area, field), cx);
      let height = window.line_height();
      let top = area.top() + (area.size.height - height) / 2.0;
      let is_focused = focus.is_focused(window);
      if is_focused && !selected.is_empty() {
        let corner = point(shown.x(selected.end), top + height);
        window.paint_quad(fill(
          Bounds::from_corners(point(shown.x(selected.start), top), corner),
          palette.wash,
        ));
      }
      let (text, color) = match count {
        0 => (placeholder, dim.into()),
        count => (HIDDEN.repeat((count - shown.first).min(fits)).into(), style.color),
      };
      let line = line(text, color, window);
      let align = gpui_kit::TextAlign::Left;
      if let Err(error) = line.paint(point(area.left(), top), height, align, None, window, cx) {
        log::error!("cannot draw a field: {error}");
      }
      if is_focused {
        window.paint_quad(fill(
          Bounds::new(point(shown.x(caret), top), size(px(2.0), height)),
          palette.strong,
        ));
      }
    },
  )
  .size_full()
}
