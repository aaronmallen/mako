use mako_model::Metric::{Cpu, Disk, Gpu, Latency, Load, Memory, Network};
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
  let mut stage = Stage::with_size(1360.0, 1700.0, hosts());
  for (mode, name) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
    stage.press(&["o"]);
    stage.turn_options(OptionsPage::Look);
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
        window.find("chart-CPU").bounds().size.width + window.find("chart-Memory").bounds().size.width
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

#[cfg(target_os = "linux")]
#[test]
fn it_retries_a_canceled_download_once_the_first_one_ends() {
  let folder = tempfile::tempdir().unwrap();
  let program = folder.path().join("mako.AppImage");
  let (releases, updater) = offer(Fault::None, &program);
  releases.hold();
  let mut stage = Stage::with_updates(size(px(1360.0), px(1330.0)), hosts(), Updates::with(updater));
  stage.wait_for_update("Version 99.9.9 is available");
  stage.click("banner: Update now");
  releases.until_downloads(1)();
  stage.click("banner: Cancel");
  stage.wait_for_update("Version 99.9.9 is available");
  stage.click("banner: Update now");
  // The second transfer does not start while the first one runs.
  stage.wait_for_update("Downloading 99.9.9");
  assert_eq!(stage.read(|mako| mako.updates.transfers), 1);
  releases.let_go();
  stage.wait_for_update("Version 99.9.9 is downloaded");
  assert_eq!(stage.read(|mako| mako.updates.transfers), 2);
  assert_eq!(releases.downloads(), 2);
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
  stage.turn_options(OptionsPage::Graphs);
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
  let mut stage = Stage::with_one_box(1360.0, 2400.0, hosts());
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
  // A tab that lands on itself stays.
  stage.drag("Disk", "Disk", "");
  assert_eq!(rows(&stage)[0][1], [Cpu, Disk, Network, Latency, Load]);
  stage.click("CPU");
  assert_eq!(rows(&stage)[0].len(), 3);
  stage.press(&["o"]);
  stage.turn_options(OptionsPage::Graphs);
  stage.press(&["down"; 14]);
  stage.click("reset-layout");
  assert_eq!(*stage.monitor.settings().overview(), mako_config::Layout::default());
}

#[test]
fn it_stacks_graphs_that_do_not_fit_a_narrow_window() {
  let mut stage = Stage::with_one_box(800.0, 1330.0, hosts());
  stage.drag("GPU", "Right: CPU", "");
  stage.drag("Load", "Right: GPU", "");
  stage.save("overview-narrow");
  let [cpu, gpu, load] = ["chart-CPU", "chart-GPU", "chart-Load"].map(|id| stage.center(id.into()));
  assert!(cpu.x < gpu.x && load.y > cpu.y + px(240.0) && load.y > gpu.y + px(240.0));
}
