use pretty_assertions::assert_eq;

use super::*;

impl Stage {
  pub(super) fn fit_text(&mut self, name: &str, plain: bool, scale: f32) {
    self.choose_font(name, plain);
    self.scale_text(scale);
    self.cx.update(|cx| {
      self.mako.update(cx, |mako, cx| {
        mako.palette.face.custom = true;
        cx.notify();
      })
    });
    self.draw();
  }

  fn choose_font(&mut self, name: &str, plain_titles: bool) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.update(cx, |mako, cx| {
          mako.fonts.name = Some(name.to_owned().into());
          mako.fonts.plain_titles = plain_titles;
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
  stage.choose_font(missing, false);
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
fn it_keeps_choices_set_outside_mako() {
  const CHILD: &str = "MAKO_TEST_FONT_OPTIONS";
  if std::env::var_os(CHILD).is_none() {
    let name = std::thread::current().name().unwrap().to_owned();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
      .args(["--exact", &name])
      .env(CHILD, "1")
      .env("MAKO_FONT", "VT323")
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
  let mut stage = Stage::new(hosts());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  for key in ["font", "orb", "pixel_titles", "text_size"] {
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
  stage.click("Pixel titles: On");
  stage.click("Text size: 85%");
  assert_eq!(
    stage.read(|mako| (mako.text_scale, mako.palette.face.plain_titles)),
    (1.15, true)
  );
}

#[test]
fn it_keeps_the_name_of_a_missing_font() {
  let mut stage = Stage::with_themes(
    "font='No such font for Mako'\ntext_size='130%'\npixel_titles=false",
    &[],
    hosts(),
  );
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no warning", |stage| stage.shows("font-warning"));
  assert!(stage.label("font-warning").unwrap().contains("No such font for Mako"));
  assert_eq!(
    stage.read(|mako| (
      mako.text_scale,
      mako.palette.face.plain_titles,
      mako.palette.face.custom
    )),
    (1.3, true, false)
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
    stage.write("press start");
    stage.press(&["down", "enter"]);
  } else {
    stage.click("font-Press Start 2P");
  }
  assert_eq!(
    stage.monitor.settings().font().as_deref(),
    Some(crate::widget::PIXEL_FONT)
  );
  stage.click("Pixel titles: Off");
  for size in [85, 100, 115, 130, 150] {
    stage.click(SharedString::from(format!("Text size: {size}%")));
    assert_eq!(stage.monitor.settings().text_size().scale(), size as f32 / 100.0);
  }
  assert_eq!(
    stage.read(|mako| (
      mako.text_scale,
      mako.palette.face.plain_titles,
      mako.palette.face.custom
    )),
    (1.5, true, true)
  );
  stage.capture("font-wide");
}

#[test]
fn it_uses_a_second_family_and_plain_titles() {
  let mut stage = Stage::new(hosts());
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  stage.open(Screen::Help);
  let height = |stage: &mut Stage| f32::from(stage.find("whats-new".into()).unwrap().bounds().size.height);
  let pixel = height(&mut stage);
  stage.choose_font(crate::widget::PIXEL_FONT, false);
  assert!(stage.read(|mako| mako.palette.face.custom));
  assert_eq!(height(&mut stage), pixel);
  stage.choose_font(crate::widget::PIXEL_FONT, true);
  assert!((height(&mut stage) - pixel * 1.5 * 0.8).abs() <= 1.0);
  stage.capture("plain-titles");
}
