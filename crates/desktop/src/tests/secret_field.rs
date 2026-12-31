use std::ops::Range;

use gpui_kit::{
  ClipboardItem, Context, Entity, EntityInputHandler, IntoElement, ParentElement, Render, Styled, Window, div,
};
use pretty_assertions::assert_eq;

use super::*;
use crate::{
  palette::Palette,
  secret_field::{SecretField, SecretState, secret_input},
};

const KEY: &str = "0000-Marked-0000";

/// A made-up form with one secret.
struct Form {
  field: Entity<SecretField>,
  palette: Palette,
}

impl Render for Form {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let input = secret_input(&self.field, "Key".into(), "".into(), &self.palette, window, cx);
    div().bg(self.palette.panel).p(px(20.0)).size_full().child(input)
  }
}

struct Page {
  cx: HeadlessAppContext,
  field: Entity<SecretField>,
  form: Entity<Form>,
  window: AnyWindowHandle,
}

impl Page {
  fn new(is_saved: bool, palette: Palette) -> Self {
    let mut cx = HeadlessAppContext::with_platform(
      current_platform(true).text_system(),
      Arc::new(NoAssets),
      current_headless_renderer,
    );
    cx.update(crate::prepare);
    let options = WindowOptions {
      focus: false,
      show: false,
      window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds {
        origin: gpui_kit::Point::default(),
        size: size(px(400.0), px(84.0)),
      })),
      ..WindowOptions::default()
    };
    let opening = cx.update(|cx| {
      gpui_kit::open_window(options, cx, move |_, cx| {
        let field = cx.new(|cx| SecretField::new(is_saved, cx));
        cx.new(|_| Form {
          field,
          palette,
        })
      })
    });
    cx.run_until_parked();
    let (window, form) = cx.foreground_executor().block_on(opening).unwrap();
    let field = cx.update(|cx| form.read(cx).field.clone());
    let mut page = Self {
      cx,
      field,
      form,
      window,
    };
    page.focus();
    page
  }

  fn change<T>(&mut self, change: impl FnOnce(&mut SecretField, &mut Context<SecretField>) -> T) -> T {
    let field = self.field.clone();
    let changed = self.cx.update(|cx| field.update(cx, change));
    self.draw();
    changed
  }

  fn draw(&mut self) {
    self.cx.run_until_parked();
    let draw = |_, window: &mut Window, cx: &mut gpui_kit::App| window.render_frame(cx);
    self.cx.update_window(self.window, draw).unwrap();
  }

  fn focus(&mut self) {
    let field = self.field.clone();
    let focus = |_, window: &mut Window, cx: &mut gpui_kit::App| {
      let focus = gpui_kit::Focusable::focus_handle(field.read(cx), cx);
      window.focus(&focus, cx);
    };
    self.cx.update_window(self.window, focus).unwrap();
    self.draw();
  }

  fn paste(&mut self, text: &str) {
    let item = ClipboardItem::new_string(text.into());
    self.cx.update(|cx| cx.write_to_clipboard(item));
    self.press(&["ctrl-v"]);
  }

  fn press(&mut self, keys: &[&str]) {
    for key in keys {
      let press = |_, window: &mut Window, cx: &mut gpui_kit::App| window.press(key, cx);
      self.cx.update_window(self.window, press).unwrap();
      self.draw();
    }
  }

  /// What the system reads for this range, and the range that it gets.
  fn reads(&mut self, range: Range<usize>) -> (Option<String>, Option<Range<usize>>) {
    let field = self.field.clone();
    let read = |_, window: &mut Window, cx: &mut gpui_kit::App| {
      field.update(cx, |field, cx| {
        let mut adjusted = None;
        let text = field.text_for_range(range, &mut adjusted, window, cx);
        (text, adjusted)
      })
    };
    self.cx.update_window(self.window, read).unwrap()
  }

  /// How long the text is that the system can read.
  fn reads_length(&mut self) -> Option<usize> {
    let field = self.field.clone();
    let read = |_, window: &mut Window, cx: &mut gpui_kit::App| {
      field.update(cx, |field, cx| field.text_length_utf16(window, cx))
    };
    self.cx.update_window(self.window, read).unwrap()
  }

  fn save(&mut self, name: &str) {
    if let Some(folder) = std::env::var_os("MAKO_SCREENSHOTS") {
      let image = self.cx.capture_screenshot(self.window).unwrap();
      image.save(PathBuf::from(folder).join(format!("{name}.png"))).unwrap();
    }
  }

  fn text(&mut self) -> String {
    self.change(|field, _| {
      field
        .secret()
        .map_or_else(String::new, |secret| secret.expose().to_owned())
    })
  }

  fn write(&mut self, text: &str) {
    let write = |_, window: &mut Window, cx: &mut gpui_kit::App| window.input(text, cx);
    self.cx.update_window(self.window, write).unwrap();
    self.draw();
  }
}

#[test]
fn it_edits_by_key_and_shows_no_character() {
  let mut page = Page::new(false, Palette::dark());
  page.write("abcd");
  page.press(&["left", "backspace", "home", "delete"]);
  assert_eq!(page.text(), "bd");
  page.press(&["end", "shift-left"]);
  page.write("é😀");
  assert_eq!(page.text(), "bé😀");
  page.press(&["shift-home"]);
  page.paste(KEY);
  assert_eq!(page.text(), KEY);
  page.save("secret-typed");
  page.press(&["ctrl-a"]);
  page.save("secret-selected");
  page.press(&["delete"]);
  assert_eq!(page.change(|field, _| field.state()), SecretState::Empty);
}

#[test]
fn it_gives_nothing_to_the_clipboard() {
  let mut page = Page::new(false, Palette::dark());
  page.paste("before");
  page.press(&["ctrl-a"]);
  page.write(KEY);
  page.press(&["ctrl-a", "ctrl-c", "ctrl-x", "ctrl-insert"]);
  assert_eq!(page.text(), KEY);
  let copied = page.cx.update(|cx| cx.read_from_clipboard()).unwrap();
  assert_eq!(copied.text().unwrap(), "before");
}

#[test]
fn it_gives_the_system_a_star_for_each_character() {
  let mut page = Page::new(false, Palette::dark());
  page.write("bé😀");
  assert_eq!(page.text(), "bé😀");
  assert_eq!(page.reads_length(), Some(3));
  assert_eq!(page.reads(0..3), (Some("***".into()), Some(0..3)));
  assert_eq!(page.reads(1..99), (Some("**".into()), Some(1..3)));
  page.change(|field, cx| field.clear(cx));
  assert_eq!(page.reads_length(), Some(0));
  for range in [0..3, 1..99] {
    assert_eq!(page.reads(range), (Some(String::new()), Some(0..0)));
  }
}

#[test]
fn it_gives_the_text_back_in_no_way_once_it_is_gone() {
  let ways: [fn(&mut Page); 2] = [
    |page| page.change(|field, cx| field.clear(cx)),
    |page| page.press(&["ctrl-a", "backspace"]),
  ];
  for forget in ways {
    let mut page = Page::new(true, Palette::dark());
    page.write(KEY);
    forget(&mut page);
    for keys in [["ctrl-z"], ["cmd-z"], ["ctrl-y"], ["ctrl-shift-z"]] {
      page.press(&keys);
    }
    assert_eq!(page.text(), "");
    assert_eq!(
      page.change(|field, _| (field.length(), field.state())),
      (0, SecretState::Saved)
    );
  }
}

#[test]
fn it_goes_with_its_form() {
  let mut page = Page::new(false, Palette::dark());
  page.write(KEY);
  let old = page.field.downgrade();
  let form = page.form.clone();
  page.field = page.cx.update(|cx| {
    let field = cx.new(|cx| SecretField::new(false, cx));
    form.update(cx, |form, cx| {
      form.field = field.clone();
      cx.notify();
    });
    field
  });
  page.draw();
  page.draw();
  // Nothing holds the old field, so it was dropped, and its text with it.
  assert!(old.upgrade().is_none());
  assert_eq!(page.text(), "");
}

#[test]
fn it_reserves_no_room_for_what_it_leaves_out() {
  let mut page = Page::new(false, Palette::dark());
  page.write(KEY);
  page.paste(&"0".repeat(5_000_000));
  assert_eq!(
    page.change(|field, _| (field.length(), field.reserved())),
    (10_000, 10_000)
  );
  page.press(&["ctrl-a"]);
  page.paste("short");
  assert_eq!(page.change(|field, _| (field.length(), field.reserved())), (5, 5));
}

#[test]
fn it_says_that_one_is_saved_and_never_holds_it() {
  for (palette, name) in [
    (Palette::dark(), "secret-saved-dark"),
    (Palette::light(), "secret-saved-light"),
  ] {
    let mut page = Page::new(true, palette);
    assert_eq!(
      page.change(|field, _| (field.state(), field.length())),
      (SecretState::Saved, 0)
    );
    page.save(name);
    page.write("a");
    assert_eq!(page.change(|field, _| field.state()), SecretState::Typed);
    page.press(&["backspace"]);
    assert_eq!(page.change(|field, _| field.state()), SecretState::Saved);
  }
}

#[test]
fn it_stays_as_it_is_while_a_form_saves() {
  let mut page = Page::new(false, Palette::light());
  page.write(KEY);
  page.change(|field, cx| field.set_locked(true, cx));
  page.write("more");
  page.paste("more");
  page.press(&["backspace", "ctrl-a", "delete"]);
  assert_eq!(page.text(), KEY);
  page.save("secret-locked");
}

#[test]
fn it_takes_4000_characters_without_the_spaces_around_them() {
  let mut page = Page::new(false, Palette::light());
  let long = "0".repeat(4000);
  page.paste(&format!(" \t{long}\r\n"));
  assert_eq!(page.text(), long);
  page.save("secret-long");
  page.write("1");
  assert_eq!(page.change(|field, _| field.length()), 4001);
  assert!(page.text().ends_with("01"));
  page.paste(&"0".repeat(20_000));
  assert_eq!(page.change(|field, _| field.length()), 10_000);
}
