#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]
#![cfg_attr(
  all(test, target_os = "macos"),
  expect(dead_code, reason = "the tests that use some helpers do not run on macOS")
)]

mod app;
mod chart;
mod chrome;
mod diagram;
mod fonts;
mod format;
mod icon;
mod leave;
mod logger;
mod long_page;
mod markdown;
mod motion;
mod news;
mod palette;
mod screens;
mod scroll;
mod secret_field;
mod slide;
mod themes;
mod tip;
mod ui;
mod updates;
mod widget;

use std::{borrow::Cow, path::PathBuf, sync::Arc};

use app::{Broken, Mako};
use clap::Parser;
use gpui_kit::{
  App, AppContext, Bounds, KeyBinding, Menu, MenuItem, TaskExt, TitlebarOptions, WindowBounds, WindowOptions, actions,
  component::Theme, px, size,
};
use image::RgbaImage;
use logger::Logger;
use mako_monitor::Monitor;
use updates::Updates;
use widget::TEXT_FONT;

/// The name of the window for the dock of Linux. The launcher in `assets/linux` has the same.
const APP_ID: &str = "dev.aaronmallen.mako";

actions!(mako, [Quit]);

/// Shows the CPU, GPU, memory, disk, network and load of every host in your home lab.
#[derive(Parser)]
#[command(version)]
struct Cli {
  /// The settings file to use in place of the default
  #[arg(long, value_name = "FILE")]
  config: Option<PathBuf>,
  /// Runs the watcher of these settings without a window. Mako starts it itself
  #[arg(hide = true, long)]
  watcher: bool,
}

/// Keeps the watcher of these settings running, and follows it.
fn follow_watcher(monitor: &Monitor, config: Option<PathBuf>) {
  let file = match mako_config::File::new(config) {
    Ok(file) => file,
    Err(error) => return log::error!("cannot start the watcher: {error}"),
  };
  // An AppImage is gone from its mount once Mako quits, so the watcher starts from the file itself.
  let program = std::env::var_os("APPIMAGE")
    .map(PathBuf::from)
    .map_or_else(std::env::current_exe, Ok);
  match (mako_monitor::daemon::folder(&file), program) {
    (Some(folder), Ok(program)) => monitor.follow_watcher(folder, mako_monitor::daemon::launcher(program, &file)),
    (None, _) => log::error!("cannot start the watcher: there is no state folder"),
    (_, Err(error)) => log::error!("cannot start the watcher: {error}"),
  }
}

fn main() {
  let cli = Cli::parse();
  if cli.watcher {
    run_watcher(cli.config);
    return;
  }
  // The log starts first, so that it holds what is wrong with the settings, which also set its level.
  if let Some(folder) = dir_spec::state_home()
    && let Err(error) = Logger::start(&folder.join("mako/mako.log"), log::LevelFilter::Warn)
  {
    eprintln!("mako: cannot write a log: {error}");
  }
  let monitor = Monitor::open(cli.config.clone(), None).map(Arc::new);
  if let Ok(monitor) = &monitor {
    log::set_max_level(monitor.settings().log_level());
  }
  if let Err(error) = &monitor {
    eprintln!("mako: {error}");
    log::error!("cannot start: {error}");
  }
  if let Ok(monitor) = &monitor {
    follow_watcher(monitor, cli.config.clone());
  }
  let restart_arguments = updates::restart_arguments(cli.config.as_deref());
  let updates = Updates::new(dir_spec::state_home().map(|folder| folder.join("mako")).as_deref());
  gpui_kit::application().run(move |cx| {
    prepare(cx);
    cx.set_restart_arguments(restart_arguments);
    #[cfg(target_os = "macos")]
    if monitor.is_err() {
      let _ = set_dock_icon(include_bytes!("../assets/icons/512x512.png"));
    }
    cx.bind_keys([
      KeyBinding::new("cmd-q", Quit, None),
      KeyBinding::new("ctrl-q", Quit, None),
    ]);
    cx.set_menus(vec![Menu::new("Mako").items([MenuItem::action("Quit Mako", Quit)])]);
    cx.on_window_closed(|cx, _| {
      if cx.windows().is_empty() {
        cx.quit();
      }
    })
    .detach();
    let options = WindowOptions {
      app_id: Some(APP_ID.into()),
      icon: cfg!(target_os = "linux")
        .then(|| window_icon(monitor.as_ref().ok().and_then(|monitor| monitor.settings().orb())))
        .flatten(),
      window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
        None,
        size(px(1360.0), px(960.0)),
        cx,
      ))),
      window_min_size: Some(size(px(560.0), px(400.0))),
      ..chrome::options()
    };
    match monitor {
      Ok(monitor) => gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| Mako::new(monitor, updates, window, cx))
      })
      .detach_and_log_err(cx),
      Err(error) => {
        cx.on_action(|_: &Quit, cx| cx.quit());
        let message = match error {
          mako_monitor::Error::AnotherWindow => {
            "Another Mako imports a setup right now. Wait a moment, then open Mako again.".into()
          }
          _ => error.to_string(),
        };
        // This window has no header, so the system draws its bar.
        let options = WindowOptions {
          app_owns_titlebar_drag: false,
          titlebar: Some(TitlebarOptions {
            title: Some("Mako".into()),
            ..TitlebarOptions::default()
          }),
          window_decorations: None,
          ..options
        };
        gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Broken::new(message))).detach_and_log_err(cx);
      }
    }
    cx.activate(true);
  });
}

/// Sets up the widget kit and the font. The theme names its font first, or the kit looks for a system font
/// and panics on a machine that has none it knows.
fn prepare(cx: &mut App) {
  let mut theme = Theme::default();
  theme.font_family = TEXT_FONT.into();
  theme.mono_font_family = TEXT_FONT.into();
  cx.set_global(theme);
  gpui_kit::init(cx);
  ui::menu::bind(cx);
  // Installing our font before init skips the kit's first choice of light and dark themes.
  let registry = gpui_kit::component::ThemeRegistry::global(cx);
  let dark = registry.default_dark_theme().clone();
  let light = registry.default_light_theme().clone();
  Theme::update(cx, |theme| {
    theme.dark_theme = dark;
    theme.light_theme = light;
    theme.font_family = TEXT_FONT.into();
    theme.mono_font_family = TEXT_FONT.into();
  });
  let weights = [
    &include_bytes!("../assets/fonts/Figtree-Regular.ttf")[..],
    &include_bytes!("../assets/fonts/Figtree-Medium.ttf")[..],
    &include_bytes!("../assets/fonts/Figtree-SemiBold.ttf")[..],
    &include_bytes!("../assets/fonts/Figtree-Bold.ttf")[..],
  ];
  if let Err(error) = cx.text_system().add_fonts(weights.map(Cow::Borrowed).to_vec()) {
    log::error!("cannot load the font: {error}");
  }
}

/// Runs the watcher until a Mako stops it, with a log of its own beside that of the window.
fn run_watcher(config: Option<PathBuf>) {
  let file = mako_config::File::new(config.clone()).ok();
  if let Some(folder) = file.as_ref().and_then(mako_monitor::daemon::folder)
    && let Err(error) = Logger::start(&folder.with_extension("log"), log::LevelFilter::Info)
  {
    eprintln!("mako: cannot write a log: {error}");
  }
  if let Err(error) = mako_monitor::daemon::run(config) {
    eprintln!("mako: the watcher cannot run: {error}");
    log::error!("the watcher cannot run: {error}");
    std::process::exit(1);
  }
}

/// Shows the orb without its tile in the Dock while Mako runs. macOS draws a gray tile behind such an icon in a bundle,
/// but not behind one that the app sets itself.
#[cfg(target_os = "macos")]
fn set_dock_icon(bytes: &[u8]) -> bool {
  use objc2::{AnyThread, MainThreadMarker};
  use objc2_app_kit::{NSApplication, NSImage};
  use objc2_foundation::NSData;

  let data = NSData::with_bytes(bytes);
  let (Some(main_thread), Some(image)) = (MainThreadMarker::new(), NSImage::initWithData(NSImage::alloc(), &data))
  else {
    log::error!("cannot read the Dock image or reach the main thread");
    return false;
  };
  // SAFETY: the image is not null, which is all that this asks for.
  unsafe { NSApplication::sharedApplication(main_thread).setApplicationIconImage(Some(&image)) };
  true
}

/// The icon for X11, which is the one system that takes it from the window itself.
fn window_icon(color: Option<mako_config::Gem>) -> Option<Arc<RgbaImage>> {
  let icon = icon::orb::picture(color, 128)
    .inspect_err(|error| log::error!("cannot read the icon: {error}"))
    .ok()?;
  Some(Arc::new(icon))
}

// gpui opens windows on macOS only from the main thread, which is not where tests run.
#[cfg(all(test, not(target_os = "macos")))]
mod tests;
