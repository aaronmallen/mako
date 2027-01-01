//! What floats above the page: lists at a button, questions and hints.

use gpui_kit::{
  Context, InteractiveElement, IntoElement, ParentElement, Render, Role, StatefulInteractiveElement, Styled,
  TestSupportExt, Window, div, point,
};
use pretty_assertions::assert_eq;

use super::*;
use crate::{
  palette::Palette,
  ui::{
    self,
    notice::{Tone, buttons},
    question::{Asking, question},
  },
};

/// The buttons of Options that open a list, each with its list.
const LISTS: [(&str, &str); 3] = [("font", "font-box"), ("orb", "orb-box"), ("theme_dark", "theme-box")];

/// A page with a field for words and a question about them.
struct Asked {
  asking: Option<Asking>,
  palette: Palette,
  words: gpui_kit::FocusHandle,
}

impl Render for Asked {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let palette = &self.palette;
    div()
      .bg(palette.panel)
      .flex()
      .flex_col()
      .font_family(TEXT_FONT)
      .gap(ui::gap::SECTION)
      .p(ui::gap::SECTION)
      .size_full()
      .text_color(palette.text)
      .child(
        ui::button("words", "Words", palette)
          .child("Words")
          .test_support()
          .track_focus(&self.words),
      )
      .children(self.asking.as_ref().map(|asking| {
        let keep = ui::button("keep", "Keep writing", palette)
          .on_click(cx.listener(|page, _, window, cx| {
            if let Some(mut asking) = page.asking.take() {
              asking.end(window, cx);
            }
            cx.notify();
          }))
          .child("Keep writing")
          .test_support()
          .track_focus(asking.answer());
        let discard = ui::button("discard", "Discard", palette)
          .child("Discard")
          .test_support();
        question(
          "question",
          Tone::Warning,
          "Discard what you wrote?",
          ["Nothing in the file changes."],
          palette,
        )
        .child(buttons([discard, keep]))
        .test_support()
      }))
  }
}

impl Stage {
  /// Scrolls the page until this part is as far down in the window.
  fn bring(&mut self, id: &str, top: f32) {
    let by = self.area(id).top() - px(top);
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        let limit = mako.scroll.max_offset().y;
        let to = (mako.scroll.offset().y - by).clamp(-limit, px(0.0));
        mako.scroll.set_offset(point(px(0.0), to));
        cx.notify();
      })
    });
    self.draw();
  }

  fn has_keyboard(&mut self, id: &str) -> bool {
    self.find(id.into()).is_some_and(|part| part.focused() == Some(true))
  }
}

/// A page of Options with its three lists, and more fonts than fit in one.
fn look(width: f32, height: f32) -> Stage {
  let mut stage = Stage::with_size(width, height, hosts());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  let mako = stage.mako.clone();
  stage.cx.update(|cx| {
    mako.update(cx, |mako, cx| {
      mako.fonts.families = (0..40).map(|number| format!("Family {number:02}")).collect();
      cx.notify();
    })
  });
  stage.draw();
  stage
}

#[test]
fn it_closes_a_list_on_a_press_or_a_tab_elsewhere() {
  let mut stage = look(1200.0, 900.0);
  for (button, list) in LISTS {
    stage.click(button);
    assert!(stage.find(list.into()).is_some(), "{button}");
    stage.click(button);
    assert!(stage.find(list.into()).is_none(), "a second press on {button}");
    stage.click(button);
    let beside = stage.area(list).bottom_left() + point(px(-30.0), px(-4.0));
    stage.pointer(beside, false, true);
    stage.release(beside);
    stage.draw();
    assert!(stage.find(list.into()).is_none(), "a press beside {list}");
    stage.click(button);
    for _ in 0..60 {
      stage.press(&["tab"]);
      if stage.find(list.into()).is_none() {
        break;
      }
    }
    assert!(stage.find(list.into()).is_none(), "a tab out of {list}");
  }
}

#[test]
fn it_closes_the_list_alone_with_escape_and_gives_the_keyboard_to_its_button() {
  let mut stage = look(1200.0, 900.0);
  for (button, list) in LISTS {
    stage.click(button);
    stage.press(&["tab", "escape"]);
    assert!(stage.find(list.into()).is_none(), "{list}");
    assert!(stage.has_keyboard(button), "{button}");
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Options);
  }
}

#[test]
fn it_gives_the_keyboard_back_after_a_question() {
  for (name, palette) in [("dark", Palette::dark()), ("light", Palette::light())] {
    let mut cx = HeadlessAppContext::with_platform(
      current_platform(cfg!(not(windows))).text_system(),
      Arc::new(NoAssets),
      current_headless_renderer,
    );
    cx.update(crate::prepare);
    let options = WindowOptions {
      focus: false,
      show: false,
      window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds {
        origin: gpui_kit::Point::default(),
        size: size(px(600.0), px(300.0)),
      })),
      ..WindowOptions::default()
    };
    let opening = cx.update(|cx| {
      gpui_kit::open_window(options, cx, move |window, cx| {
        let words = cx.focus_handle().tab_index(0).tab_stop(true);
        window.focus(&words, cx);
        cx.new(|_| Asked {
          asking: None,
          palette,
          words,
        })
      })
    });
    cx.run_until_parked();
    let (window, page) = cx.foreground_executor().block_on(opening).unwrap();
    let draw = |cx: &mut HeadlessAppContext| {
      cx.run_until_parked();
      cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    };
    let holder = |cx: &mut HeadlessAppContext| {
      let held = |_, window: &mut Window, _: &mut gpui_kit::App| {
        ["words", "keep", "discard"]
          .into_iter()
          .find(|id| window.try_find(*id).is_some_and(|part| part.focused() == Some(true)))
      };
      cx.update_window(window, held).unwrap()
    };
    draw(&mut cx);
    assert_eq!(holder(&mut cx), Some("words"));
    // The same question may come twice before the answer.
    for _ in 0..2 {
      let ask = |_, window: &mut Window, cx: &mut gpui_kit::App| {
        page.update(cx, |page, cx| {
          let mut asking = page.asking.take().unwrap_or_else(|| Asking::new(cx));
          asking.ask(window, cx);
          page.asking = Some(asking);
          cx.notify();
        });
      };
      cx.update_window(window, ask).unwrap();
      draw(&mut cx);
      assert_eq!(holder(&mut cx), Some("keep"));
    }
    let asked = |_, window: &mut Window, _: &mut gpui_kit::App| window.find("question");
    let asked = cx.update_window(window, asked).unwrap();
    assert_eq!(asked.role(), Some(Role::AlertDialog));
    assert_eq!(
      asked.label(),
      Some("Discard what you wrote? Nothing in the file changes.")
    );
    if let Some(folder) = std::env::var_os("MAKO_SCREENSHOTS") {
      let image = cx.capture_screenshot(window).unwrap();
      let file = PathBuf::from(folder).join(format!("question-{name}.png"));
      image.save(file).unwrap();
    }
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
      .unwrap();
    draw(&mut cx);
    assert_eq!(holder(&mut cx), Some("words"));
  }
}

#[test]
fn it_keeps_each_list_in_the_smallest_window_at_each_text_size() {
  for scale in [0.85, 1.0, 1.5] {
    let mut stage = look(560.0, 400.0);
    stage.scale_text(scale);
    for (button, list) in LISTS {
      for (place, top) in [("top", 130.0), ("bottom", 340.0)] {
        for _ in 0..80 {
          if stage.has_keyboard(button) {
            break;
          }
          stage.press(&["tab"]);
        }
        stage.bring(button, top);
        stage.press(&["enter"]);
        let (area, part) = (stage.area(list), stage.area(button));
        assert!(
          area.left() >= px(8.0) && area.right() <= px(552.0) && area.top() >= px(8.0) && area.bottom() <= px(392.0),
          "{list} at the {place}, {scale}: {area:?} at {part:?}"
        );
        stage.save(&format!("layer-{list}-{place}-{scale}"));
        stage.press(&["escape"]);
        assert!(stage.find(list.into()).is_none(), "{list}");
        assert!(stage.has_keyboard(button), "{button}");
      }
    }
  }
}

#[test]
fn it_shows_each_list_as_drawn() {
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    let mut stage = look(1200.0, 900.0);
    stage.turn_theme(mode);
    for (button, list) in LISTS {
      stage.click(button);
      stage.press(&["down"]);
      stage.save(&format!("layer-{list}-{name}"));
      stage.press(&["escape"]);
    }
  }
}
