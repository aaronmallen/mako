use gpui_kit::{Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestSupportExt, Window, div};
use pretty_assertions::assert_eq;

use super::*;
use crate::{palette::Palette, ui};

/// A button in a box that is narrower than its name.
struct Narrow;

impl Render for Narrow {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let name = "A name that is much longer than one line";
    let button = ui::button("long", name, &Palette::dark());
    let words = div().id("words").child(name).test_support();
    div().size_full().child(
      div()
        .flex()
        .w(px(200.0))
        .child(ui::wrapping(button, words, 1.0).test_support()),
    )
  }
}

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
    let mut stage = Stage::with_one_box(1360.0, 1600.0, hosts());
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
    for font in [WIDE_FONT, TEXT_FONT] {
      for scale in [0.85, 1.5] {
        stage.open(Screen::Overview);
        stage.fit_text(font, scale);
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
        stage.capture(&format!("overview-{width}-{font}-{scale}"));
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
            stage.capture(&format!("host-{width}-{font}-{scale}"));
            let height = f32::from(stage.area("host-name").size.height);
            let expected = 32.4 * scale;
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
    for font in [WIDE_FONT, TEXT_FONT] {
      for scale in [0.85, 1.5] {
        stage.fit_text(font, scale);
        for id in ["gem-Teal", "close-picker"] {
          let bounds = stage.area(id);
          assert!(
            bounds.left() >= px(24.0) && bounds.right() <= px(width - 24.0),
            "{id} {bounds:?}"
          );
        }
        stage.capture(&format!("picker-{width}-{font}-{scale}"));
      }
    }
  }
  stage.click("add-host");
  stage.click("TrueNAS API");
  stage.type_into("Password", "test input");
  for width in [560.0, 1360.0] {
    stage.resize(width, 3200.0);
    for font in [WIDE_FONT, TEXT_FONT] {
      stage.fit_text(font, 1.0);
      let normal = f32::from(stage.area("field Password").size.height);
      for scale in [0.85, 1.5] {
        stage.fit_text(font, scale);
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
        stage.capture(&format!("signin-{width}-{font}-{scale}"));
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
          (f32::from(bounds.size.height) - 32.4 * scale).abs() <= 1.0,
          "{bounds:?}"
        );
      })
      .unwrap();
  }
}

#[test]
fn it_fits_the_tabs_and_choices_with_both_faces() {
  use crate::chrome::Layout;
  let mut stage = Stage::with_size(560.0, 1200.0, Vec::new());
  stage.wait("no fonts", |stage| stage.read(|mako| !mako.fonts.families.is_empty()));
  for width in [560.0, 1360.0] {
    stage.resize(width, 1200.0);
    for font in [WIDE_FONT, TEXT_FONT] {
      for scale in [0.85, 1.0, 1.15, 1.3, 1.5] {
        stage.open(Screen::Options);
        stage.turn_options(OptionsPage::Look);
        stage.fit_text(font, scale);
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
          stage.capture(&format!("options-{width}-{font}"));
        }
        stage.open(Screen::Help);
        if scale == 1.5 {
          stage.capture(&format!("help-{width}-{font}"));
        }
        let height = f32::from(stage.area("whats-new").size.height);
        let expected = 23.4 * scale;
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
    for (id, expected) in [("whats-new", 23.4 * scale), ("pause", 44.0 * scale.max(1.0))] {
      let actual = f32::from(stage.find(id.into()).unwrap().bounds().size.height);
      assert!((actual - expected).abs() <= 1.0, "{id}: {actual} instead of {expected}");
    }
  }
}

#[test]
fn it_keeps_long_words_in_their_box() {
  let mut stage = Stage::with_size(560.0, 2600.0, hosts());
  stage.fit_text(WIDE_FONT, 1.5);
  let (words, graph) = (stage.area("latency-words"), stage.area("chart-Latency"));
  assert!(
    words.left() >= graph.left() && words.right() <= graph.right() && words.size.height > px(44.0),
    "{words:?} {graph:?}"
  );
  let options = WindowOptions {
    show: false,
    ..WindowOptions::default()
  };
  let opening = stage
    .cx
    .update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Narrow)));
  stage.cx.run_until_parked();
  let (window, _) = stage.cx.foreground_executor().block_on(opening).unwrap();
  stage.window = window;
  stage
    .cx
    .update_window(window, |_, window, cx| window.render_frame(cx))
    .unwrap();
  let (words, button) = (stage.area("words"), stage.area("long"));
  assert!(
    button.size.width <= px(200.0) && words.left() >= button.left() && words.right() <= button.right(),
    "{words:?} {button:?}"
  );
  assert!(button.size.height > px(44.0), "{button:?}");
}
