//! The theme that the settings name, and its file.

use pretty_assertions::assert_eq;

use super::*;
use crate::{
  palette::hex,
  themes::tests::{hold, waits},
};

const NORD: &str = "theme[main_bg]=\"#2e3440\"\ntheme[main_fg]=\"#eceff4\"\n";
const SETTINGS: &str = "theme_dark = 'nord'\ntheme_light = 'chalk'\nmode = 'dark'\n";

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

fn edit() -> Stage {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no edit", |stage| stage.shows("theme_dark-edit"));
  stage.click("theme_dark-edit");
  assert!(stage.is_typing());
  stage.press(&["ctrl-a"]);
  stage.write("#123456");
  stage
}

fn panel(stage: &mut Stage) -> u32 {
  stage.read(|mako| hex(mako.palette.panel))
}

/// Mako with these settings and files in its folder of themes.
fn stage(settings: &str, themes: &[(&str, &str)]) -> Stage {
  Stage::with_themes(settings, themes, hosts())
}

fn write(stage: &Stage, name: &str, source: &str) {
  std::fs::write(stage.folder.path().join("themes").join(name), source).unwrap();
}

#[test]
fn it_asks_before_replacing_a_broken_file() {
  let mut stage = edit();
  write(&stage, "nord.theme", "broken");
  stage.wait("no warning", |stage| {
    stage
      .label("theme-status")
      .is_some_and(|text| text.contains("cannot read it"))
  });
  stage.click("theme-save");
  assert!(!stage.shows("theme-theirs"));
  assert_eq!(stage.monitor.themes().source("nord").unwrap(), b"broken");
  stage.click("theme-mine");
  stage.wait("not saved", |stage| {
    stage.label("theme-status").as_deref() == Some("Saved.")
  });
  assert_eq!(
    stage.monitor.themes().read("nord").unwrap().color("main_bg"),
    Some(0x12_34_56)
  );
}

#[test]
fn it_asks_each_way_out_of_the_editor() {
  let mut stage = edit();
  stage.press(&["escape"]);
  for way in ["escape", "m", "q", "Quit", "close button", "close", "restart", "page"] {
    match way {
      "escape" => (),
      "m" | "q" => stage.press(&[way]),
      "page" => stage.open(Screen::Help),
      _ => stage.leave_app(way),
    }
    assert_eq!(
      stage.label("theme-status").as_deref(),
      Some("This theme is not saved"),
      "{way}"
    );
    stage.click("theme-keep");
  }
  let paused = stage.read(|mako| mako.paused);
  stage.press(&["space"]);
  assert_eq!(stage.read(|mako| mako.paused), !paused);
  assert_eq!(stage.label("theme-status").as_deref(), Some("Not saved yet"));
  stage.press(&["escape"]);
  stage.click("theme-discard");
  assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Options);
  assert_eq!(stage.monitor.themes().source("nord").unwrap(), NORD.as_bytes());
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
  stage.pointer(start + gpui_kit::point(px(150.0), px(6.0)), true, false);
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
  // The drag began 12 pixels from the press, so the tab is 138 pixels right of its place. This is in its left padding.
  let (left, scale) = stage
    .cx
    .update_window(stage.window, |_, window, _| {
      (window.find("GPU").bounds().left(), window.scale_factor())
    })
    .unwrap();
  let x = (f32::from(left) + 138.0 + 8.0) * scale;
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
fn it_copies_the_colors_seen_before_the_file_changed() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  let before = stage.read(|mako| mako.palette.colors());
  stage.click("theme_dark-copy");
  assert!(stage.is_typing());
  stage.capture("theme-copy");
  write(&stage, "nord.theme", "theme[main_bg]=\"#abcdef\"");
  stage.wait("no change", |stage| panel(stage) == 0xab_cd_ef);
  stage.click("make-copy");
  stage.wait("copy missing", |stage| stage.monitor.themes().read("my nord").is_ok());
  let copy = stage.monitor.themes().read("my nord").unwrap();
  assert_eq!(crate::palette::Palette::from_theme(&copy, true).colors(), before);
  assert_eq!(stage.monitor.settings().theme(true), "nord");
  stage.wait("editor missing", |stage| stage.shows("theme-back"));
  stage.click("theme-back");
  stage.click("theme_light");
  stage.wait("not listed", |stage| stage.shows("theme: my nord"));
}

#[test]
fn it_counts_the_pairs_in_each_copy_and_offers_a_fix() {
  for key in ["theme_dark-copy", "theme_light-copy"] {
    let mut stage = stage("", &[]);
    stage.open(Screen::Options);
    stage.turn_options(OptionsPage::Look);
    stage.click(key);
    stage.click("make-copy");
    stage.wait("no sample", |stage| stage.shows("theme-sample"));
    assert_eq!(
      stage.label("theme-contrast").as_deref(),
      Some("All colors can be told apart.")
    );
    if key == "theme_light-copy" {
      stage.press(&["ctrl-a"]);
      stage.write("#777777");
      assert!(stage.shows("warn-cpu_box"));
      stage.capture("theme-contrast");
      stage.click("fix-cpu_box");
      assert!(!stage.shows("warn-cpu_box"));
      assert!(stage.shows("warn-mako_good") && stage.shows("warn-mako_bad"));
      let count = stage.label("theme-contrast").unwrap();
      assert!(count.ends_with(" pairs are hard to tell apart."), "{count}");
      stage.click("theme-save");
      stage.wait("warnings blocked Save", |stage| {
        stage
          .label("theme-status")
          .is_some_and(|status| status.starts_with("Saved."))
      });
    }
  }
}

#[test]
fn it_creates_the_folder_and_reports_a_failure() {
  let mut stage = Stage::new(hosts());
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  let path = stage.folder.path().join("themes");
  stage.click("themes-open");
  stage.wait("folder missing", |_| path.is_dir());
  std::fs::remove_dir(&path).unwrap();
  std::fs::write(&path, "occupied").unwrap();
  stage.click("themes-open");
  stage.wait("no folder error", |stage| stage.shows("themes-error"));
}

#[test]
#[cfg(not(windows))]
fn it_draws_each_color_in_the_sample() {
  let colors: std::collections::BTreeMap<_, _> = crate::palette::Palette::dark()
    .colors()
    .iter()
    .enumerate()
    .map(|(i, (key, _))| (*key, 0x23_40_60 + 0x07_03_05 * i as u32))
    .collect();
  let mut stage = stage(SETTINGS, &[("nord.theme", &mako_config::new_theme(&colors))]);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no edit", |stage| stage.shows("theme_dark-edit"));
  stage.click("theme_dark-edit");
  stage.capture("theme-sample");
  let area = stage.area("theme-sample");
  let scale = stage
    .cx
    .update_window(stage.window, |_, window, _| window.scale_factor())
    .unwrap();
  let image = stage.cx.capture_screenshot(stage.window).unwrap();
  let mut missing = colors;
  let mut seen = std::collections::HashSet::new();
  for y in (f32::from(area.top()) * scale) as u32..(f32::from(area.bottom()) * scale) as u32 {
    for x in (f32::from(area.left()) * scale) as u32..(f32::from(area.right()) * scale) as u32 {
      let [r, g, b, _] = image.get_pixel(x, y).0;
      seen.insert(u32::from_be_bytes([0, r, g, b]));
    }
  }
  missing.retain(|_, color| !seen.contains(color));
  assert!(missing.is_empty(), "{missing:?}");
  stage.resize(560.0, 800.0);
  stage.press(&["escape"]);
  stage.click("theme_dark-edit");
  stage.press(&["ctrl-a"]);
  stage.write("#abcdef");
  stage.press(&["escape"]);
  stage.click("theme-keep");
  stage.press(&["end"]);
  stage.capture("theme-narrow");
  assert!(stage.area("theme-sample").right() <= px(560.0));
}

#[test]
fn it_edits_and_saves_the_panel_before_leaving() {
  let mut stage = edit();
  stage.capture("theme-editor");
  assert_eq!(panel(&mut stage), 0x2e_34_40);
  stage.click("back-main_bg");
  assert_eq!(stage.label("theme-status").as_deref(), Some("No changes"));
  stage.click("main_bg");
  stage.press(&["ctrl-a"]);
  stage.write("qmos");
  stage.click("theme-save");
  assert_eq!(
    stage.label("theme-status").as_deref(),
    Some("One color cannot be read yet.")
  );
  stage.press(&["ctrl-a"]);
  stage.write("#123456");
  stage.click("theme-back");
  stage.click("theme-save");
  stage.wait("still editing", |stage| stage.shows("theme_dark"));
  assert_eq!(panel(&mut stage), 0x12_34_56);
  assert_eq!(
    stage.monitor.themes().read("nord").unwrap().color("main_bg"),
    Some(0x12_34_56)
  );
}

#[test]
fn it_falls_back_while_a_theme_is_broken_or_gone() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  for source in ["theme[main_bg]=", "nothing"] {
    write(&stage, "nord.theme", source);
    stage.wait("the broken theme stayed", |stage| panel(stage) == 0x1d_35_3f);
    write(&stage, "nord.theme", NORD);
    stage.wait("the theme did not come back", |stage| panel(stage) == 0x2e_34_40);
  }
  std::fs::remove_file(stage.folder.path().join("themes/nord.theme")).unwrap();
  stage.wait("the theme that is gone stayed", |stage| panel(stage) == 0x1d_35_3f);
  let saved = std::fs::read_to_string(stage.folder.path().join("config.toml")).unwrap();
  assert_eq!(saved, SETTINGS);
}

#[test]
fn it_follows_an_unedited_file_and_restores_it_when_gone() {
  let mut stage = edit();
  stage.click("theme-discard");
  write(&stage, "nord.theme", &NORD.replace("#2e3440", "#123456"));
  stage.wait("no update", |stage| {
    stage
      .label("theme-status")
      .is_some_and(|text| text.contains("new colors"))
  });
  std::fs::remove_file(stage.folder.path().join("themes/nord.theme")).unwrap();
  stage.wait("not gone", |stage| {
    stage.label("theme-status").is_some_and(|text| text.contains("gone"))
  });
  stage.click("theme-save");
  stage.wait("not saved", |stage| {
    stage.label("theme-status").as_deref() == Some("Saved.")
  });
  assert_eq!(
    stage.monitor.themes().read("nord").unwrap().color("main_bg"),
    Some(0x12_34_56)
  );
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
fn it_keeps_a_file_changed_after_the_first_click() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no remove", |stage| stage.shows("theme_dark-remove"));
  stage.click("theme_dark-remove");
  stage.click("Mode: Light");
  assert_eq!(stage.label("theme_dark-remove").as_deref(), Some("Remove nord"));
  stage.click("theme_dark-remove");
  stage.open(Screen::Overview);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  assert_eq!(stage.label("theme_dark-remove").as_deref(), Some("Remove nord"));
  stage.click("theme_dark-remove");
  write(&stage, "nord.theme", "theme[main_bg]=\"#123456\"");
  stage.click("theme_dark-remove");
  stage.wait("no warning", |stage| {
    stage
      .label("theme_dark-warning")
      .is_some_and(|text| text.contains("changed"))
  });
  assert_eq!(
    stage.monitor.themes().read("nord").unwrap().color("main_bg"),
    Some(0x12_34_56)
  );
  assert_eq!(stage.monitor.settings().theme(true), "nord");
}

#[test]
fn it_keeps_a_theme_set_outside_mako() {
  const CHILD: &str = "MAKO_TEST_THEME_OPTIONS";
  if std::env::var_os(CHILD).is_none() {
    let name = std::thread::current().name().unwrap().to_owned();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
      .args(["--exact", &name])
      .env(CHILD, "1")
      .env("MAKO_THEME_DARK", "coal")
      .env("MAKO_THEME_LIGHT", "chalk")
      .output()
      .unwrap();
    assert!(
      child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
      "{child:?}"
    );
    return;
  }
  let mut stage = stage(SETTINGS, &[]);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  for key in ["theme_dark", "theme_light"] {
    stage.click(key);
    assert!(!stage.shows("theme-list"));
    assert!(
      stage
        .label(&format!("{key}-outside"))
        .unwrap()
        .contains(&key.to_uppercase())
    );
  }
}

#[test]
fn it_keeps_new_comments_and_unknown_names_on_save() {
  let mut stage = edit();
  let extra = "# a comment\ntheme[my_own]=\"#ffeecc\"\n";
  write(&stage, "nord.theme", &format!("{NORD}{extra}"));
  stage.click("theme-save");
  stage.wait("not saved", |stage| {
    stage.label("theme-status").as_deref() == Some("Saved.")
  });
  assert!(
    String::from_utf8(stage.monitor.themes().source("nord").unwrap())
      .unwrap()
      .contains(extra)
  );
  stage.wait("no new colors", |stage| panel(stage) == 0x12_34_56);
  assert!(!stage.shows("theme-mine"));
}

#[test]
fn it_keeps_the_copy_name_after_a_write_failure() {
  let mut stage = stage("", &[]);
  let path = stage.folder.path().join("themes/.mako-lock");
  std::fs::create_dir(&path).unwrap();
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.click("theme_dark-copy");
  stage.press(&["ctrl-a"]);
  stage.write("coal");
  stage.click("make-copy");
  stage.wait("no write failure", |stage| {
    stage
      .label("theme_dark-copy-error")
      .is_some_and(|text| text.contains("not made"))
  });
  std::fs::remove_dir(&path).unwrap();
  stage.click("make-copy");
  stage.wait("no copy", |stage| stage.monitor.themes().read("coal").is_ok());
}

#[test]
fn it_keeps_the_edit_after_a_write_error_or_conflict() {
  let mut stage = edit();
  let lock = stage.folder.path().join("themes/.mako-lock");
  std::fs::create_dir(&lock).unwrap();
  stage.click("theme-save");
  stage.wait("no error", |stage| {
    stage.label("theme-save").as_deref() == Some("Try again")
  });
  std::fs::remove_dir(lock).unwrap();
  let other = NORD.replace("#2e3440", "#eeeeee");
  write(&stage, "nord.theme", &other);
  stage.click("theme-save");
  stage.wait("no conflict", |stage| {
    stage
      .label("theme-status")
      .is_some_and(|status| status.contains("file changed"))
  });
  assert_eq!(stage.monitor.themes().source("nord").unwrap(), other.as_bytes());
  assert!(stage.shows("back-main_bg"));
}

#[test]
fn it_lists_changes_and_keeps_the_search_in_a_large_folder() {
  let mut stage = stage(SETTINGS, &[]);
  for index in 0..300 {
    write(&stage, &format!("theme-{index}.theme"), NORD);
  }
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.click("theme_dark");
  stage.wait("themes missing", |stage| stage.shows("theme: theme-299"));
  stage.click("theme-filter");
  stage.write("theme-299");
  assert!(!stage.shows("theme: theme-298"));
  let path = stage.folder.path().join("themes/theme-299.theme");
  std::fs::write(&path, "no color").unwrap();
  stage.wait("still valid", |stage| {
    stage
      .label("theme: theme-299")
      .is_some_and(|label| label.contains("Broken:"))
  });
  assert!(stage.is_typing());
  std::fs::remove_file(&path).unwrap();
  stage.wait("still in the list", |stage| !stage.shows("theme: theme-299"));
  write(&stage, "theme-299.theme", NORD);
  stage.wait("not back", |stage| stage.shows("theme: theme-299"));
  assert!(stage.is_typing());
  stage.press(&["escape"]);
  assert!(!stage.shows("theme-list"));
}

#[test]
fn it_names_the_missing_or_broken_choice() {
  let mut stage = stage(SETTINGS, &[("chalk.theme", "bad")]);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no reasons", |stage| {
    stage
      .label("theme_dark-warning")
      .is_some_and(|text| text.contains("gone from the folder"))
      && stage
        .label("theme_light-warning")
        .is_some_and(|text| text.contains("holds no color"))
  });
  stage.click("Mode: Light");
  assert_eq!(stage.monitor.settings().mode(), Mode::Light);
  assert_eq!(stage.monitor.settings().theme(false), "chalk");
}

#[test]
fn it_opens_in_its_own_colors_when_the_file_hangs() {
  hold(true);
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  assert_eq!(panel(&mut stage), 0x1d_35_3f);
  let before = waits();
  // Later looks do not hold up the window either.
  for _ in 0..100 {
    stage.cx.background_executor.advance_clock(Duration::from_millis(500));
    stage.draw();
  }
  assert_eq!(waits(), before);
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
fn it_picks_and_keeps_the_example_and_skips_a_broken_file() {
  let example = include_str!("../../../../docs/themes.md")
    .split("```text\n")
    .nth(1)
    .unwrap()
    .split("```")
    .next()
    .unwrap();
  let mut stage = stage(
    "mode = 'dark'",
    &[("harbor.theme", example), ("broken.theme", "nothing")],
  );
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.click("theme_dark");
  stage.wait("example missing", |stage| stage.shows("theme: harbor"));
  stage.capture("theme-choices");
  stage.click("theme: broken");
  assert_eq!(stage.monitor.settings().theme(true), "mako-dark");
  stage.click("theme: harbor");
  assert_eq!(stage.monitor.settings().theme(true), "harbor");
  assert_eq!(panel(&mut stage), 0x1d_35_3f);
  let settings = mako_config::File::new(Some(stage.folder.path().join("config.toml")))
    .unwrap()
    .load()
    .unwrap();
  assert_eq!(settings.theme(true), "harbor");
  assert_eq!(settings.theme(false), "mako-light");
  stage.click("theme_light");
  stage.click("theme: mako-dark");
  assert_eq!(stage.monitor.settings().theme(false), "mako-dark");
}

#[test]
fn it_reads_no_theme_when_the_settings_name_none() {
  // Files with the names of Mako's own count for nothing.
  let mut stage = stage("mode = 'dark'\n", &[("mako-dark.theme", NORD), ("nord.theme", NORD)]);
  assert_eq!(panel(&mut stage), 0x1d_35_3f);
  stage.turn_theme(Mode::Light);
  assert_eq!(panel(&mut stage), 0xf3_f8_f8);
}

#[test]
fn it_rechecks_the_file_before_keeping_mine() {
  let mut stage = edit();
  write(&stage, "nord.theme", &NORD.replace("#2e3440", "#543210"));
  stage.wait("no choice", |stage| stage.shows("theme-mine"));
  stage.capture("theme-conflict");
  assert!(stage.label("diff-main_bg").unwrap().contains("#543210"));
  stage.click("theme-continue");
  assert!(!stage.shows("theme-mine"));
  stage.click("theme-save");
  write(&stage, "nord.theme", &NORD.replace("#2e3440", "#132435"));
  stage.click("theme-mine");
  stage.wait("no second choice", |stage| {
    stage.label("diff-main_bg").is_some_and(|text| text.contains("#132435"))
  });
  stage.click("theme-theirs");
  assert!(!stage.shows("back-main_bg"));
  assert_eq!(
    stage.monitor.themes().read("nord").unwrap().color("main_bg"),
    Some(0x13_24_35)
  );
}

#[test]
fn it_refuses_a_taken_name_and_returns_to_copy_on_cancel() {
  let mut stage = stage("", &[("Coal.theme", NORD)]);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.click("theme_light-copy");
  stage.press(&["ctrl-a"]);
  stage.write("coal");
  stage.wait("missing refusal", |stage| {
    stage
      .label("theme_light-copy-error")
      .is_some_and(|text| text.contains("already"))
  });
  stage.click("cancel-copy");
  assert!(!stage.shows("make-copy"));
  stage.press(&["enter"]);
  assert!(stage.shows("make-copy"));
  stage.press(&["escape"]);
  assert!(!stage.shows("make-copy"));
}

#[test]
fn it_removes_a_shared_file_and_resets_both_choices() {
  let mut stage = stage("theme_dark='nord'\ntheme_light='nord'\n", &[("nord.theme", NORD)]);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no remove", |stage| stage.shows("theme_dark-remove"));
  stage.click("theme_dark-remove");
  assert!(
    stage
      .label("theme_dark-warning")
      .unwrap()
      .contains("dark and for light")
  );
  stage.capture("theme-remove");
  stage.click("theme_dark-remove");
  stage.wait("theme in use", |stage| {
    stage.monitor.settings().theme(true) == "mako-dark"
  });
  assert_eq!(stage.monitor.settings().theme(false), "mako-light");
  assert!(!stage.folder.path().join("themes/nord.theme").exists());
  stage.press(&["enter"]);
  assert!(stage.shows("theme-list"));
}

#[test]
fn it_reports_a_removed_file_when_settings_cannot_be_saved() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  stage.open(Screen::Options);
  stage.turn_options(OptionsPage::Look);
  stage.wait("no remove", |stage| stage.shows("theme_dark-remove"));
  stage.click("theme_dark-remove");
  std::fs::write(stage.folder.path().join("config.toml"), "theme_dark='other'\n").unwrap();
  stage.click("theme_dark-remove");
  stage.wait("no warning", |stage| {
    stage
      .label("theme_dark-warning")
      .is_some_and(|text| text.contains("gone from the folder"))
  });
  assert!(stage.read(|mako| mako.error.is_some()));
  assert_eq!(stage.monitor.settings().theme(true), "nord");
  assert_eq!(panel(&mut stage), hex(crate::palette::Palette::dark().panel));
}

#[test]
fn it_shows_the_theme_from_the_first_frame() {
  let mut stage = stage(SETTINGS, &[("nord.theme", NORD)]);
  assert_eq!(panel(&mut stage), 0x2e_34_40);
}

#[test]
fn it_waits_for_a_save_before_it_leaves() {
  for fails in [false, true] {
    let mut stage = edit();
    stage.click("theme-discard");
    std::fs::remove_file(stage.folder.path().join("themes/nord.theme")).unwrap();
    stage.wait("not gone", |stage| {
      stage.label("theme-status").is_some_and(|text| text.contains("gone"))
    });
    if fails {
      std::fs::create_dir(stage.folder.path().join("themes/.mako-lock")).unwrap();
    }
    let ways = stage.gone().len();
    stage.press_only("theme-save");
    let mako = stage.mako.clone();
    stage
      .cx
      .update_window(stage.window, |_, window, cx| {
        mako.update(cx, |mako, cx| mako.go(Screen::Options, window, cx));
      })
      .unwrap();
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Theme);
    if fails {
      stage.wait("no error", |stage| {
        stage.label("theme-save").as_deref() == Some("Try again")
      });
      assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Theme);
      assert_eq!(stage.gone().len(), ways);
    } else {
      stage.wait("still editing", |stage| {
        stage.read(|mako| mako.screen.clone()) == Screen::Options
      });
      assert_eq!(stage.gone().len(), ways + 1);
      assert_eq!(
        stage.monitor.themes().read("nord").unwrap().color("main_bg"),
        Some(0x2e_34_40)
      );
    }
  }
}
