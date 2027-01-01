use pretty_assertions::assert_eq;

use super::*;

impl Stage {
  pub(super) fn fit_text(&mut self, name: &str, scale: f32) {
    self.choose_font(name);
    self.scale_text(scale);
    self.cx.update(|cx| {
      self.mako.update(cx, |mako, cx| {
        mako.palette.face.custom = name != TEXT_FONT;
        cx.notify();
      })
    });
    self.draw();
  }

  fn choose_font(&mut self, name: &str) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.update(cx, |mako, cx| {
          mako.fonts.name = Some(name.to_owned().into());
          mako.repaint(window, cx);
        });
      })
      .unwrap();
    self.draw();
  }
}

#[test]
fn it_draws_each_page_when_the_font_is_missing() {
  let mut stage = Stage::new(hosts());
  let missing = "No such font for Mako";
  stage.choose_font(missing);
  for screen in [
    Screen::Alerts,
    Screen::Help,
    Screen::Host("nas-01".into()),
    Screen::Lookup,
    Screen::Options,
    Screen::Overview,
    Screen::Servers,
  ] {
    stage.open(screen);
    assert!(!stage.read(|mako| mako.palette.face.custom));
    assert_eq!(stage.read(|mako| mako.fonts.name.clone()).as_deref(), Some(missing));
  }
}

#[test]
fn it_draws_only_the_visible_part_of_a_long_font_list() {
  let mut stage = Stage::new(hosts());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.fonts.families = (0..3000).map(|i| format!("Family {i:04}")).collect();
      cx.notify();
    })
  });
  stage.draw();
  stage.click("font");
  assert!(stage.shows("font-Family 0000"));
  assert!(!stage.shows("font-Family 2999"));
  stage.press(&["up"]);
  assert!(stage.shows("font-Family 2999"));
  stage.press(&["escape"]);
  assert!(!stage.shows("font-list"));
}

#[test]
fn it_gives_every_digit_one_width() {
  let mut stage = Stage::new(hosts());
  for weight in [
    gpui_kit::FontWeight::NORMAL,
    gpui_kit::FontWeight::MEDIUM,
    gpui_kit::FontWeight::SEMIBOLD,
    gpui_kit::FontWeight::BOLD,
  ] {
    let widths = stage
      .cx
      .update_window(stage.window, |_, window, _| {
        ('0'..='9')
          .map(|digit| {
            let font = gpui_kit::Font {
              weight,
              ..crate::fonts::Fonts::default().text_font(false)
            };
            crate::diagram::paint::shape(window.text_system(), &String::from(digit), font, 20.0).width
          })
          .collect::<Vec<_>>()
      })
      .unwrap();
    assert!(widths.iter().all(|width| *width == widths[0]), "{weight:?}: {widths:?}");
  }
}

#[test]
fn it_keeps_choices_set_outside_mako() {
  const CHILD: &str = "MAKO_TEST_FONT_OPTIONS";
  if std::env::var_os(CHILD).is_none() {
    let name = std::thread::current().name().unwrap().to_owned();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
      .args(["--exact", &name])
      .env(CHILD, "1")
      .env("MAKO_FONT", WIDE_FONT)
      .env("MAKO_ORB", "gold")
      .env("MAKO_TEXT_SIZE", "115%")
      .env("MAKO_PIXEL_TITLES", "false")
      .output()
      .unwrap();
    assert!(
      child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
      "{}",
      String::from_utf8_lossy(&child.stdout)
    );
    return;
  }
  // High enough for the sizes to show, also where the path of the themes takes more lines.
  let mut stage = Stage::with_size(1360.0, 1700.0, hosts());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  stage.capture("options-outside");
  for key in ["font", "orb", "text_size"] {
    assert!(
      stage
        .label(&format!("{key}-outside"))
        .unwrap()
        .contains(&key.to_uppercase())
    );
  }
  stage.click("font");
  assert!(!stage.shows("font-list"));
  stage.click("orb");
  assert!(!stage.shows("orb-Blue"));
  assert_eq!(stage.monitor.settings().orb(), Some(Gem::Gold));
  stage.click("Text size: 85%");
  assert_eq!(stage.read(|mako| mako.text_scale), 1.15);
}

#[test]
fn it_keeps_the_name_of_a_missing_font() {
  let mut stage = Stage::with_themes("font='No such font for Mako'\ntext_size='130%'", &[], hosts());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no warning", |stage| stage.shows("font-warning"));
  assert!(stage.label("font-warning").unwrap().contains("No such font for Mako"));
  assert!(
    stage
      .label("font-warning")
      .unwrap()
      .contains("Mako draws in Figtree until it is")
  );
  assert_eq!(
    stage.read(|mako| (mako.text_scale, mako.palette.face.custom)),
    (1.3, false)
  );
}

#[test]
fn it_picks_the_font_and_size_in_options() {
  let mut stage = Stage::new(hosts());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  stage.read(|mako| {
    let names = &mako.fonts.families;
    assert!(names.iter().all(|name| !name.starts_with('.')));
    assert!(
      names
        .windows(2)
        .all(|pair| pair[0].to_lowercase() < pair[1].to_lowercase())
    );
  });
  stage.click("font");
  assert!(stage.shows("font-list"));
  stage.capture("font-list");
  if stage.read(|mako| mako.fonts.families.len()) >= 9 {
    stage.write(&WIDE_FONT.to_lowercase());
    stage.press(&["down", "enter"]);
  } else {
    stage.click(SharedString::from(format!("font-{WIDE_FONT}")));
  }
  assert_eq!(stage.monitor.settings().font().as_deref(), Some(WIDE_FONT));
  for size in [85, 100, 115, 130, 150] {
    stage.click(SharedString::from(format!("Text size: {size}%")));
    assert_eq!(stage.monitor.settings().text_size().scale(), size as f32 / 100.0);
  }
  assert_eq!(
    stage.read(|mako| (mako.text_scale, mako.palette.face.custom)),
    (1.5, true)
  );
  stage.capture("font-wide");
}

#[test]
fn it_takes_the_old_font_for_its_own() {
  let mut stage = Stage::with_themes("font = 'VT323'\npixel_titles = false", &[], hosts());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  assert_eq!(stage.label("font").unwrap(), "Font: Figtree");
  assert!(!stage.shows("font-warning"));
  assert!(!stage.read(|mako| mako.palette.face.custom));
}

#[test]
fn it_uses_a_second_family_for_titles_too() {
  let mut stage = Stage::new(hosts());
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  stage.open(Screen::Help);
  let title = |stage: &mut Stage| stage.find("whats-new".into()).unwrap().bounds().size;
  let own = title(&mut stage);
  stage.choose_font(WIDE_FONT);
  assert!(stage.read(|mako| mako.palette.face.custom));
  let wide = title(&mut stage);
  assert_eq!(wide.height, own.height);
  assert!(wide.width > own.width * 1.2, "{wide:?} {own:?}");
  stage.capture("second-family");
}
