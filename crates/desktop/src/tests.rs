use std::{
  collections::HashMap,
  path::PathBuf,
  sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
  },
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

use crate::{app::Mako, leave::Way, screens::Screen, secret_field::SecretField, updates::Updates};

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

  fn with_size(width: f32, height: f32, hosts: Vec<HostState>) -> Self {
    Self::with_updates(size(px(width), px(height)), hosts, Updates::off())
  }

  fn with_updates(size: gpui_kit::Size<gpui_kit::Pixels>, hosts: Vec<HostState>, updates: Updates) -> Self {
    Self::with_folder(tempfile::tempdir().unwrap(), size, hosts, updates)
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
      current_platform(cfg!(not(windows))).text_system(),
      Arc::new(NoAssets),
      current_headless_renderer,
    );
    cx.update(crate::prepare);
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

  /// Draws until this is so.
  fn wait(&mut self, why: &str, mut is_so: impl FnMut(&mut Self) -> bool) {
    let mut last = std::time::Instant::now();
    let deadline = last + Duration::from_secs(10);
    while !is_so(self) {
      assert!(std::time::Instant::now() < deadline, "{why}");
      std::thread::sleep(Duration::from_millis(20));
      // The timers of the app follow a clock of the test. It keeps up with the real one, also when a draw is slow.
      let now = std::time::Instant::now();
      self.cx.background_executor.advance_clock(now - last);
      last = now;
      self.draw();
    }
  }

  /// Draws until the names of the saved hosts, in order, are these.
  fn wait_for_hosts(&mut self, names: &[&str]) {
    self.cx.allow_parking();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
      self.draw();
      let shown = self.read(|mako| {
        let hosts = mako.hosts.iter().map(|host| host.host().name().clone());
        hosts.collect::<Vec<_>>()
      });
      if shown == names {
        return;
      }
      assert!(std::time::Instant::now() < deadline, "{shown:?} are not {names:?}");
      std::thread::sleep(Duration::from_millis(20));
    }
  }

  /// Draws until the status line under Updates starts with this.
  fn wait_for_update(&mut self, status: &str) {
    self.cx.allow_parking();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
      self.draw();
      let mako = self.mako.clone();
      let shown = self
        .cx
        .update(|cx| mako.update(cx, |mako, cx| mako.update_status(cx).1));
      if shown.starts_with(status) {
        return;
      }
      assert!(std::time::Instant::now() < deadline, "{shown:?} is not {status:?}");
      std::thread::sleep(Duration::from_millis(20));
    }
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
mod alerts;
mod app_counts;
mod approvals;
mod change_log;
mod changes;
mod docs;
mod docs_folder;
mod entries;
mod fast_rows;
mod fonts;
mod give_up;
mod graphs;
mod header;
mod help;
mod host_layout;
mod legend;
mod lookup;

mod mako {
  use mako_model::Metric::{self, Cpu, Disk, Gpu, Latency, Load, Memory, Network};
  use pretty_assertions::assert_eq;

  use super::*;

  /// Offers version 99.9.9 on this computer, and returns an updater that replaces `program` with it.
  #[cfg(target_os = "linux")]
  fn offer(fault: Fault, program: &std::path::Path) -> (Releases, mako_updater::Updater) {
    let releases = Releases::start();
    let notes = "### Added\n\n- A `clock` that\n  runs.\n- More gems.";
    releases.offer_app("99.9.9", notes, b"the new version\n", fault);
    std::fs::write(program, "the old version").unwrap();
    let updater = mako_updater::Updater::custom(releases.manifest(), releases.key(), program);
    (releases, updater)
  }

  #[test]
  fn it_adds_and_removes_a_host_from_the_servers_screen() {
    let mut stage = Stage::new(Vec::new());
    stage.save("empty");
    stage.click("first-host");
    stage.click("save-host");
    assert!(stage.monitor.hosts().is_empty());
    stage.save("servers-error");
    stage.write("squid");
    assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Servers);
    stage.press(&["tab"]);
    stage.write("127.0.0.1:1");
    stage.click("SSH");
    stage.save("servers-form");
    stage.click("save-host");
    stage.wait_for_hosts(&["squid"]);
    assert_eq!(stage.monitor.settings().hosts()[0].name(), "squid");
    stage.click("remove-squid");
    assert_eq!(stage.monitor.hosts().len(), 1);
    stage.click("remove-squid");
    stage.wait_for_hosts(&[]);
    assert!(stage.monitor.settings().hosts().is_empty());
  }

  #[test]
  fn it_asks_before_it_trusts_a_new_certificate() {
    let mut hosts = hosts();
    hosts[0].apply(&Event::CertificateChanged {
      known: "710be4".repeat(10) + "19aa",
      presented: "c3559a".repeat(10) + "0d42",
    });
    let mut stage = Stage::new(hosts);
    stage.press(&["s"]);
    stage.click("trust-nas-01");
    assert!(stage.shows("trust-cancel"));
    stage.save("servers-certificate");
    stage.change_host(
      0,
      &Event::CertificateChanged {
        known: "710be4".repeat(10) + "19aa",
        presented: "9f0c21".repeat(10) + "77e0",
      },
    );
    assert!(!stage.shows("trust-cancel"));
    assert_eq!(stage.read(|mako| mako.hosts.len()), 6);
    stage.press(&["m"]);
    stage.save("overview-certificate");
    stage.click("host-nas-01");
    stage.save("host-certificate");
    stage.press(&["s"]);
    stage.click("trust-nas-01");
    assert!(stage.shows("trust-cancel"));
    stage.click("trust-nas-01");
    assert!(!stage.shows("trust-cancel"));
  }

  #[test]
  fn it_draws_each_tenth_of_a_second() {
    let mut stage = Stage::with_themes("redraw = '100ms'", &[], Vec::new());
    for _ in 0..10 {
      stage.cx.update(|cx| {
        stage.mako.update(cx, |mako, _| {
          mako.paused = false;
          mako.captured_at = 0;
        });
      });
      stage.cx.advance_clock(Duration::from_millis(99));
      assert_eq!(stage.read(|mako| mako.captured_at), 0);
      stage.cx.advance_clock(Duration::from_millis(1));
      assert_ne!(stage.read(|mako| mako.captured_at), 0);
    }
  }

  #[test]
  fn it_draws_every_screen_in_both_modes() {
    let mut stage = Stage::new(hosts());
    for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
      stage.press(&["o"]);
      stage.click(if mode == Mode::Dark {
        "Mode: Dark"
      } else {
        "Mode: Light"
      });
      assert_eq!(stage.monitor.settings().mode(), mode);
      stage.save(&format!("{name}-options"));
      for (key, screen) in [("m", "overview"), ("s", "servers"), ("?", "help")] {
        stage.press(&[key]);
        stage.save(&format!("{name}-{screen}"));
      }
      for host in ["nas-01", "workstation", "laptop"] {
        stage.press(&["m"]);
        stage.click(format!("host-{host}"));
        assert_eq!(stage.read(|mako| mako.screen.clone()), Screen::Host(host.into()));
        stage.save(&format!("{name}-{host}"));
      }
    }
    stage.press(&["m"]);
    stage.click("sort-CPU");
    stage
      .cx
      .update_window(stage.window, |_, window, cx| window.hover("chart-CPU", cx))
      .unwrap();
    stage.save("overview-hover");
    stage.click("GPU");
    stage.save("overview-gpu");
    stage.click("Network");
    stage.save("overview-network");
  }

  #[cfg(target_os = "linux")]
  #[test]
  fn it_drops_a_download_before_an_import_restart() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("mako.AppImage");
    let (_releases, updater) = offer(Fault::None, &program);
    let mut stage = Stage::with_updates(size(px(1360.0), px(1330.0)), hosts(), Updates::with(updater));
    stage.wait_for_update("Version 99.9.9 is available");
    stage.click("banner: Update now");
    stage.wait_for_update("Version 99.9.9 is downloaded");
    let mako = stage.mako.clone();
    stage
      .cx
      .update(|cx| mako.update(cx, |mako, cx| mako.restart(Some(folder.path().join("copy.json")), cx)));
    stage.wait_for_update("Version 99.9.9 is available");
    stage.cx.advance_clock(Duration::from_secs(11));
    stage.wait("restart timed out", |stage| {
      stage.read(|mako| mako.error.as_ref().is_some_and(|text| text.contains("did not restart")))
    });
    stage.cx.update(|cx| mako.update(cx, |mako, _| mako.updates.finish()));
    assert_ne!(std::fs::read_to_string(&program).unwrap(), "the new version\n");
  }

  #[cfg(target_os = "linux")]
  #[test]
  fn it_drops_a_download_that_the_user_cancels() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("mako.AppImage");
    let (_releases, updater) = offer(Fault::None, &program);
    let mut stage = Stage::with_updates(size(px(1360.0), px(1330.0)), hosts(), Updates::with(updater));
    stage.wait_for_update("Version 99.9.9 is available");
    // The download waits until the next `draw`.
    stage.press_only("banner: Update now");
    stage.press_only("banner: Cancel");
    stage.draw();
    stage.wait_for_update("Version 99.9.9 is available");
    assert!(stage.shows("banner: Update now") && !stage.shows("banner: Restart now"));
    let mako = stage.mako.clone();
    stage.cx.update(|cx| mako.update(cx, |mako, _| mako.updates.finish()));
    assert_eq!(std::fs::read_to_string(&program).unwrap(), "the old version");
  }

  #[test]
  fn it_edits_moves_and_recolors_hosts() {
    let mut stage = Stage::new(Vec::new());
    stage.press(&["s"]);
    stage.click("add-host");
    stage.write("desk");
    stage.click("This machine");
    stage.click("form-gem-Coral");
    stage.save("servers-local");
    stage.click("save-host");
    stage.wait_for_hosts(&["desk"]);
    stage.click("add-host");
    stage.write("squid");
    stage.press(&["tab"]);
    stage.write("127.0.0.1:1");
    stage.click("This machine");
    stage.click("SSH");
    stage.click("save-host");
    stage.wait_for_hosts(&["desk", "squid"]);
    stage.click("up-desk");
    stage.click("down-desk");
    stage.wait_for_hosts(&["squid", "desk"]);
    stage.click("color-squid");
    stage.click("gem-Teal");
    stage.save("servers-picker");
    let custom = stage.read(|mako| mako.servers.picker()).unwrap();
    stage
      .cx
      .update_window(stage.window, |_, window, cx| {
        custom.update(cx, |custom, cx| {
          custom.select_color(gpui_kit::rgb(0xc0_ff_ee).into(), window, cx);
          custom.set_open(true, cx);
        });
      })
      .unwrap();
    stage.save("servers-custom");
    assert_eq!(stage.monitor.settings().hosts()[0].color(), Gem::Custom(0xc0_ff_ee));
    stage.click("gem-Teal");
    stage.click("close-picker");
    stage.click("edit-squid");
    stage.press(&["end"]);
    stage.write("dog");
    stage.save("servers-edit");
    stage.click("save-host");
    stage.wait_for_hosts(&["squiddog", "desk"]);
    let hosts = stage.monitor.settings().hosts().to_vec();
    assert_eq!((hosts[0].color(), hosts[1].color()), (Gem::Teal, Gem::Coral));
    assert_eq!(hosts[0].address(), "127.0.0.1:1");
    assert_eq!(hosts[1].source(), SourceType::Local);
  }

  #[test]
  fn it_fills_the_window_with_the_overview() {
    let [narrow, wide] = [1360.0, 2400.0].map(|width| {
      let mut stage = Stage::with_size(width, 1330.0, hosts());
      stage.save(&format!("overview-{width}"));
      stage
        .cx
        .update_window(stage.window, |_, window, _| {
          window.find("chart-CPU").bounds().size.width
        })
        .unwrap()
    });
    assert_eq!(wide - narrow, px(1040.0));
  }

  #[cfg(target_os = "linux")]
  #[test]
  fn it_finds_downloads_and_installs_an_update() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("mako.AppImage");
    let (_releases, updater) = offer(Fault::None, &program);
    let mut stage = Stage::with_updates(size(px(1360.0), px(1330.0)), hosts(), Updates::with(updater));
    stage.wait_for_update("Version 99.9.9 is available");
    stage.click("banner: What’s new");
    stage.save("update-notes");
    stage.click("banner: Later");
    stage.save("update-chip");
    stage.click("update-chip");
    stage.press(&["o"]);
    stage.click("banner: Update now");
    stage.wait_for_update("Version 99.9.9 is downloaded");
    stage.save("update-ready");
    let mako = stage.mako.clone();
    stage.cx.update(|cx| mako.update(cx, |mako, _| mako.updates.finish()));
    assert_eq!(std::fs::read_to_string(&program).unwrap(), "the new version\n");
  }

  #[cfg(target_os = "linux")]
  #[test]
  fn it_keeps_running_when_an_update_cannot_be_installed() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("mako.AppImage");
    let (_releases, updater) = offer(Fault::None, &program);
    let mut stage = Stage::with_updates(size(px(1360.0), px(1330.0)), hosts(), Updates::with(updater));
    let restarts = Arc::new(AtomicBool::new(false));
    let _watch = stage.cx.update(|cx| {
      let restarts = restarts.clone();
      cx.on_app_restart(move |_| restarts.store(true, Ordering::SeqCst))
    });
    stage.wait_for_update("Version 99.9.9 is available");
    stage.click("banner: Update now");
    stage.wait_for_update("Version 99.9.9 is downloaded");
    // Somebody moves the program, so the new one has nothing to replace.
    let moved = folder.path().join("moved.AppImage");
    std::fs::rename(&program, &moved).unwrap();
    let mako = stage.mako.clone();
    stage.cx.update(|cx| mako.update(cx, |mako, cx| mako.restart(None, cx)));
    stage.draw();
    assert!(!restarts.load(Ordering::SeqCst), "it restarts");
    assert!(stage.shows("GPU"), "the window is gone");
    let error = stage.read(|mako| mako.error.clone()).unwrap();
    assert!(error.starts_with("Mako 99.9.9 was not installed: "), "{error}");
    assert_eq!(std::fs::read_to_string(&moved).unwrap(), "the old version");
    assert!(!program.exists());
  }

  #[test]
  fn it_names_each_key_that_stays_in_truenas_until_told_to_stop() {
    let mut stage = Stage::new(Vec::new());
    for (name, key) in [
      ("attic", Some("Mako on desk")),
      ("lab", Some("Mako on desk 2")),
      ("shed", None),
    ] {
      let host = Host::new(name, "127.0.0.1:1", SourceType::TrueNas).unwrap();
      let host = host.with_key_name(key.map(Into::into));
      stage.monitor.add_host(host, "1-key").unwrap();
    }
    stage.press(&["s", "space"]);
    stage.wait_for_hosts(&["attic", "lab", "shed"]);
    let remove = |stage: &mut Stage, name: &str, left: &[&str]| {
      stage.click(SharedString::from(format!("remove-{name}")));
      stage.click(SharedString::from(format!("remove-{name}")));
      stage.wait_for_hosts(left);
    };
    remove(&mut stage, "attic", &["lab", "shed"]);
    assert!(stage.shows("dismiss-key-0") && !stage.shows("dismiss-keys"));
    stage.keyring.is_locked.store(true, Ordering::SeqCst);
    remove(&mut stage, "lab", &["shed"]);
    assert!(stage.read(|mako| mako.error.is_none()));
    remove(&mut stage, "shed", &[]);
    let error = stage.read(|mako| mako.error.clone()).unwrap();
    assert!(error.starts_with("The host is gone"), "{error}");
    stage.press(&["m", "s"]);
    stage.save("servers-keys");
    let mut narrow = Stage::with_size(560.0, 1330.0, Vec::new());
    let mako = narrow.mako.clone();
    narrow.cx.update(|cx| {
      mako.update(cx, |mako, _| {
        for error in [
          None,
          Some("Mako could not delete its own copy of this key: the keyring is locked".into()),
        ] {
          let key = LeftKey {
            address: "https://attic-nas.lan".into(),
            name: "Mako on workstation".into(),
          };
          mako.servers.key_notices.add(key, error);
        }
      });
    });
    narrow.press(&["s"]);
    narrow.save("servers-keys-narrow");
    let names = stage.read(|mako| {
      let keys = mako.servers.key_notices.keys();
      keys.iter().map(|key| key.name.clone()).collect::<Vec<_>>()
    });
    assert_eq!(names, ["Mako on desk", "Mako on desk 2"]);
    stage.click("dismiss-key-0");
    assert!(stage.shows("dismiss-key-0") && !stage.shows("dismiss-keys"));
    stage.click("dismiss-key-0");
    assert!(!stage.shows("dismiss-key-0"));
  }

  #[test]
  fn it_obeys_the_keys_that_help_lists() {
    let mut stage = Stage::new(hosts());
    let mut screen_after = |key: &str| {
      stage.press(&[key]);
      stage.read(|mako| mako.screen.clone())
    };
    assert_eq!(screen_after("s"), Screen::Servers);
    assert_eq!(screen_after("f2"), Screen::Options);
    assert_eq!(screen_after("f1"), Screen::Help);
    assert_eq!(screen_after("escape"), Screen::Overview);
    assert_eq!(screen_after("o"), Screen::Options);
    assert_eq!(screen_after("m"), Screen::Overview);
    stage.press(&["down", "down", "enter"]);
    assert_eq!(
      stage.read(|mako| mako.screen.clone()),
      Screen::Host("workstation".into())
    );
    stage.press(&["1"]);
    assert!(
      stage
        .cx
        .update_window(stage.window, |_, window, _| { window.try_find("CPU").is_some() })
        .unwrap()
    );
    stage.press(&["f"]);
    stage.write("sq");
    stage.save("filter");
    assert_eq!(
      stage.read(|mako| mako.screen.clone()),
      Screen::Host("workstation".into())
    );
    stage.press(&["escape"]);
    assert_eq!(
      stage.read(|mako| mako.screen.clone()),
      Screen::Host("workstation".into())
    );
    stage.press(&["space"]);
    assert!(!stage.read(|mako| mako.paused));
    stage.press(&["+"]);
    assert_eq!(stage.read(Mako::redraw), mako_config::Redraw::ONE.shifted(1));
    stage.press(&["-"]);
    assert_eq!(stage.read(Mako::redraw), mako_config::Redraw::ONE);
  }

  #[test]
  fn it_opens_each_host_with_the_panels_it_had() {
    const CPU: &str = "CPU graph: Total";
    const NETWORK: &str = "next-interface";
    const TASKS: &str = "CPU of: Host";
    let mut stage = Stage::with_size(1360.0, 2400.0, hosts());
    for name in ["nas-01", "workstation"] {
      let host = Host::new(name, "127.0.0.1:1", SourceType::Ssh).unwrap();
      stage.monitor.add_host(host, "").unwrap();
    }
    let shown = |stage: &mut Stage| [CPU, NETWORK, TASKS].map(|id| stage.shows(id));
    let visit = |stage: &mut Stage, name: &str| {
      stage.press(&["m"]);
      stage.click(format!("host-{name}"));
      shown(stage)
    };
    assert_eq!(visit(&mut stage, "nas-01"), [true; 3]);
    stage.click(gpui_kit::ElementId::from(("panel", 0_usize)));
    stage.press(&["6", "p", "P"]);
    assert_eq!(shown(&mut stage), [false, true, false]);
    assert_eq!(visit(&mut stage, "workstation"), [true; 3]);
    assert_eq!(visit(&mut stage, "nas-01"), [false, true, false]);
    stage.save("host-panels");
    stage.press(&["f", "escape"]);
    assert_eq!(visit(&mut stage, "nas-01"), [false, true, true]);
    stage.press(&["2", "3", "4", "5", "6"]);
    assert_eq!(visit(&mut stage, "nas-01"), [false; 3]);
    let path = stage.folder.path().join("config.toml");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    stage.press(&["1"]);
    assert_eq!(shown(&mut stage), [true, false, false]);
    assert_eq!(visit(&mut stage, "nas-01"), [false; 3]);
  }

  #[cfg(target_os = "linux")]
  #[test]
  fn it_refuses_an_update_with_a_wrong_signature() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("mako.AppImage");
    let (_releases, updater) = offer(Fault::WrongSignature, &program);
    let mut stage = Stage::with_updates(size(px(1360.0), px(1330.0)), hosts(), Updates::with(updater));
    stage.wait_for_update("Version 99.9.9 is available");
    stage.click("banner: Update now");
    stage.wait_for_update("Mako 99.9.9 was not downloaded");
    stage.save("update-failed");
    assert!(stage.read(|mako| mako.error.is_none()));
    let mako = stage.mako.clone();
    stage.cx.update(|cx| mako.update(cx, |mako, _| mako.updates.finish()));
    assert_eq!(std::fs::read_to_string(&program).unwrap(), "the old version");
  }

  #[test]
  fn it_says_once_that_a_new_version_runs() {
    let folder = tempfile::tempdir().unwrap();
    let is_updated = || Updates::new(Some(folder.path())).is_updated();
    assert!(!is_updated());
    std::fs::write(folder.path().join("version"), "0.0.1").unwrap();
    assert!(is_updated());
    assert!(!is_updated());
  }

  #[test]
  fn it_says_why_it_stopped_talking_to_a_host() {
    let stopped = |name: &str, address: &str, stop, reason: &str| {
      let host = Host::new(name, address, SourceType::TrueNas).unwrap();
      let mut state = HostState::new(host.with_description("Offsite copy.".into()), None, Vec::new());
      state.apply(&Event::Disconnected {
        cause: Cause::NoAnswer,
        reason: reason.into(),
        stop: Some(stop),
      });
      state
    };
    let hosts = || {
      vec![
        stopped("nas-03", "https://nas-03.lan", Stop::KeyOwner, "no owner"),
        stopped("old-nas", "http://old-nas.lan", Stop::PlainHttp, "http"),
        stopped("attic", "attic.lan", Stop::Other, "TrueNAS refused this key."),
      ]
    };
    let mut narrow = Stage::with_size(560.0, 1330.0, hosts());
    narrow.press(&["s"]);
    narrow.save("servers-stopped-narrow");
    let mut stage = Stage::new(hosts());
    stage.save("overview-stopped");
    stage.press(&["s"]);
    stage.save("servers-stopped");
    stage.click("fix-nas-03");
    assert!(stage.shows("save-host"));
    stage.open(Screen::Host("nas-03".into()));
    stage.save("host-stopped");
  }

  #[test]
  fn it_shows_a_redraw_time_between_the_choices() {
    let mut stage = Stage::with_themes("redraw = '300ms'", &[], hosts());
    assert_eq!(stage.label("redraw").as_deref(), Some("redraw 300ms"));
    stage.open(Screen::Options);
    stage.save("redraw-300ms");
    stage.click("Redraw interval: 2s");
    assert_eq!(stage.label("redraw").as_deref(), Some("redraw 2s"));
  }

  #[test]
  fn it_shows_more_of_a_host_on_request() {
    let mut stage = Stage::with_size(1360.0, 2400.0, hosts());
    stage.click("host-nas-01");
    for id in [
      "CPU graph: Busiest core",
      "reset-totals",
      "next-interface",
      "CPU of: One core",
      "Memory as: Share",
    ] {
      stage.click(id);
    }
    stage.click("app-media-server");
    stage.save("host-details");
    stage.click("List: Containers");
    stage.click("app-dev-shell");
    stage.click(gpui_kit::ElementId::from(("core", 3_usize)));
    stage.save("host-containers");
    stage.press(&["o"]);
    for id in [
      "Network rates in: Bits",
      "Network scale: Fixed",
      "Disk I/O scale: Fixed",
    ] {
      stage.click(id);
    }
    stage.save("options-host");
    let settings = stage.monitor.settings();
    assert_eq!(settings.network_units(), NetworkUnits::Bits);
    assert_eq!(settings.network_scale(), NetworkScale::Fixed);
    assert_eq!(settings.disk_scale(), DiskScale::Fixed);
  }

  #[test]
  fn it_splits_merges_and_reorders_graphs_by_dragging_tabs() {
    let mut stage = Stage::with_size(1360.0, 2400.0, hosts());
    let rows = |stage: &Stage| stage.monitor.settings().overview().rows().to_vec();
    stage.drag("GPU", "Right: CPU", "drag-split");
    assert_eq!(
      rows(&stage),
      [vec![vec![Cpu, Memory, Disk, Network, Latency, Load], vec![Gpu]]]
    );
    stage.drag("Memory", "Left: CPU", "");
    stage.drag("Network", "Below: GPU", "drag-full");
    stage.save("overview-split");
    assert_eq!(
      rows(&stage),
      [
        vec![vec![Memory], vec![Cpu, Disk, Latency, Load], vec![Gpu]],
        vec![vec![Network]]
      ]
    );
    stage.drag("Disk", "Right: GPU", "");
    assert_eq!(rows(&stage)[0].len(), 3);
    stage.drag("Network", "Disk", "drag-merge");
    assert_eq!(
      rows(&stage),
      [vec![vec![Memory], vec![Cpu, Disk, Network, Latency, Load], vec![Gpu]]]
    );
    stage.click("CPU");
    assert_eq!(rows(&stage)[0].len(), 3);
    stage.press(&["o"]);
    stage.press(&["down"; 14]);
    stage.click("reset-layout");
    assert_eq!(rows(&stage), [vec![Metric::ALL.to_vec()]]);
  }

  #[test]
  fn it_stacks_graphs_that_do_not_fit_a_narrow_window() {
    let mut stage = Stage::with_size(800.0, 1330.0, hosts());
    stage.drag("GPU", "Right: CPU", "");
    stage.drag("Load", "Right: GPU", "");
    stage.save("overview-narrow");
    let [cpu, gpu, load] = ["chart-CPU", "chart-GPU", "chart-Load"].map(|id| stage.center(id.into()));
    assert!(cpu.x < gpu.x && load.y > cpu.y + px(240.0) && load.y > gpu.y + px(240.0));
  }
}

mod newest;
mod notes;
mod orb;
#[cfg(not(windows))] // GPUI has no headless screenshot renderer on Windows.
mod path_placement;
mod petitions;
mod redraw;
mod rows;
mod scroll_bars;
mod secret_field;
mod setup;
mod sign_in;
mod text_size;
mod themes;
mod update_notes;
