//! The theme that the settings name, and its file.

use pretty_assertions::assert_eq;

use super::*;
use crate::{palette::hex, themes::tests::hold};

const NORD: &str = "theme[main_bg]=\"#2e3440\"\ntheme[main_fg]=\"#eceff4\"\n";
const SETTINGS: &str = "theme_dark = 'nord'\ntheme_light = 'chalk'\nmode = 'dark'\n";

/// Mako with these settings and files in its folder of themes.
fn stage(settings: &str, themes: &[(&str, &str)]) -> Stage {
  Stage::with_themes(settings, themes, hosts())
}

/// Turns the theme to one with this panel, and looks for what still has a color of the last one.
#[cfg(not(windows))]
fn assert_no_old_color(stage: &mut Stage, new: &str) {
  let colors =
    |stage: &mut Stage| stage.read(|mako| [mako.palette.ground, mako.palette.panel, mako.palette.wash].map(hex));
  let count = |stage: &mut Stage, color: u32| {
    let image = stage.cx.capture_screenshot(stage.window).unwrap();
    let [_, red, green, blue] = color.to_be_bytes();
    image
      .pixels()
      .filter(|pixel| pixel.0[..3] == [red, green, blue])
      .count()
  };
  let old = colors(stage);
  assert!(old.iter().all(|color| count(stage, *color) > 0), "{old:x?}");
  write(stage, "nord.theme", &NORD.replace("#2e3440", new));
  stage.wait("the theme did not change", |stage| colors(stage)[1] != old[1]);
  assert_eq!(old.map(|color| count(stage, color)), [0; 3], "{old:x?} are still there");
}

fn panel(stage: &mut Stage) -> u32 {
  stage.read(|mako| hex(mako.palette.panel))
}

fn write(stage: &Stage, name: &str, source: &str) {
  std::fs::write(stage.folder.path().join("themes").join(name), source).unwrap();
}

#[test]
#[cfg(not(windows))]
fn it_changes_the_ink_on_the_close_button_under_the_pointer() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  stage.cx.update(|cx| {
    stage.mako.update(cx, |mako, cx| {
      mako.header_layout = Some(crate::chrome::Layout::Windows);
      mako.palette.bad = mako.palette.text;
      cx.notify();
    })
  });
  stage.draw();
  let center = stage.center("window-close".into());
  stage.pointer(center, false, false);
  stage.draw();
  let scale = stage
    .cx
    .update_window(stage.window, |_, window, _| window.scale_factor())
    .unwrap();
  let image = stage.cx.capture_screenshot(stage.window).unwrap();
  let pixel = image.get_pixel(
    (f32::from(center.x) * scale) as u32,
    (f32::from(center.y) * scale) as u32,
  );
  assert_eq!(pixel.0[..3], panel(&mut stage).to_be_bytes()[1..]);
}

#[test]
#[cfg(not(windows))] // Windows cannot draw an image in a test.
fn it_colors_a_tab_that_is_dragged() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  let start = stage.center("GPU".into());
  stage.pointer(start, false, true);
  stage.pointer(start + gpui_kit::point(px(12.0), px(6.0)), true, false);
  stage.pointer(start + gpui_kit::point(px(60.0), px(6.0)), true, false);
  let before = stage.read(|mako| hex(mako.palette.wash));
  write(
    &stage,
    "nord.theme",
    "theme[main_bg]=\"#2e3440\"\ntheme[selected_bg]=\"#5e3440\"\n",
  );
  stage.wait("the theme did not change", |stage| {
    stage.read(|mako| hex(mako.palette.wash)) != before
  });
  let wash = stage.read(|mako| hex(mako.palette.wash));
  let image = stage.cx.capture_screenshot(stage.window).unwrap();
  // The drag began 12 pixels from the press, so the tab is 48 pixels right of its place. This is in its left padding.
  let (left, scale) = stage
    .cx
    .update_window(stage.window, |_, window, _| {
      (window.find("GPU").bounds().left(), window.scale_factor())
    })
    .unwrap();
  let x = (f32::from(left) + 48.0 + 8.0) * scale;
  let pixel = image.get_pixel(x as u32, (f32::from(start.y) * scale) as u32).0;
  let away = |color: u32| i32::from(pixel[0]).abs_diff((color >> 16) as i32);
  // The tab is a little see-through.
  assert!(away(wash) < 12 && away(before) > 12, "{pixel:?} {wash:x} {before:x}");
}

#[test]
#[cfg(not(windows))] // Windows cannot draw an image in a test.
fn it_colors_what_is_open() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  let closed = stage.cx.capture_screenshot(stage.window).unwrap();
  let count = stage.center("app-updates-nas-01".into());
  stage.pointer(count, false, false);
  stage.cx.background_executor.advance_clock(Duration::from_secs(1));
  stage.draw();
  assert_ne!(stage.cx.capture_screenshot(stage.window).unwrap(), closed, "no tooltip");
  assert_no_old_color(&mut stage, "#413529");

  stage.open(Screen::Servers);
  stage.click("color-nas-01");
  let closed = stage.cx.capture_screenshot(stage.window).unwrap();
  let picker = stage.read(|mako| mako.servers.picker()).unwrap();
  stage
    .cx
    .update_window(stage.window, |_, _, cx| {
      picker.update(cx, |picker, cx| picker.set_open(true, cx))
    })
    .unwrap();
  stage.draw();
  assert_ne!(stage.cx.capture_screenshot(stage.window).unwrap(), closed, "no picker");
  stage.capture("theme-picker");
  assert_no_old_color(&mut stage, "#294135");

  stage.click("close-picker");
  stage.click("add-host");
  stage.click("TrueNAS API");
  stage.click("Paste a key");
  stage.type_into("API key", "secret");
  assert!(stage.is_typing());
  stage.press(&["ctrl-a"]);
  assert_no_old_color(&mut stage, "#352941");
}

#[test]
fn it_falls_back_while_a_theme_is_broken_or_gone() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  for source in ["theme[main_bg]=", "nothing"] {
    write(&stage, "nord.theme", source);
    stage.wait("the broken theme stayed", |stage| panel(stage) == 0x16_26_28);
    write(&stage, "nord.theme", NORD);
    stage.wait("the theme did not come back", |stage| panel(stage) == 0x2e_34_40);
  }
  std::fs::remove_file(stage.folder.path().join("themes/nord.theme")).unwrap();
  stage.wait("the theme that is gone stayed", |stage| panel(stage) == 0x16_26_28);
  let saved = std::fs::read_to_string(stage.folder.path().join("config.toml")).unwrap();
  assert_eq!(saved, SETTINGS);
}

#[test]
fn it_follows_the_file_on_every_page_also_while_paused() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  let screens = [
    Screen::Alerts,
    Screen::Help,
    Screen::Host("atlas".into()),
    Screen::Lookup,
    Screen::Options,
    Screen::Overview,
    Screen::Servers,
  ];
  for (place, screen) in screens.into_iter().enumerate() {
    stage.open(screen);
    // Each one has the length of the last, and its time too.
    let path = stage.folder.path().join("themes/nord.theme");
    let changed = std::fs::metadata(&path).unwrap().modified().unwrap();
    let source = NORD.replace("#2e3440", &format!("#2e344{}", place + 1));
    std::fs::write(&path, source).unwrap();
    std::fs::File::options()
      .write(true)
      .open(&path)
      .unwrap()
      .set_modified(changed)
      .unwrap();
    // Each look here comes 20 milliseconds after the one before.
    let mut looks = 0;
    stage.wait("the change does not show", |stage| {
      looks += 1;
      panel(stage) == 0x2e_34_41 + place as u32
    });
    assert!(looks < 100, "it took {looks} looks");
  }
}

#[test]
fn it_follows_the_mode() {
  let mut stage = stage(
    SETTINGS,
    &[("nord.theme", NORD), ("chalk.theme", "theme[main_bg]=\"#f8f8f0\"\n")],
  );
  assert_eq!(panel(&mut stage), 0x2e_34_40);
  stage.turn_theme(Mode::Light);
  stage.wait("the light theme does not show", |stage| panel(stage) == 0xf8_f8_f0);
  stage.turn_theme(Mode::Dark);
  assert_eq!(panel(&mut stage), 0x2e_34_40);
}

#[test]
fn it_gives_the_colors_to_the_widget_kit() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  let popover = stage.cx.update(|cx| gpui_kit::component::Theme::global(cx).popover);
  assert_eq!(hex(popover.to_rgb()), 0x2e_34_40);
  assert!(stage.cx.update(|cx| gpui_kit::component::Theme::global(cx).is_dark()));
  stage.turn_theme(Mode::Light);
  assert!(!stage.cx.update(|cx| gpui_kit::component::Theme::global(cx).is_dark()));
}

#[test]
fn it_opens_in_its_own_colors_when_the_file_hangs() {
  hold(true);
  let start = std::time::Instant::now();
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  assert_eq!(panel(&mut stage), 0x16_26_28);
  // Later looks do not hold up the window either.
  for _ in 0..100 {
    stage.cx.background_executor.advance_clock(Duration::from_millis(500));
    stage.draw();
  }
  assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
  // The settings name another one meanwhile, so the answer about the first counts for nothing.
  write(&stage, "coal.theme", "theme[main_bg]=\"#111111\"\n");
  let mako = stage.mako.clone();
  stage
    .cx
    .update_window(stage.window, |_, window, cx| {
      mako.update(cx, |mako, cx| {
        mako.change_settings(|settings| settings.with_theme_dark(Some("coal".into())), window, cx);
      });
    })
    .unwrap();
  hold(false);
  stage.wait("the theme does not show", |stage| {
    let shown = panel(stage);
    assert_ne!(shown, 0x2e_34_40);
    shown == 0x11_11_11
  });
}

#[test]
fn it_reads_no_theme_when_the_settings_name_none() {
  // Files with the names of Mako's own count for nothing.
  let mut stage = stage("mode = 'dark'\n", &[("mako-dark.theme", NORD), ("nord.theme", NORD)]);
  assert_eq!(panel(&mut stage), 0x16_26_28);
  stage.turn_theme(Mode::Light);
  assert_eq!(panel(&mut stage), 0xff_fa_f0);
}

#[test]
fn it_shows_the_theme_from_the_first_frame() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  assert_eq!(panel(&mut stage), 0x2e_34_40);
}
