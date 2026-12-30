use pretty_assertions::assert_eq;

use super::*;

impl Stage {
  fn scale_text(&mut self, scale: f32) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.update(cx, |mako, cx| mako.set_text_scale(scale, window, cx));
      })
      .unwrap();
    self.draw();
  }
}

#[test]
fn it_restores_the_bounds_on_every_page() {
  let mut stage = Stage::new(hosts());
  for (screen, id) in [
    (Screen::Alerts, "alerts-title"),
    (Screen::Help, "whats-new"),
    (Screen::Host("nas-01".into()), "host-name"),
    (Screen::Lookup, "lookup-count"),
    (Screen::Options, "Mode: Dark"),
    (Screen::Overview, "chart-CPU"),
    (Screen::Servers, "color-nas-01"),
  ] {
    stage.open(screen);
    let bounds = |stage: &mut Stage| stage.find(id.into()).unwrap_or_else(|| panic!("{id}")).bounds();
    let before = bounds(&mut stage);
    stage.scale_text(1.5);
    stage.scale_text(1.0);
    assert_eq!(bounds(&mut stage), before, "{id}");
  }
}

#[test]
fn it_scales_a_line_and_keeps_buttons_at_least_as_tall() {
  let mut stage = Stage::new(hosts());
  stage.open(Screen::Help);
  for scale in [0.85_f32, 1.0, 1.15, 1.3, 1.5] {
    stage.scale_text(scale);
    stage.capture(&format!("text-{scale}"));
    for (id, expected) in [("whats-new", 19.5 * scale), ("pause", 44.0 * scale.max(1.0))] {
      let actual = f32::from(stage.find(id.into()).unwrap().bounds().size.height);
      assert!((actual - expected).abs() <= 1.0, "{id}: {actual} instead of {expected}");
    }
  }
}
