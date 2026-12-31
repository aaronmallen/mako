use pretty_assertions::assert_eq;

use super::*;

impl Stage {
  pub(super) fn scale_text(&mut self, scale: f32) {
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
fn it_drags_a_metric_at_both_text_sizes() {
  for scale in [0.85, 1.5] {
    let mut stage = Stage::with_size(1360.0, 1600.0, hosts());
    stage.scale_text(scale);
    stage.drag("GPU", "Right: CPU", "");
    assert_eq!(stage.monitor.settings().overview().rows()[0].len(), 2);
    let height = f32::from(stage.area("CPU").size.height);
    assert!((height - 50.0 * scale.max(1.0)).abs() <= 1.0, "{height}");
  }
}

#[test]
fn it_fits_graphs_and_live_panels_for_every_source() {
  let mut stage = Stage::with_size(1360.0, 1750.0, hosts());
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  for width in [560.0, 1360.0] {
    stage.resize(width, 1750.0);
    for (font, plain) in [(crate::widget::PIXEL_FONT, false), (crate::widget::TEXT_FONT, true)] {
      for scale in [0.85, 1.5] {
        stage.open(Screen::Overview);
        stage.fit_text(font, plain, scale);
        let check = |stage: &mut Stage, id: &str| {
          let bounds = stage.find(id.into()).unwrap_or_else(|| panic!("no {id}")).bounds();
          assert!(
            bounds.left() >= px(0.0) && bounds.right() <= px(width) && bounds.size.width > px(0.0),
            "{font} {width} {scale} {id}: {bounds:?}"
          );
        };
        for id in ["legend-nas-01", "CPU", "Memory", "Network", "chart-CPU"] {
          check(&mut stage, id);
        }
        stage.capture(&format!("overview-{width}-{plain}-{scale}"));
        for host in ["nas-01", "media-box", "workstation", "pi", "laptop"] {
          stage.open(Screen::Host(host.into()));
          check(&mut stage, "host-name");
          if host != "laptop" {
            for id in [
              "panel-Cpu",
              "panel-Storage",
              "chart-Cpu",
              "chart-Memory",
              "panel-Network",
            ] {
              check(&mut stage, id);
            }
          }
          if host == "nas-01" {
            stage.capture(&format!("host-{width}-{plain}-{scale}"));
            let height = f32::from(stage.area("host-name").size.height);
            let expected = 27.0 * scale * if plain { 1.2 } else { 1.0 };
            assert!((height - expected).abs() <= 1.0, "{height} wanted {expected}");
            stage.press(&["f"]);
            assert!(stage.is_typing());
            stage.write("media");
            stage.press(&["escape", "r"]);
            assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host(host.into()));
          }
        }
      }
    }
  }
}

#[test]
fn it_fits_the_server_form_and_color_picker() {
  let mut stage = Stage::with_size(1360.0, 3200.0, hosts());
  stage.press(&["s"]);
  stage.click("color-nas-01");
  for width in [560.0, 1360.0] {
    stage.resize(width, 3200.0);
    for (font, plain) in [(crate::widget::PIXEL_FONT, false), (crate::widget::TEXT_FONT, true)] {
      for scale in [0.85, 1.5] {
        stage.fit_text(font, plain, scale);
        for id in ["gem-Teal", "close-picker"] {
          let bounds = stage.area(id);
          assert!(
            bounds.left() >= px(24.0) && bounds.right() <= px(width - 24.0),
            "{id} {bounds:?}"
          );
        }
        stage.capture(&format!("picker-{width}-{plain}-{scale}"));
      }
    }
  }
  stage.click("add-host");
  stage.click("TrueNAS API");
  stage.type_into("Password", "test input");
  for width in [560.0, 1360.0] {
    stage.resize(width, 3200.0);
    for (font, plain) in [(crate::widget::PIXEL_FONT, false), (crate::widget::TEXT_FONT, true)] {
      stage.fit_text(font, plain, 1.0);
      let normal = f32::from(stage.area("field Password").size.height);
      for scale in [0.85, 1.5] {
        stage.fit_text(font, plain, scale);
        for id in [
          "TrueNAS API",
          "This machine",
          "form-gem-Teal",
          "save-host",
          "Paste a key",
          "field Name",
          "field Password",
        ] {
          let bounds = stage.area(id);
          assert!(
            bounds.left() >= px(24.0) && bounds.right() <= px(width - 24.0),
            "{id} {bounds:?}"
          );
        }
        let height = f32::from(stage.area("field Password").size.height);
        assert!((height - normal * scale).abs() <= 1.0, "{height} {normal}");
        let secret = stage.read(|mako| mako.servers.secret_named("Password")).unwrap();
        stage.cx.update(|cx| secret.read(cx).check_caret());
        stage.capture(&format!("signin-{width}-{plain}-{scale}"));
      }
    }
  }
}

#[test]
fn it_fits_the_start_error_in_a_small_window() {
  let mut stage = Stage::new(Vec::new());
  let options = WindowOptions {
    focus: false,
    show: false,
    window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds {
      origin: Default::default(),
      size: size(px(560.0), px(400.0)),
    })),
    ..Default::default()
  };
  let opening = stage.cx.update(|cx| {
    gpui_kit::open_window(options, cx, |_, cx| {
      cx.new(|_| crate::app::Broken::new("A long message. ".repeat(200)))
    })
  });
  stage.cx.run_until_parked();
  let (window, _) = stage.cx.foreground_executor().block_on(opening).unwrap();
  for scale in [0.85, 1.5] {
    stage.scale_text(scale);
    stage
      .cx
      .update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let bounds = window.find("start-title").bounds();
        assert!(bounds.right() <= px(560.0));
        assert!(
          (f32::from(bounds.size.height) - 27.0 * scale).abs() <= 1.0,
          "{bounds:?}"
        );
      })
      .unwrap();
  }
}

#[test]
fn it_fits_the_tabs_and_choices_with_both_faces() {
  use crate::{
    chrome::Layout,
    widget::{PIXEL_FONT, TEXT_FONT},
  };
  let mut stage = Stage::with_size(560.0, 1200.0, Vec::new());
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  for width in [560.0, 1360.0] {
    stage.resize(width, 1200.0);
    for (font, plain) in [(PIXEL_FONT, false), (TEXT_FONT, true)] {
      for scale in [0.85, 1.0, 1.15, 1.3, 1.5] {
        stage.open(Screen::Options);
        stage.turn_options(OptionsPage::Look);
        stage.fit_text(font, plain, scale);
        for layout in [
          Layout::Mac,
          Layout::Windows,
          Layout::Linux {
            left: [None; 3],
            right: [
              Some(gpui_kit::WindowButton::Close),
              Some(gpui_kit::WindowButton::Minimize),
              Some(gpui_kit::WindowButton::Maximize),
            ],
          },
        ] {
          stage.cx.update(|cx| {
            stage.mako.update(cx, |mako, cx| {
              mako.header_layout = Some(layout);
              cx.notify();
            })
          });
          stage.draw();
          for id in [
            "Overview",
            "Lookup",
            "Changes",
            "Alerts",
            "Servers",
            "Options",
            "Help",
            "pause",
            "update-chip",
            "redraw",
            "Mode: Light",
            "theme_dark",
          ] {
            let bounds = stage.area(id);
            assert!(
              bounds.left() >= px(0.0) && bounds.right() <= px(width),
              "{font} {scale} {layout:?} {id} {bounds:?}"
            );
          }
          let height = f32::from(stage.area("Overview").size.height);
          assert!((height - 44.0 * scale.max(1.0)).abs() <= 1.0, "{height}");
        }
        if scale == 1.5 {
          stage.capture(&format!("options-{width}-{plain}"));
        }
        stage.open(Screen::Help);
        if scale == 1.5 {
          stage.capture(&format!("help-{width}-{plain}"));
        }
        let height = f32::from(stage.area("whats-new").size.height);
        let expected = 19.5 * scale * if plain { 1.2 } else { 1.0 };
        assert!((height - expected).abs() <= 1.0, "{height} wanted {expected}");
      }
    }
  }
}

#[test]
fn it_restores_the_bounds_on_every_page() {
  let mut stage = Stage::new(hosts());
  stage.turn_options(OptionsPage::Look);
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
