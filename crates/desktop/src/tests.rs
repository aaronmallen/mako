use std::{
  collections::HashMap,
  path::PathBuf,
  sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
  },
  task::Waker,
  time::Duration,
};

use gpui_kit::{
  AnyWindowHandle, AppContext, AssetSource, Entity, Focusable, HeadlessAppContext, SharedString, WindowBounds,
  WindowOptions,
  platform::{current_headless_renderer, current_platform},
  px, size,
  test::{ElementSnapshot, TestWindowExt},
};
use mako_config::{Clock, DiskScale, Gem, Host, Keyring, Mode, NetworkScale, NetworkUnits, SourceType};
use mako_model::{App, AppState, CacheType, Cause, DiskUse, Gpu, Interface, Memory, Process, Snapshot, Tasks, Volume};
use mako_monitor::{HostState, LeftKey, Monitor};
use mako_sources::{Event, Stop};
#[cfg(target_os = "linux")]
use mako_stand_in::{Fault, Releases};
use zeroize::Zeroizing;

use super::*;
use crate::{
  fonts::TEXT_FONT,
  leave::Way,
  screens::{Screen, options::Page as OptionsPage},
  secret_field::SecretField,
};

/// The layout that Mako started with before each graph had its own box.
const ONE_BOX: &str = "graphs = [[['cpu', 'gpu', 'memory', 'disk', 'network', 'latency', 'load']]]\n";

struct NoAssets;

impl AssetSource for NoAssets {
  fn list(&self, _: &str) -> gpui_kit::Result<Vec<SharedString>> {
    Ok(Vec::new())
  }

  fn load(&self, _: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
    Ok(None)
  }
}

/// A keyring that lasts as long as its test.
#[derive(Default)]
struct Shelf {
  is_locked: AtomicBool,
  /// The key of this Mako, which a test can damage.
  own_key: Mutex<Option<String>>,
  tokens: Mutex<HashMap<String, String>>,
}

impl Shelf {
  fn check(&self) -> Result<(), mako_config::Error> {
    if self.is_locked.load(Ordering::SeqCst) {
      return Err(mako_config::Error::Invalid("the keyring is locked".into()));
    }
    Ok(())
  }
}

impl Keyring for Shelf {
  fn delete(&self, host: &Host) -> Result<(), mako_config::Error> {
    self.check()?;
    self
      .tokens
      .lock()
      .unwrap()
      .remove(&format!("{} {}", host.name(), host.address()));
    Ok(())
  }

  fn load(&self, host: &Host) -> Result<Option<Zeroizing<String>>, mako_config::Error> {
    self.check()?;
    let tokens = self.tokens.lock().unwrap();
    Ok(
      tokens
        .get(&format!("{} {}", host.name(), host.address()))
        .cloned()
        .map(Zeroizing::new),
    )
  }

  fn load_key(&self) -> Result<Option<Zeroizing<String>>, mako_config::Error> {
    self.check()?;
    Ok(self.own_key.lock().unwrap().clone().map(Zeroizing::new))
  }

  fn lock_path(&self) -> Option<std::path::PathBuf> {
    None
  }

  fn save(&self, host: &Host, token: &str) -> Result<(), mako_config::Error> {
    self.check()?;
    let entry = format!("{} {}", host.name(), host.address());
    self.tokens.lock().unwrap().insert(entry, token.to_owned());
    Ok(())
  }

  fn save_key(&self, text: &str) -> Result<(), mako_config::Error> {
    self.check()?;
    *self.own_key.lock().unwrap() = Some(text.into());
    Ok(())
  }
}

/// How long a test waits for what is sure to come. It only ends a test that hangs.
const HANG: Duration = Duration::from_secs(120);
/// How often a test looks after each change. With `STEP`, that is long enough for every timer that asks for news.
const LOOKS: usize = 60;
/// How far the clock of a test goes on with each look at what it waits for.
const STEP: Duration = Duration::from_millis(50);
/// A font with very wide letters. What holds it holds any font that a user picks.
const WIDE_FONT: &str = "Press Start 2P";

/// Wakes the thread of a test.
struct Unpark(std::thread::Thread);

impl std::task::Wake for Unpark {
  fn wake(self: Arc<Self>) {
    self.0.unpark();
  }
}

/// Mako in an offscreen window, with hosts made up for the test.
struct Stage {
  cx: HeadlessAppContext,
  folder: tempfile::TempDir,
  keyring: Arc<Shelf>,
  mako: Entity<Mako>,
  monitor: Arc<Monitor>,
  window: AnyWindowHandle,
}

impl Stage {
  fn new(hosts: Vec<HostState>) -> Self {
    Self::with_size(1360.0, 1330.0, hosts)
  }

  /// Mako with the settings and the history in this folder.
  fn with_folder(
    folder: tempfile::TempDir,
    size: gpui_kit::Size<gpui_kit::Pixels>,
    hosts: Vec<HostState>,
    updates: Updates,
  ) -> Self {
    let keyring: Arc<Shelf> = Arc::default();
    let monitor = Monitor::open_with(
      Some(folder.path().join("config.toml")),
      Some(folder.path().join("history.db")),
      keyring.clone(),
    );
    let monitor = Arc::new(monitor.unwrap());
    let mut cx = HeadlessAppContext::with_platform(
      // Headless Windows measures no text, so the test takes the text system of a full platform and opens no window.
      Arc::new(drawn_names::Recorder(
        current_platform(cfg!(not(windows))).text_system(),
      )),
      Arc::new(NoAssets),
      current_headless_renderer,
    );
    cx.update(crate::prepare);
    let wide = include_bytes!("../tests-data/PressStart2P-Regular.ttf");
    let wide = cx.update(|cx| cx.text_system().add_fonts(vec![std::borrow::Cow::Borrowed(&wide[..])]));
    wide.unwrap();
    let options = WindowOptions {
      focus: false,
      show: false,
      window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds {
        origin: gpui_kit::Point::default(),
        size,
      })),
      ..WindowOptions::default()
    };
    let shared = monitor.clone();
    let opening = cx.update(|cx| {
      gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| Mako::new(shared, updates, window, cx))
      })
    });
    cx.run_until_parked();
    let (window, mako) = cx.foreground_executor().block_on(opening).unwrap();
    cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.captured_at = mako_model::now();
        mako.hosts = hosts;
        mako.paused = true;
        cx.notify();
      });
    });
    let mut stage = Self {
      cx,
      folder,
      keyring,
      mako,
      monitor,
      window,
    };
    stage.draw();
    stage
  }

  /// Mako with all graphs as tabs of one box, as it started before each had its own.
  fn with_one_box(width: f32, height: f32, hosts: Vec<HostState>) -> Self {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("config.toml"), ONE_BOX).unwrap();
    Self::with_folder(folder, size(px(width), px(height)), hosts, Updates::off())
  }

  fn with_size(width: f32, height: f32, hosts: Vec<HostState>) -> Self {
    Self::with_updates(size(px(width), px(height)), hosts, Updates::off())
  }

  /// Mako with these settings, and with these files in its folder of themes.
  fn with_themes(settings: &str, themes: &[(&str, &str)], hosts: Vec<HostState>) -> Self {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("config.toml"), settings).unwrap();
    std::fs::create_dir(folder.path().join("themes")).unwrap();
    for (name, source) in themes {
      std::fs::write(folder.path().join("themes").join(name), source).unwrap();
    }
    Self::with_folder(folder, size(px(1360.0), px(1330.0)), hosts, Updates::off())
  }

  fn with_updates(size: gpui_kit::Size<gpui_kit::Pixels>, hosts: Vec<HostState>, updates: Updates) -> Self {
    Self::with_folder(tempfile::tempdir().unwrap(), size, hosts, updates)
  }

  /// Saves the last frame as it is, and lets no waiting work go on.
  fn capture(&mut self, name: &str) {
    if let Some(folder) = std::env::var_os("MAKO_SCREENSHOTS") {
      let image = self.cx.capture_screenshot(self.window).unwrap();
      image.save(PathBuf::from(folder).join(format!("{name}.png"))).unwrap();
    }
  }

  fn center(&mut self, id: SharedString) -> gpui_kit::Point<gpui_kit::Pixels> {
    self
      .cx
      .update_window(self.window, |_, window, _| window.find(id).bounds().center())
      .unwrap()
  }

  fn change_host(&mut self, index: usize, event: &Event) {
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.hosts[index].apply(event);
        cx.notify();
      });
    });
    self.draw();
  }

  fn click(&mut self, id: impl Into<gpui_kit::ElementId>) {
    let id = id.into();
    self
      .cx
      .update_window(self.window, |_, window, cx| window.click(id, cx))
      .unwrap();
    self.draw();
  }

  /// Clicks and draws, and lets nothing in that came from another thread since.
  fn click_before_news(&mut self, id: &'static str) {
    self
      .cx
      .update_window(self.window, |_, window, cx| window.click(id, cx))
      .unwrap();
    self
      .cx
      .update_window(self.window, |_, window, cx| window.render_frame(cx))
      .unwrap();
  }

  /// Drags one element onto another with the mouse, by way of where the pointer is halfway.
  fn drag(&mut self, from: &'static str, to: &str, shot: &str) {
    let to = SharedString::from(to.to_owned());
    let start = self.center(from.into());
    self.pointer(start, false, true);
    // What a drag can land on shows up only once it starts.
    self.pointer(start + gpui_kit::point(px(12.0), px(6.0)), true, false);
    let end = self.center(to) + gpui_kit::point(px(9.0), px(0.0));
    self.pointer(end, true, false);
    self.pointer(end, true, false);
    if !shot.is_empty() {
      self.save(shot);
    }
    self.release(end);
  }

  fn draw(&mut self) {
    self.cx.run_until_parked();
    self
      .cx
      .update_window(self.window, |_, window, cx| window.render_frame(cx))
      .unwrap();
  }

  fn find(&mut self, id: String) -> Option<ElementSnapshot> {
    self
      .cx
      .update_window(self.window, |_, window, _| window.try_find(SharedString::from(id)))
      .unwrap()
  }

  /// The ways that Mako went so far.
  fn gone(&mut self) -> Vec<&'static str> {
    self.read(|mako| mako.gone.clone())
  }

  fn is_typing(&mut self) -> bool {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| mako.read(cx).is_typing(window, cx))
      .unwrap()
  }

  fn label(&mut self, id: &str) -> Option<String> {
    self
      .find(id.to_owned())
      .and_then(|element| element.label().map(ToOwned::to_owned))
  }

  /// Tries to leave the app this way, as the system or the user would.
  fn leave_app(&mut self, way: &str) {
    if way == "Quit" {
      self.cx.update(|cx| cx.dispatch_action(&crate::Quit));
    } else {
      let mako = self.mako.clone();
      self
        .cx
        .update_window(self.window, |_, window, cx| {
          mako.update(cx, |mako, cx| match way {
            "import" => mako.leave(Way::Import, window, cx),
            "restart" => mako.leave(Way::Restart, window, cx),
            "close button" => mako.leave(Way::CloseWindow, window, cx),
            _ => {
              if mako.may_close(window, cx) {
                mako.gone.push("close");
              }
            }
          });
        })
        .unwrap();
    }
    // The window is gone once it closed.
    if self.gone().last() != Some(&"close") {
      self.draw();
    }
  }

  fn open(&mut self, screen: Screen) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.update(cx, |mako, cx| mako.go(screen, window, cx));
      })
      .unwrap();
    self.draw();
  }

  /// Moves the pointer, or presses the left button where it is.
  fn pointer(&mut self, position: gpui_kit::Point<gpui_kit::Pixels>, is_down: bool, presses: bool) {
    let button = gpui_kit::MouseButton::Left;
    self.send(gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
      position,
      pressed_button: is_down.then_some(button),
      ..Default::default()
    }));
    if presses {
      self.send(gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
        button,
        click_count: 1,
        position,
        ..Default::default()
      }));
    }
  }

  fn press(&mut self, keys: &[&str]) {
    for key in keys {
      self
        .cx
        .update_window(self.window, |_, window, cx| window.press(key, cx))
        .unwrap();
      self.draw();
    }
  }

  /// Presses a button, and shows the next frame without waiting for the work that starts.
  fn press_only(&mut self, id: impl Into<gpui_kit::ElementId>) {
    let id = id.into();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        window.click(id, cx);
        window.render_frame(cx);
      })
      .unwrap();
  }

  fn read<T>(&mut self, read: impl FnOnce(&Mako) -> T) -> T {
    let mako = self.mako.clone();
    self.cx.update(|cx| read(mako.read(cx)))
  }

  fn release(&mut self, position: gpui_kit::Point<gpui_kit::Pixels>) {
    self.send(gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
      button: gpui_kit::MouseButton::Left,
      click_count: 1,
      position,
      ..Default::default()
    }));
  }

  /// Gives the window another size.
  fn resize(&mut self, width: f32, height: f32) {
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        window.resize(size(px(width), px(height)));
        window.bounds_changed(cx);
      })
      .unwrap();
    self.draw();
  }

  /// Saves what the window shows when `MAKO_SCREENSHOTS` names a folder.
  fn save(&mut self, name: &str) {
    self.draw();
    self.capture(name);
  }

  fn send(&mut self, event: gpui_kit::PlatformInput) {
    self
      .cx
      .update_window(self.window, |_, window, cx| window.dispatch_event(event, cx))
      .unwrap();
    self.draw();
  }

  fn shows(&mut self, id: &'static str) -> bool {
    self
      .cx
      .update_window(self.window, |_, window, _| window.try_find(id).is_some())
      .unwrap()
  }

  fn turn_theme(&mut self, mode: Mode) {
    let mako = self.mako.clone();
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        mako.update(cx, |mako, cx| {
          mako.change_settings(|settings| settings.with_mode(mode), window, cx)
        });
      })
      .unwrap();
    self.draw();
  }

  /// Turns the wheel over this place. A negative distance goes down.
  fn turn_wheel(&mut self, position: gpui_kit::Point<gpui_kit::Pixels>, distance: f32) {
    self.pointer(position, false, false);
    self.send(gpui_kit::PlatformInput::Scroll(gpui_kit::ScrollEvent {
      delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.0), px(distance))),
      position,
      ..Default::default()
    }));
  }

  /// Types into a field of the form for a host, over what it had.
  fn type_into(&mut self, label: &str, text: &str) {
    let secret = self.read(|mako| mako.servers.secret_named(label));
    let input = secret
      .is_none()
      .then(|| self.read(|mako| mako.servers.field_named(label)));
    self
      .cx
      .update_window(self.window, |_, window, cx| {
        if let Some(input) = input {
          input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
          });
        }
        if let Some(secret) = secret {
          secret.update(cx, SecretField::clear);
          window.focus(&secret.focus_handle(cx), cx);
        }
      })
      .unwrap();
    self.draw();
    self.write(text);
  }

  /// Opens a tab of Options.
  fn turn_options(&mut self, page: OptionsPage) {
    let mako = self.mako.clone();
    self.cx.update(|cx| {
      mako.update(cx, |mako, cx| {
        mako.options.tabs.open(page);
        cx.notify();
      });
    });
    self.draw();
  }

  /// Draws until this is so.
  fn wait(&mut self, why: &str, mut is_so: impl FnMut(&mut Self) -> bool) {
    let begun = std::time::Instant::now();
    let mut changes = mako_monitor::changes();
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    if is_so(self) {
      return;
    }
    loop {
      changes.borrow_and_update();
      // The timers of the app follow a clock of the test, with the same steps on a busy computer.
      for _ in 0..LOOKS {
        self.cx.background_executor.advance_clock(STEP);
        self.draw();
        if is_so(self) {
          return;
        }
      }
      // The draws woke this thread too. Whatever another thread sent before this is in the queue that `tick` looks at.
      std::thread::park_timeout(Duration::ZERO);
      if self.cx.background_executor.tick() {
        continue;
      }
      let left = HANG.saturating_sub(begun.elapsed());
      assert!(!left.is_zero(), "{why}");
      // GPUI wakes this thread when a thread of the app is done, and the waker does when a monitor changes.
      let mut change = std::pin::pin!(changes.changed());
      if change
        .as_mut()
        .poll(&mut std::task::Context::from_waker(&waker))
        .is_pending()
      {
        std::thread::park_timeout(left);
      }
    }
  }

  /// Draws until the names of the saved hosts, in order, are these.
  fn wait_for_hosts(&mut self, names: &[&str]) {
    self.cx.allow_parking();
    self.wait(&format!("the hosts are not {names:?}"), |stage| {
      stage.read(|mako| mako.hosts.iter().map(|host| host.host().name()).eq(names))
    });
  }

  /// Draws until the status line under Updates starts with this.
  fn wait_for_update(&mut self, status: &str) {
    self.cx.allow_parking();
    self.wait(&format!("the status is not {status:?}"), |stage| {
      let mako = stage.mako.clone();
      let shown = stage
        .cx
        .update(|cx| mako.update(cx, |mako, cx| mako.update_status(cx).1));
      shown.starts_with(status)
    });
  }

  fn write(&mut self, text: &str) {
    self
      .cx
      .update_window(self.window, |_, window, cx| window.input(text, cx))
      .unwrap();
    self.draw();
  }
}

fn host(name: &str, source: SourceType, color: Gem, base: f64, snapshot: &Snapshot) -> HostState {
  let address = format!("{name}.lan");
  let host = Host::new(name, &address, source)
    .unwrap()
    .with_color(color)
    .with_description("Main storage. Media, photos and file shares live here.".into());
  let mut state = HostState::new(host, None, Vec::new());
  state.apply(&Event::Connected("agent 0.1.0 · pushes every 1s".into()));
  let now = mako_model::now();
  for second in 0..=120 {
    let wave = (f64::from(second) * 0.13 + base).sin() * 9.0 + (f64::from(second) * 0.71).cos() * 3.0;
    let interfaces = snapshot
      .interfaces()
      .iter()
      .map(|interface| {
        Interface::new(
          interface.name(),
          interface.download() * (1.0 + wave / 40.0),
          interface.upload() * (1.0 - wave / 40.0),
        )
      })
      .collect();
    let snapshot = snapshot
      .clone()
      .with_at(now - i64::from(120 - second) * 1000)
      .with_cpu((base + wave).clamp(1.0, 100.0))
      .with_interfaces(interfaces);
    state.apply(&Event::Snapshot(Box::new(snapshot)));
  }
  state
}

fn hosts() -> Vec<HostState> {
  const GIB: u64 = 1024 * 1024 * 1024;
  let memory = Memory::default()
    .with_cached(14 * GIB)
    .with_swap_total(8 * GIB)
    .with_swap_used(GIB / 5)
    .with_total(64 * GIB)
    .with_used(38 * GIB);
  let base = Snapshot::default()
    .with_core_count(16)
    .with_cores((0..16).map(|core| f64::from(core * 6 % 97)).collect())
    .with_cpu_temperature(Some(55.0))
    .with_disk_read(Some(34e6))
    .with_disk_write(Some(13e6))
    .with_interfaces(vec![
      Interface::new("eno1", 34e6, 8e6),
      Interface::new("eno2", 5e6, 1e6),
    ])
    .with_load(Some([2.4, 2.21, 2.04]))
    .with_memory(memory)
    .with_uptime(41 * 86_400 + 6 * 3600)
    .with_volumes(vec![
      Volume::new("tank", 28 * 1024 * GIB, 48 * 1024 * GIB),
      Volume::new("fast", 450 * GIB, 2048 * GIB),
    ]);
  let app = |name: &str, state, cpu, version: &str| {
    App::default()
      .with_cpu(cpu)
      .with_memory(2 * GIB)
      .with_name(name.into())
      .with_state(state)
      .with_version(version.into())
  };
  let nas = base
    .clone()
    .with_containers(Some(vec![
      app("dev-shell", AppState::Running, 2.0, "Debian 13").with_disk(Some(DiskUse::Rate(2e6, 1e6))),
      app("sandbox", AppState::Suspended, 0.0, ""),
    ]))
    .with_memory(memory.with_arc_free(Some(5 * GIB)).with_cache(CacheType::Arc))
    .with_tasks(Tasks::Apps(vec![
      app("media-server", AppState::Running, 13.7, "1.4.2")
        .with_disk(Some(DiskUse::Total(21e9, 6e9)))
        .with_network(Some((3e6, 4e5)))
        .with_update(Some("1.5.0".into())),
      app("files", AppState::Running, 6.8, "3.1.5").with_action_required(true),
      app("backup", AppState::Stopped, 0.0, "1.2.0"),
    ]));
  let desk = base
    .with_gpus(vec![
      Gpu::new("NVIDIA GeForce RTX 3080 Ti", 57.0)
        .with_fan(Some(49.0))
        .with_memory_total(Some(12 * GIB))
        .with_memory_used(Some(6 * GIB))
        .with_power(Some(252.6))
        .with_power_limit(Some(350.0))
        .with_temperature(Some(60.0)),
    ])
    .with_tasks(Tasks::Processes(vec![
      Process::new(48213, "compiler", "dev", 28.5, 4 * GIB),
      Process::new(3310, "browser", "dev", 9.9, 5 * GIB),
      Process::new(912, "container-runtime", "root", 3.1, GIB),
    ]));
  let mut laptop = host("laptop", SourceType::Agent, Gem::Pink, 20.0, &desk);
  laptop.apply(&Event::Disconnected {
    cause: Cause::NoAnswer,
    reason: "No route to host (os error 113)".into(),
    stop: None,
  });
  vec![
    host("nas-01", SourceType::TrueNas, Gem::Blue, 38.0, &nas),
    host("workstation", SourceType::Local, Gem::Gold, 62.0, &desk),
    host("media-box", SourceType::Agent, Gem::Green, 24.0, &desk),
    host(
      "pi",
      SourceType::Ssh,
      Gem::Teal,
      12.0,
      &desk.clone().with_gpus(Vec::new()),
    ),
    host("build-01", SourceType::Agent, Gem::Coral, 71.0, &desk),
    laptop,
  ]
}

mod agent_updates;
mod alert_destination_form;
mod alert_destinations;
mod alert_forms;
mod alert_hosts;
mod alert_outside;
mod alert_rule_form;
mod alert_rules;
mod alert_starters;
mod alert_tabs;
mod alerts;
mod app_counts;
mod approvals;
mod area_overlay;
#[cfg(not(windows))] // Windows cannot draw an image in a test.
mod area_shades;
mod change_log;
mod changes;
mod core_temperatures;
mod docs;
mod docs_folder;
mod drawn_names;
mod entries;
mod fast_rows;
mod fields;
mod fonts;
mod give_up;
#[cfg(not(windows))] // GPUI has no headless screenshot renderer on Windows.
mod graph;
mod graph_boxes;
mod graph_sizes;
mod graph_titles;
mod graph_widths;
mod graphs;
mod header;
mod help;
mod host_heights;
mod host_latency_load;
mod host_layout;
mod host_panels;
#[cfg(not(windows))] // GPUI has no headless screenshot renderer on Windows.
mod icons;
mod kept_back;
mod launcher;
mod layers;
mod legend;
mod lookup;
mod mako;
mod newest;
mod notes;
mod option_tabs;
mod orb;
mod panel_sizes;
mod panel_titles;
mod panel_widths;
mod parts;
#[cfg(not(windows))] // GPUI has no headless screenshot renderer on Windows.
mod path_placement;
mod petitions;
mod pointing;
mod redraw;
mod rows;
mod scroll_bars;
mod secret_field;
mod setup;
mod sign_in;
mod slide;
mod slow;
mod tabs;
mod text_size;
mod themes;
mod update_notes;
