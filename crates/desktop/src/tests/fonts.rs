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
