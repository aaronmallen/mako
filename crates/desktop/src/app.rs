use std::{
  sync::Arc,
  time::{Duration, Instant},
};

use gpui_kit::{
  App, AvailableSpace, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels,
  Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Task, TestSupportExt, Window,
  WindowAppearance, WindowVisibility,
  component::{Theme, ThemeMode, live_region::LiveRegion},
  div, point,
  prelude::FluentBuilder,
  px, relative,
};
use mako_config::{Host, Mode, Redraw, Settings};
use mako_monitor::{HostState, Monitor};

use crate::{
  chrome::{self, Layout, drag_area, left_buttons, right_buttons},
  fonts::Fonts,
  icon::orb::Orb,
  leave::Way,
  palette::Palette,
  screens::{
    Screen,
    agent_update::OpenReasons,
    alerts::AlertsScreen,
    approval::Approvals,
    docs::DocsScreen,
    docs_folder::DocsFolder,
    help::HelpScreen,
    host::HostScreen,
    lookup::Lookup,
    options::{self, OptionsScreen},
    overview::OverviewScreen,
    servers::ServersScreen,
    sizing::Sizing,
  },
  scroll,
  themes::FollowedThemes,
  updates::{Banner, Updates},
  widget::{self, TEXT_FONT, button, heading},
};

/// Further than any page goes.
const END: Pixels = px(1e9);
/// How often the screens catch up with the updates of agents.
const FOLLOW_INTERVAL: Duration = Duration::from_millis(500);

/// The window shown when the settings or the history cannot be opened.
pub struct Broken(SharedString, ScrollHandle);

impl Broken {
  pub fn new(message: String) -> Self {
    Self(message.into(), ScrollHandle::new())
  }
}

impl Render for Broken {
  fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let palette = Palette::own(is_dark(Mode::System, window.appearance()));
    let message = base(&palette, &Fonts::default())
      .id("start-error")
      .gap(px(16.0))
      .p(px(24.0))
      .child(
        heading("Mako cannot start", 18.0, &palette)
          .id("start-title")
          .test_support(),
      )
      .child(self.0.clone())
      .child("Fix this, then start Mako again.");
    scroll::upright("start-bar", message, &self.1)
  }
}

/// The main window.
pub struct Mako {
  pub(crate) alerts: AlertsScreen,
  pub(crate) approvals: Approvals,
  pub(crate) banner: Banner,
  /// When the shown readings were taken. It stands still while Mako is paused.
  pub(crate) captured_at: i64,
  pub(crate) docs: DocsScreen,
  pub(crate) docs_folder: DocsFolder,
  pub(crate) error: Option<SharedString>,
  pub(crate) focus: FocusHandle,
  pub(crate) fonts: Fonts,
  /// Each way that Mako went, without a question or after one.
  #[cfg(test)]
  pub(crate) gone: Vec<&'static str>,
  #[cfg(test)]
  pub(crate) header_layout: Option<Layout>,
  header_scroll: ScrollHandle,
  pub(crate) help: HelpScreen,
  pub(crate) host_screen: HostScreen,
  pub(crate) hosts: Vec<HostState>,
  /// Whether the left button went down on the header, so that the next move drags the window.
  pub(crate) is_moving: bool,
  is_visible: bool,
  last_tick: Option<Instant>,
  pub(crate) lookup: Lookup,
  pub(crate) monitor: Arc<Monitor>,
  pub(crate) open_reasons: OpenReasons,
  pub(crate) options: OptionsScreen,
  pub(crate) orb: Orb,
  pub(crate) overview: OverviewScreen,
  pub(crate) palette: Palette,
  pub(crate) paused: bool,
  pending_redraw: Option<(Redraw, Task<()>)>,
  redraw_notice: Option<(&'static str, Task<()>)>,
  redraw_repeats: u8,
  pub(crate) redraw_speech: String,
  pub(crate) screen: Screen,
  pub(crate) scroll: ScrollHandle,
  pub(crate) servers: ServersScreen,
  pub(crate) settings: Settings,
  pub(crate) sizing: Sizing,
  pub(crate) text_scale: f32,
  pub(crate) theme_editor: Option<crate::screens::theme::Editor>,
  pub(crate) themes: FollowedThemes,
  ticker: Task<()>,
  pub(crate) updates: Updates,
}

impl Mako {
  pub fn new(monitor: Arc<Monitor>, updates: Updates, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    let settings = monitor.settings();
    chrome::hide_system_buttons(window);
    cx.observe_window_bounds(window, |this, window, cx| {
      chrome::hide_system_buttons(window);
      this.orb.fit(window);
      cx.notify();
    })
    .detach();
    // The focused button can go away with its panel. The keys have to work all the same.
    cx.on_focus_lost(window, |this, window, cx| {
      let focus = this.approvals.take_fallback().unwrap_or_else(|| this.focus.clone());
      window.focus(&focus, cx);
    })
    .detach();
    cx.observe_button_layout_changed(window, |_, _, cx| cx.notify())
      .detach();
    cx.observe_window_appearance(window, |this, window, cx| this.repaint(window, cx))
      .detach();
    cx.observe_window_activation(window, |this, window, cx| {
      if !window.is_window_active() && this.sizing.cancel_drag() {
        cx.notify();
      }
    })
    .detach();
    cx.observe_window_visibility(window, |this, visibility, _, cx| {
      this.set_visible(visibility == WindowVisibility::Visible, cx);
    })
    .detach();
    let is_dark = is_dark(settings.mode(), window.appearance());
    let text_scale = settings.text_size().scale();
    let themes = FollowedThemes::new(monitor.themes(), &settings, is_dark);
    let mut this = Self {
      alerts: AlertsScreen::new(&monitor, window, cx),
      approvals: Approvals::default(),
      banner: Banner::new(cx),
      captured_at: mako_model::now(),
      docs: DocsScreen::new(window, cx),
      docs_folder: DocsFolder::new(window, cx),
      error: None,
      focus,
      fonts: Fonts {
        name: settings.font().clone().map(Into::into),
        plain_titles: !settings.pixel_titles(),
        ..Fonts::default()
      },
      #[cfg(test)]
      gone: Vec::new(),
      #[cfg(test)]
      header_layout: None,
      header_scroll: ScrollHandle::new(),
      help: HelpScreen::new(cx),
      host_screen: HostScreen::new(window, cx),
      last_tick: None,
      lookup: Lookup::new(window, cx),
      hosts: monitor.hosts(),
      is_moving: false,
      is_visible: true,
      monitor,
      open_reasons: OpenReasons::default(),
      options: OptionsScreen::new(&settings, window, cx),
      orb: Orb::new(settings.orb(), window),
      overview: OverviewScreen::new(cx),
      palette: Palette::dark(),
      paused: false,
      pending_redraw: None,
      redraw_notice: None,
      redraw_repeats: 0,
      redraw_speech: String::new(),
      screen: Screen::Overview,
      scroll: ScrollHandle::new(),
      servers: ServersScreen::new(window, cx),
      settings,
      sizing: Sizing::default(),
      text_scale,
      theme_editor: None,
      themes,
      ticker: Task::ready(()),
      updates,
    };
    Self::watch_ways_out(window, cx);
    cx.on_app_quit(|this, cx| {
      if let Err(error) = this.write_redraw() {
        log::error!("The settings were not saved: {error}");
      }
      this.leave_edges(cx);
      this.rescue_notes(cx);
      this.updates.finish();
      #[cfg(target_os = "linux")]
      this.orb.dock.files.finish();
      #[cfg(windows)]
      this.orb.shortcuts.files.settle();
      std::future::ready(())
    })
    .detach();
    #[cfg(target_os = "linux")]
    this.settle_dock(this.settings.orb(), std::time::Duration::ZERO, window, cx);
    #[cfg(windows)]
    this.settle_shortcuts(this.settings.orb(), std::time::Duration::ZERO, cx);
    this.follow_approval_notices();
    this.show_import_result(window, cx);
    this.repaint(window, cx);
    let system = cx.text_system().clone();
    let families = cx.background_executor().spawn(async move {
      let mut names = system.all_font_names();
      names.retain(|name| !name.starts_with('.') && !name.trim().is_empty() && !name.contains(char::is_control));
      names.sort_by_cached_key(|name| name.to_lowercase());
      names.dedup_by(|left, right| left.to_lowercase() == right.to_lowercase());
      names.retain(|name| {
        let id = system.resolve_font(&gpui_kit::font(name.clone()));
        crate::fonts::required().all(|ch| system.advance(id, px(20.0), ch).is_ok())
      });
      names
    });
    cx.spawn_in(window, async move |this, cx| {
      let families = families.await;
      let _ = this.update_in(cx, |this, window, cx| {
        this.fonts.families = families;
        this.repaint(window, cx);
      });
    })
    .detach();
    this.start_ticker(cx);
    this.start_following(window, cx);
    this.start_update_checks(cx);
    this
  }

  /// Changes the settings, saves them and applies what takes effect at once.
  pub fn change_settings(
    &mut self,
    change: impl FnOnce(Settings) -> Settings,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let redraw = self.redraw();
    let checked = self.settings.check_for_updates();
    match self.monitor.update_settings(change) {
      Ok(settings) => {
        if settings.font() != self.settings.font()
          || settings.pixel_titles() != self.settings.pixel_titles()
          || settings.text_size() != self.settings.text_size()
        {
          self.fonts.name = settings.font().clone().map(Into::into);
          self.fonts.plain_titles = !settings.pixel_titles();
          self.text_scale = settings.text_size().scale();
        }
        if settings.orb() != self.settings.orb() || self.orb.has_failed() {
          self.orb.change(settings.orb(), window);
          #[cfg(target_os = "linux")]
          self.settle_dock(settings.orb(), crate::icon::orb::dock::PAUSE, window, cx);
          #[cfg(windows)]
          self.settle_shortcuts(settings.orb(), crate::icon::orb::shortcuts::PAUSE, cx);
        }
        self.settings = settings;
      }
      Err(error) => self.error = Some(format!("The settings were not saved: {error}").into()),
    }
    log::set_max_level(self.settings.log_level());
    if self.settings.check_for_updates() != checked {
      self.switch_update_checks(cx);
    }
    self.repaint(window, cx);
    if self.redraw() != redraw {
      self.start_ticker(cx);
    }
  }

  /// Takes the keyboard away from what has it.
  pub(crate) fn focus_page(&self, window: &mut Window, cx: &mut App) {
    window.focus(&self.focus, cx);
  }

  /// Shows how the agents do, also while Mako is paused and whatever the redraw interval is.
  pub(crate) fn follow_agents(&mut self, cx: &mut Context<Self>) {
    let watcher = self.monitor.watcher();
    if !self.settings.waiting().is_empty() {
      let current = self.monitor.settings();
      if self.settings.waiting() != current.waiting() {
        self.settings = current;
        cx.notify();
      }
    }
    if self.monitor.follow_agents(&mut self.hosts)
      | self.alerts.follow(watcher, mako_model::now(), cx)
      | self.follow_approval_notices()
      | self.follow_docs()
      | self.follow_petitions()
    {
      cx.notify();
    }
  }

  pub fn go(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
    self.leave(Way::Screen(screen), window, cx);
  }

  pub(crate) fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.alerts.is_typing(window, cx)
      || self.docs.is_typing(window, cx)
      || self.docs_folder.is_typing(window, cx)
      || self.host_screen.is_typing(window, cx)
      || self.lookup.is_typing(window, cx)
      || self.options.is_typing(window, cx)
      || self.servers.is_typing(window, cx)
      || self
        .theme_editor
        .as_ref()
        .is_some_and(|editor| editor.is_typing(window, cx))
  }

  pub(crate) fn redraw(&self) -> Redraw {
    self
      .pending_redraw
      .as_ref()
      .map_or(self.settings.redraw(), |(time, _)| *time)
  }

  /// Takes the newest readings from the monitor, whether or not Mako is paused.
  pub fn refresh(&mut self, cx: &mut Context<Self>) {
    self.captured_at = mako_model::now();
    self.hosts = self.monitor.hosts();
    self.follow_approval_notices();
    self.follow_petitions();
    self.load_history(cx);
    cx.notify();
  }

  pub(crate) fn repaint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.themes.take_settings(&self.settings);
    let is_dark = is_dark(self.settings.mode(), window.appearance());
    self.palette = self.themes.palette(is_dark);
    self.palette.face = self.fonts.resolve(cx);
    let palette = self.palette;
    let mode = if palette.is_dark() {
      ThemeMode::Dark
    } else {
      ThemeMode::Light
    };
    Theme::change(mode, Some(window), cx);
    Theme::update(cx, |theme| {
      theme.font_family = self.fonts.text_font(palette.face.custom).family;
      // The kit sets the window's rem from this on every draw.
      theme.font_size = px(16.0 * self.text_scale);
      theme.mono_font_family = if palette.face.proportional {
        TEXT_FONT.into()
      } else {
        theme.font_family.clone()
      };
      theme.radius = px(0.0);
      palette.apply(theme);
    });
    scroll::color(&palette, cx);
    cx.notify();
  }

  pub(crate) fn save_redraw(&mut self, cx: &mut Context<Self>) -> bool {
    if let Err(error) = self.write_redraw() {
      self.error = Some(format!("The settings were not saved: {error}").into());
      self.start_ticker(cx);
      cx.notify();
      return false;
    }
    true
  }

  pub(crate) fn set_redraw(&mut self, time: Redraw, cx: &mut Context<Self>) {
    if time == self.redraw() || mako_config::File::is_set_outside("redraw") {
      return;
    }
    self.pending_redraw = (time != self.settings.redraw()).then(|| {
      let save = cx.spawn(async move |this, cx| {
        cx.background_executor().timer(Duration::from_millis(500)).await;
        let _ = this.update(cx, |this, cx| this.save_redraw(cx));
      });
      (time, save)
    });
    self.start_ticker(cx);
    cx.notify();
  }

  pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
    self.options.holding = None;
    self.is_visible = visible;
    self.last_tick = None;
    self.start_ticker(cx);
    if !self.settings.background_update() {
      self.monitor.ask_collecting(visible);
      let monitor = self.monitor.clone();
      cx.background_executor()
        .spawn(async move { monitor.follow_collecting() })
        .detach();
    }
  }

  /// Only live panels ask for faster readings. Overview shows all hosts in every range.
  pub(crate) fn show_hosts(&self) {
    let interval = self.redraw().interval();
    match &self.screen {
      _ if self.paused || !self.is_visible => self.monitor.show(&[], interval),
      Screen::Overview => {
        let names: Vec<_> = self.settings.hosts().iter().map(|host| host.name().as_str()).collect();
        self.monitor.show(&names, interval);
      }
      Screen::Host(name) if !self.docs.is_open() => self.monitor.show(&[name], interval),
      _ => self.monitor.show(&[], interval),
    }
  }

  /// Shows this screen, whatever is on the one before it.
  pub(crate) fn show_screen(&mut self, screen: Screen, window: &mut Window, cx: &mut Context<Self>) {
    if let Screen::Host(name) = &screen {
      let settings = self.monitor.settings();
      let host = settings.hosts().iter().find(|host| host.name() == name);
      self.host_screen.reset(host, window, cx);
      let (is_open, tab) = (host.is_some_and(Host::shows_docs), host.and_then(Host::docs_tab));
      self.docs.reset(name, is_open, tab, window, cx);
    }
    if screen != Screen::Options {
      self.cancel_question(window, cx);
    }
    if screen != Screen::Servers {
      self.end_try(window, cx);
      self.leave_petitions();
    }
    let was_shown = matches!(self.screen, Screen::Host(_) | Screen::Servers);
    self.approvals.leave(was_shown);
    self.docs_folder.leave();
    self.help.leave();
    self.options.themes.leave();
    self.options.font.open = false;
    self.options.orb.open = false;
    if screen == Screen::Options {
      self.list_copies(cx);
      self.list_themes(cx);
    }
    if screen != Screen::Alerts {
      self.alerts.leave();
    }
    self.options.holding = None;
    self.leave_edges(cx);
    self.overview.leave();
    self.servers.leave();
    if screen == Screen::Changes {
      self.open_changes(window, cx);
    }
    if screen != Screen::Theme {
      self.theme_editor = None;
    }
    let returning = screen == Screen::Changes && self.docs.from_changes.is_some();
    self.docs.from_changes = None;
    self.screen = screen;
    self.show_hosts();
    self.scroll.set_offset(point(px(0.0), px(0.0)));
    let focus = if self.screen == Screen::Alerts {
      self.alerts.title()
    } else {
      &self.focus
    };
    window.focus(focus, cx);
    if returning {
      self.docs.focus_changes(window, cx);
    }
    self.follow_notes(cx);
    self.follow_log(cx);
    self.load_history(cx);
    cx.notify();
  }

  pub fn toggle_pause(&mut self, cx: &mut Context<Self>) {
    self.paused = !self.paused;
    self.show_hosts();
    if !self.paused {
      self.refresh(cx);
    }
    cx.notify();
  }

  pub(crate) fn width_scale(&self) -> f32 {
    self.text_scale * if self.palette.face.custom { 1.2 } else { 1.0 }
  }

  fn header(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let tabs = [
      ("Overview", Screen::Overview),
      ("Lookup", Screen::Lookup),
      ("Changes", Screen::Changes),
      ("Alerts", Screen::Alerts),
      ("Servers", Screen::Servers),
      ("Options", Screen::Options),
      ("Help", Screen::Help),
    ];
    let (state, color) = if self.paused {
      ("Paused", palette.warn)
    } else {
      ("Live", palette.good)
    };
    let pause = if self.paused { "Resume" } else { "Pause" };
    let interval = format!("redraw {}", self.redraw());
    let space = AvailableSpace::MaxContent;
    let interval_width = text_base(palette, &self.fonts)
      .child("redraw 100ms")
      .into_any_element()
      .layout_as_root(gpui_kit::size(space, space), window, cx)
      .width;
    let layout = Layout::of(window, cx);
    #[cfg(test)]
    let layout = self.header_layout.unwrap_or(layout);
    let names = |padding, cx: &Context<Self>| {
      div()
        .id("screens")
        .role(Role::TabList)
        .aria_label("Screens")
        .flex()
        .flex_wrap()
        .gap(px(4.0))
        .children(tabs.clone().into_iter().map(|(label, screen)| {
          let is_open = self.screen == screen
            || (matches!(self.screen, Screen::Host(_))
              && screen
                == if self.docs.from_changes.is_some() {
                  Screen::Changes
                } else {
                  Screen::Overview
                })
            || (screen == Screen::Options && self.screen == Screen::Theme);
          let strong = palette.strong;
          // A fault at the watcher shows on the tab, so that it does not hide behind another page.
          let missing = self.settings.waiting().destinations.len();
          let needs_look = screen == Screen::Alerts && (missing > 0 || self.alerts.needs_look());
          #[cfg(test)]
          let needs_look = needs_look || (screen == Screen::Alerts && self.header_layout.is_some());
          let spoken = match (needs_look, missing) {
            (false, _) => label.to_owned(),
            (true, 0) => "Alerts, needs a look".into(),
            (true, 1) => "Alerts, 1 destination is not complete".into(),
            (true, n) => format!("Alerts, {n} destinations are not complete"),
          };
          div()
            .id(label)
            .aria_label(spoken)
            .aria_selected(is_open)
            .border_b_2()
            .border_color(if is_open { palette.accent } else { palette.panel })
            .cursor_pointer()
            .flex()
            .focus_visible(move |style| style.border_color(strong))
            .h(widget::scaled(44.0))
            .min_h(px(44.0))
            .hover(move |style| style.text_color(strong))
            .items_center()
            .occlude()
            .flex_none()
            .px(px(padding))
            .role(Role::Tab)
            .tab_index(0)
            .text_color(if is_open { palette.accent_ink } else { palette.muted })
            .text_size(palette.text_size(19.0))
            .on_click(cx.listener(move |this, _, window, cx| match &screen {
              Screen::Lookup => this.open_lookup(None, window, cx),
              screen => this.go(screen.clone(), window, cx),
            }))
            .child(label)
            .when(needs_look, |tab| {
              tab.child(div().pl(px(6.0)).text_color(palette.warn).child("!"))
            })
            .test_support()
        }))
        .test_support()
    };
    let top = |inline: bool, window: &Window, cx: &Context<Self>| {
      let status = div()
        .flex()
        .flex_wrap()
        .min_w(px(0.0))
        .max_w_full()
        .gap(px(16.0))
        .items_center()
        .text_color(palette.muted)
        .child(
          div()
            .flex()
            .gap(px(8.0))
            .items_center()
            .text_color(color)
            .child(div().bg(color).rounded_full().size(px(8.0)))
            .child(state),
        )
        .child(
          button("pause", pause, palette)
            .occlude()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx)))
            .child(pause)
            .test_support(),
        )
        .children(self.update_chip(cx))
        .child(
          div()
            .id("redraw")
            .aria_label(interval.clone())
            .flex_none()
            .w(interval_width)
            .whitespace_nowrap()
            .when(self.redraw_notice.is_some(), |item| {
              item.bg(palette.wash).text_color(palette.strong)
            })
            .child(interval.clone())
            .child(
              div()
                .absolute()
                .size(px(1.0))
                .overflow_hidden()
                .child(LiveRegion::new("redraw-speech", self.redraw_speech.clone())),
            )
            .when_some(
              self.redraw_notice.as_ref().filter(|(note, _)| !note.is_empty()),
              |item, (note, _)| {
                item.child(
                  div()
                    .absolute()
                    .right(px(0.0))
                    .top(relative(1.0))
                    .mt(px(8.0))
                    .child(gpui_kit::deferred(
                      gpui_kit::anchored()
                        .anchor(gpui_kit::Anchor::TopRight)
                        .snap_to_window_with_margin(px(8.0))
                        .child(
                          div()
                            .id("redraw-note")
                            .aria_label(*note)
                            .bg(palette.panel)
                            .border_2()
                            .border_color(palette.line)
                            .shadow(widget::shadow(palette))
                            .px(px(10.0))
                            .py(px(6.0))
                            .text_size(palette.text_size(18.0))
                            .text_color(palette.strong)
                            .child(*note)
                            .test_support(),
                        ),
                    )),
                )
              },
            )
            .test_support(),
        );
      let content = div()
        .flex()
        .flex_1()
        .flex_wrap()
        .gap_x(px(32.0))
        .gap_y(px(8.0))
        .items_center()
        .justify_between()
        .min_w(px(0.0))
        .pl(px(if layout == Layout::Mac { 20.0 } else { 24.0 }))
        .py(px(12.0))
        .when(matches!(layout, Layout::Mac | Layout::None), |content| {
          content.pr(px(24.0))
        })
        .child(
          div()
            .flex()
            .flex_none()
            .gap(px(10.0))
            .items_center()
            .child(self.orb.header())
            .child(heading("Mako", 16.0, palette).text_color(palette.accent_ink)),
        )
        .when(inline, |content| content.child(names(14.0, cx).flex_1()))
        .child(status);
      div()
        .flex()
        .flex_none()
        .children(left_buttons(layout, palette, window, cx))
        .child(content)
        .children(right_buttons(layout, palette, window, cx))
    };
    let width = window.viewport_size().width;
    let measure = |element: gpui_kit::AnyElement, window: &mut Window, cx: &mut Context<Self>| {
      text_base(palette, &self.fonts)
        .child(element)
        .into_any_element()
        .layout_as_root(gpui_kit::size(space, space), window, cx)
        .width
    };
    let inline = measure(top(true, window, cx).into_any_element(), window, cx) <= width;
    let below = (!inline).then(|| {
      let full = measure(names(14.0, cx).into_any_element(), window, cx);
      let padding = if full <= width - px(48.0) { 14.0 } else { 6.0 };
      div().px(px(24.0)).pb(px(12.0)).child(names(padding, cx))
    });
    let header = div()
      .id("header")
      .bg(palette.panel)
      .border_b_2()
      .border_color(palette.grid)
      .flex()
      .flex_none()
      .flex_col()
      .child(top(inline, window, cx))
      .children(below);
    drag_area(header, cx)
  }

  /// Whether the screen has too many rows to draw them all, and moves its rows by itself.
  fn is_long(&self) -> bool {
    match self.screen {
      Screen::Host(_) => self.docs.is_long(),
      Screen::Changes | Screen::Lookup => true,
      _ => false,
    }
  }

  /// How far a page up or down goes. A few lines stay in view.
  fn page_height(&self, window: &Window, cx: &App) -> Pixels {
    if self.banner.notes.contains_focused(window, cx) {
      return self.updates.notes_scroll.bounds().size.height - line(window) / 2.0;
    }
    let header = widget::scaled(200.0).to_pixels(window.rem_size()).max(px(200.0));
    (window.viewport_size().height - header).max(line(window))
  }

  fn press(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
    let stroke = &event.keystroke;
    let modifiers = stroke.modifiers;
    if modifiers.secondary(cx) && stroke.key == "s" && self.docs.is_editing() {
      self.save_docs(window, cx);
      cx.stop_propagation();
      return;
    }
    if modifiers.control || modifiers.platform || modifiers.alt || modifiers.function {
      return;
    }
    if stroke.key == "escape" && self.shows_setup() && self.cancel_question(window, cx) {
      cx.stop_propagation();
      return;
    }
    if stroke.key == "escape" && self.screen == Screen::Theme {
      self.go(Screen::Options, window, cx);
      cx.stop_propagation();
      return;
    }
    if stroke.key == "escape"
      && self.options.tabs.chosen() == options::Page::Look
      && self.options.themes.cancel(window, cx)
    {
      cx.stop_propagation();
      return;
    }
    if stroke.key == "escape" && std::mem::take(&mut self.options.orb.open) {
      cx.notify();
      return;
    }
    if stroke.key == "escape" && self.options.themes.open.take().is_some() {
      window.focus(&self.focus, cx);
      cx.notify();
      cx.stop_propagation();
      return;
    }
    if stroke.key == "escape" && self.screen == Screen::Overview && self.close_legend(window, cx) {
      cx.stop_propagation();
      return;
    }
    if !self.focus.is_focused(window) {
      let is_typing = self.is_typing(window, cx);
      if stroke.key == "escape" && self.docs.leave_text(window, cx) {
        cx.notify();
        return;
      }
      if self.screen == Screen::Lookup && self.lookup.is_typing(window, cx) {
        // The search keeps the keyboard, also while the rows are one press away.
        match stroke.key.as_str() {
          "down" => self.lookup.step(1, window, cx),
          "escape" if self.lookup.clear(window, cx) => {}
          "escape" => window.focus(&self.focus, cx),
          _ => return,
        }
        cx.notify();
        return;
      }
      if stroke.key == "escape" && self.escape_form(window, cx) {
        cx.stop_propagation();
        return;
      }
      if stroke.key == "escape" && is_typing {
        self.docs.stop_search(window, cx);
        self.host_screen.stop_filter(window, cx);
        window.focus(&self.focus, cx);
        cx.notify();
        return;
      }
      if is_typing || matches!(stroke.key.as_str(), "enter" | "space") {
        return;
      }
    }
    let typed = match &stroke.key_char {
      Some(typed) if stroke.key.chars().count() == 1 => typed.clone(),
      _ if modifiers.shift && stroke.key.chars().count() == 1 => stroke.key.to_uppercase(),
      _ => stroke.key.clone(),
    };
    let key = match typed.as_str() {
      "h" if self.settings.vim_keys() => "left",
      "j" if self.settings.vim_keys() => "down",
      "k" if self.settings.vim_keys() => "up",
      "l" if self.settings.vim_keys() => "right",
      key => key,
    };
    match key {
      "escape" if matches!(self.screen, Screen::Host(_)) && self.host_screen.cancel_drag() => cx.notify(),
      "escape" | "m" => self.go(Screen::Overview, window, cx),
      "a" => self.go(Screen::Alerts, window, cx),
      "t" => self.go(Screen::Changes, window, cx),
      "s" => self.go(Screen::Servers, window, cx),
      "u" => self.open_lookup(None, window, cx),
      "o" | "f2" => self.go(Screen::Options, window, cx),
      "?" | "f1" => self.go(Screen::Help, window, cx),
      "space" => self.toggle_pause(cx),
      "+" | "=" => self.step_redraw(1, event.is_held, cx),
      "-" => self.step_redraw(-1, event.is_held, cx),
      "q" => self.leave(Way::Quit, window, cx),
      key => {
        let handled = match self.screen {
          _ if self.banner.notes.contains_focused(window, cx) => false,
          Screen::Changes => self.press_changes(key, window, cx),
          Screen::Host(_) => self.press_on_host(key, window, cx),
          Screen::Lookup => self.press_on_lookup(key, window, cx),
          Screen::Overview => self.press_on_overview(key, window, cx),
          Screen::Alerts => self.alerts.press(key, window),
          Screen::Options => self.options.press(key, window),
          Screen::Help | Screen::Servers | Screen::Theme => false,
        };
        if !handled {
          match key {
            "down" => self.scroll_by(-line(window), window, cx),
            "end" => self.scroll_by(-END, window, cx),
            "home" => self.scroll_by(END, window, cx),
            "pagedown" => self.scroll_by(-self.page_height(window, cx), window, cx),
            "pageup" => self.scroll_by(self.page_height(window, cx), window, cx),
            "up" => self.scroll_by(line(window), window, cx),
            _ => return,
          }
        }
      }
    }
    cx.stop_propagation();
    cx.notify();
  }

  /// Moves what shows, or the notes in the banner while they have the keyboard. A positive distance goes up.
  fn scroll_by(&self, distance: Pixels, window: &Window, cx: &App) {
    if self.banner.notes.contains_focused(window, cx) {
      return move_by(&self.updates.notes_scroll, distance);
    }
    if self.screen == Screen::Lookup {
      self.lookup.scroll_by(-distance);
      return;
    }
    if self.screen == Screen::Changes {
      self.scroll_changes(-distance);
      return;
    }
    if self.is_long() {
      self.docs.scroll_by(-distance);
      return;
    }
    move_by(&self.scroll, distance);
  }

  /// Catches up with the agents and with the files that Mako shows, also while it is paused.
  fn start_following(&self, window: &Window, cx: &Context<Self>) {
    cx.spawn_in(window, async move |this, cx| {
      loop {
        cx.background_executor().timer(FOLLOW_INTERVAL).await;
        let followed = this.update_in(cx, |this, window, cx| {
          this.follow_agents(cx);
          this.follow_notes(cx);
          this.follow_log(cx);
          if this.screen == Screen::Options {
            this.list_themes(cx);
          } else if this.screen == Screen::Theme {
            this.follow_editor(window, cx);
          }
          if this.themes.follow() {
            this.repaint(window, cx);
          }
        });
        if followed.is_err() {
          return;
        }
      }
    })
    .detach();
  }

  fn start_ticker(&mut self, cx: &Context<Self>) {
    self.show_hosts();
    let mut interval = self.redraw().interval();
    if !self.is_visible {
      interval = interval.max(Duration::from_secs(1));
    }
    // A held key changes the interval without putting off the start of the wait.
    let now = cx.background_executor().now();
    let first = interval.saturating_sub(now.duration_since(*self.last_tick.get_or_insert(now)));
    self.ticker = cx.spawn(async move |this, cx| {
      let mut tick = cx.background_executor().timer(first);
      loop {
        tick.await;
        // Start the next wait before the refresh. Only one tick can come due while it runs.
        tick = cx.background_executor().timer(interval);
        let is_open = this.update(cx, |this, cx| {
          this.last_tick = Some(cx.background_executor().now());
          if !this.paused {
            this.refresh(cx);
          }
        });
        if is_open.is_err() {
          return;
        }
      }
    });
  }

  fn step_redraw(&mut self, by: i8, held: bool, cx: &mut Context<Self>) {
    self.redraw_repeats = if held { self.redraw_repeats.saturating_add(1) } else { 0 };
    let now = self.redraw();
    let steps = if self.redraw_repeats > 10 && now >= Redraw::ONE {
      by * 5
    } else {
      by
    };
    let next = now.shifted(steps);
    let (note, ending) = if mako_config::File::is_set_outside("redraw") {
      ("Set outside Mako, by MAKO_REDRAW", ", set outside Mako by MAKO_REDRAW.")
    } else if next == now && by < 0 {
      ("This is the shortest", ", the shortest.")
    } else if next == now {
      ("This is the longest", ", the longest.")
    } else {
      self.set_redraw(next, cx);
      ("", ".")
    };
    self.redraw_speech.clear();
    let delay = Duration::from_millis(if note.is_empty() { 800 } else { 2000 });
    let timer = cx.spawn(async move |this, cx| {
      cx.background_executor().timer(delay).await;
      let _ = this.update(cx, |this, cx| {
        this.redraw_notice = None;
        this.redraw_speech = format!("Redraw time {}{ending}", this.redraw().spoken());
        cx.notify();
      });
    });
    self.redraw_notice = Some((note, timer));
    cx.notify();
  }

  fn write_redraw(&mut self) -> Result<(), mako_monitor::Error> {
    if let Some((time, _)) = self.pending_redraw.take() {
      self.settings = self.monitor.update_settings(|settings| settings.with_redraw(time))?;
    }
    Ok(())
  }

  #[cfg(test)]
  pub(crate) fn set_text_scale(&mut self, scale: f32, window: &mut Window, cx: &mut Context<Self>) {
    self.text_scale = scale;
    self.repaint(window, cx);
  }
}

impl Render for Mako {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let palette = self.palette;
    if let Some((title, text)) = self.options.setup.importing() {
      return base(&palette, &self.fonts)
        .id("importing")
        .aria_label(title)
        .p(px(32.))
        .child(title)
        .child(text)
        .test_support()
        .into_any_element();
    }
    if let Some(id) = self.docs.from_changes {
      if let Some(host) = self.settings.hosts().iter().find(|host| host.id() == id) {
        if !matches!(&self.screen, Screen::Host(name) if name == host.name()) && !self.docs.is_editing() {
          let name = host.name().clone();
          self.screen = Screen::Host(name.clone());
          self.docs.rename_visit(&name, window, cx);
        }
      } else if !self.docs.is_editing() {
        self.show_screen(Screen::Changes, window, cx);
      }
    }
    self.note_diagrams(cx);
    let width = match self.screen {
      Screen::Alerts | Screen::Help | Screen::Options => Some(px(1000.0)),
      Screen::Changes | Screen::Host(_) | Screen::Lookup | Screen::Servers | Screen::Theme => Some(px(1360.0)),
      Screen::Overview => None,
    };
    let side = self.screen == Screen::Theme && window.viewport_size().width >= px(988.0);
    let screen = match self.screen.clone() {
      Screen::Alerts => self.render_alerts(window, cx).into_any_element(),
      Screen::Changes => self.render_changes(window, cx),
      Screen::Help => self.render_help(cx).into_any_element(),
      Screen::Host(name) if self.is_long() => self.render_long_docs(&name, window, cx),
      Screen::Host(name) => self.render_host(&name, window, cx).into_any_element(),
      Screen::Lookup => self.render_lookup(window, cx),
      Screen::Options => self.render_options(window, cx).into_any_element(),
      Screen::Overview => self.render_overview(window, cx).into_any_element(),
      Screen::Servers => self.render_servers(window, cx).into_any_element(),
      Screen::Theme => self
        .render_theme(cx)
        .when(!side, |page| page.child(self.theme_sample()))
        .into_any_element(),
    };
    let top = div()
      .id("window-top")
      .flex()
      .flex_col()
      .flex_none()
      .max_h((window.viewport_size().height - px(92.0)).max(px(100.0)))
      .overflow_y_scroll()
      .track_scroll(&self.header_scroll)
      .child(self.header(window, cx))
      .children(self.update_banner(window, cx));
    base(&palette, &self.fonts)
      .id("mako")
      .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
        if event.keystroke.key == "escape" && this.sizing.cancel_drag() {
          cx.stop_propagation();
          cx.notify();
          return;
        }
        if this.diagram_key(event, window, cx) {
          return;
        }
        if this.options.font.open && this.font_key(&event.keystroke.key, window, cx) {
          cx.stop_propagation();
          return;
        }
        if this.docs.clear_visit() {
          cx.notify();
        }
      }))
      .on_mouse_down(
        gpui_kit::MouseButton::Left,
        cx.listener(|this, _, _, cx| {
          if this.docs.clear_visit() {
            cx.notify();
          }
        }),
      )
      .on_key_down(cx.listener(Self::press))
      .track_focus(&self.focus)
      .child(
        div()
          .id("top-area")
          .relative()
          .flex_none()
          .child(top)
          .child(scroll::page(&self.header_scroll)),
      )
      .children(self.error.clone().map(|error| {
        div()
          .id("settings-error")
          .role(Role::Alert)
          .aria_label(error.clone())
          .test_support()
          .border_b_2()
          .border_color(palette.warn)
          .flex()
          .flex_none()
          .gap(px(16.0))
          .items_center()
          .px(px(24.0))
          .py(px(8.0))
          .text_color(palette.warn)
          .child(div().flex_1().min_w(px(0.0)).child(error))
          .child(
            button("dismiss", "Dismiss", &palette)
              .on_click(cx.listener(|this, _, _, cx| {
                this.error = None;
                cx.notify();
              }))
              .child("Dismiss"),
          )
      }))
      .children(self.size_notice(cx))
      .children(self.theme_bar(cx))
      .child(if self.is_long() {
        div().flex_1().min_h(px(0.0)).child(screen).into_any_element()
      } else {
        let page = div()
          .id("screen")
          .overflow_y_scroll()
          .restrict_scroll_to_axis()
          .track_scroll(&self.scroll)
          .child(
            div()
              .flex()
              .flex_col()
              .gap(px(24.0))
              .when_some(width, |page, width| page.max_w(width))
              .mx_auto()
              .p(px(24.0))
              .w_full()
              .child(screen),
          )
          .size_full();
        let page = div().flex_1().min_h(px(0.0)).relative().child(page);
        let page = page.child(scroll::page(&self.scroll));
        if side {
          div()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .max_w(px(1360.0))
            .mx_auto()
            .child(page.min_w(px(0.0)))
            .child(
              div()
                .w(px(440.0))
                .flex()
                .flex_col()
                .pr(px(16.0))
                .pt(px(24.0))
                .child(scroll::upright(
                  "sample-bar",
                  div().id("sample-area").child(self.theme_sample()),
                  &self.theme_editor.as_ref().unwrap().sample_scroll,
                )),
            )
            .into_any_element()
        } else {
          page.into_any_element()
        }
      })
      .children(self.diagram_view(window, cx))
      .children(self.watch_edge(cx))
      .into_any_element()
  }
}

fn base(palette: &Palette, fonts: &Fonts) -> gpui_kit::Div {
  text_base(palette, fonts)
    .bg(palette.ground)
    .flex()
    .flex_col()
    .size_full()
    .text_color(palette.text)
}

/// Whether Mako is dark in this mode.
const fn is_dark(mode: Mode, system: WindowAppearance) -> bool {
  match mode {
    Mode::Dark => true,
    Mode::Light => false,
    Mode::System => matches!(system, WindowAppearance::Dark | WindowAppearance::VibrantDark),
  }
}

fn line(window: &Window) -> Pixels {
  widget::scaled(60.0).to_pixels(window.rem_size())
}

fn move_by(handle: &ScrollHandle, distance: Pixels) {
  let offset = handle.offset();
  let y = (offset.y + distance).clamp(-handle.max_offset().y, px(0.0));
  handle.set_offset(point(offset.x, y));
}

fn text_base(palette: &Palette, fonts: &Fonts) -> gpui_kit::Div {
  div()
    .font(fonts.text_font(palette.face.custom))
    .line_height(relative(1.1))
    .text_size(palette.text_size(20.0))
}
