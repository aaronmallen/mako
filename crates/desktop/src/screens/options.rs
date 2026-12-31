mod font;
mod needed;
mod orb;
mod redraw;
pub(crate) mod setup;
mod themes;

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
  App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Rgba, SharedString,
  StatefulInteractiveElement, Styled, Task, TestSupportExt, Window,
  base::A11yDisabledExt,
  component::input::{Input, InputEvent, InputState},
  div,
  prelude::FluentBuilder,
  px,
};
use log::LevelFilter;
use mako_config::{
  Clock, DiskScale, File, GraphStyle, History, InstallUpdates, Layout, Mode, NetworkScale, NetworkUnits, Settings,
  Temperature, TextSize, Units,
};

use crate::{
  app::Mako,
  widget::{button, heading, panel, panel_header, segment},
};

const ON_OFF: [(&str, bool); 2] = [("On", true), ("Off", false)];

impl Mako {
  pub(crate) fn render_options(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    self.prepare_needed(window, cx);
    let settings = &self.settings;
    let appearance = [
      self.option(
        "Mode",
        "System follows your computer’s light or dark setting",
        settings.mode(),
        &[("System", Mode::System), ("Dark", Mode::Dark), ("Light", Mode::Light)],
        Settings::with_mode,
        cx,
      ),
      self.theme_option(true, cx),
      self.theme_option(false, cx),
      self.font_option(cx),
      self.option(
        "Text size",
        "Buttons and rows grow with it",
        settings.text_size(),
        &[
          ("85%", TextSize::Small),
          ("100%", TextSize::Normal),
          ("115%", TextSize::Large),
          ("130%", TextSize::VeryLarge),
          ("150%", TextSize::Largest),
        ],
        Settings::with_text_size,
        cx,
      ),
      self.option(
        "Pixel titles",
        "Off draws titles in the font above",
        settings.pixel_titles(),
        &ON_OFF,
        Settings::with_pixel_titles,
        cx,
      ),
      self.orb_option(cx),
      self.option(
        "Clock",
        "How times are shown",
        settings.clock().clone(),
        &[("24h", Clock::TwentyFour), ("12h", Clock::Twelve)],
        Settings::with_clock,
        cx,
      ),
      self.option(
        "Temperature",
        "Unit for CPU and GPU temperatures",
        settings.temperature(),
        &[
          ("°C", Temperature::Celsius),
          ("°F", Temperature::Fahrenheit),
          ("K", Temperature::Kelvin),
        ],
        Settings::with_temperature,
        cx,
      ),
      self.option(
        "Graph style",
        "Smooth draws each line as it is. Pixel draws it in hard pixel steps. Pointing at a graph shows its values in \
         both",
        settings.graph_style(),
        &[("Smooth", GraphStyle::Smooth), ("Pixel", GraphStyle::SixteenBit)],
        Settings::with_graph_style,
        cx,
      ),
      self.option(
        "Sizes",
        "Base 2 shows GiB, base 10 shows GB",
        settings.units(),
        &[("Base 2", Units::Binary), ("Base 10", Units::Decimal)],
        Settings::with_units,
        cx,
      ),
    ];
    let refresh = [
      self.redraw_option(cx),
      self.option(
        "Update in the background",
        "Keep collecting while the window is hidden",
        settings.background_update(),
        &ON_OFF,
        Settings::with_background_update,
        cx,
      ),
      self.option(
        "Keep history for",
        "Older readings are dropped from the local database",
        settings.history(),
        &[
          ("7d", History::Week),
          ("30d", History::Month),
          ("90d", History::Quarter),
        ],
        Settings::with_history,
        cx,
      ),
    ];
    let host = [
      self.option(
        "Disk I/O scale",
        "Auto fits the graph to recent activity. Fixed tops out at 200 MB/s",
        settings.disk_scale(),
        &[("Auto", DiskScale::Auto), ("Fixed", DiskScale::Fixed)],
        Settings::with_disk_scale,
        cx,
      ),
      self.option(
        "Network scale",
        "Auto fits each direction. Shared uses one scale for down and up. Fixed uses the maximum you set",
        settings.network_scale(),
        &[
          ("Auto", NetworkScale::Auto),
          ("Shared", NetworkScale::Shared),
          ("Fixed", NetworkScale::Fixed),
        ],
        Settings::with_network_scale,
        cx,
      ),
      self.network_maximum(cx),
      self.option(
        "Network rates in",
        "Bytes shows MB/s. Bits shows Mbit/s",
        settings.network_units(),
        &[("Bytes", NetworkUnits::Bytes), ("Bits", NetworkUnits::Bits)],
        Settings::with_network_units,
        cx,
      ),
    ];
    let input = [
      self.option(
        "Vim keys",
        "Use h, j, k and l to move",
        settings.vim_keys(),
        &ON_OFF,
        Settings::with_vim_keys,
        cx,
      ),
      self.option(
        "Log level",
        "How much the app writes to its log",
        settings.log_level(),
        &[
          ("Error", LevelFilter::Error),
          ("Warn", LevelFilter::Warn),
          ("Info", LevelFilter::Info),
          ("Debug", LevelFilter::Debug),
        ],
        Settings::with_log_level,
        cx,
      ),
    ];
    let updates = [
      self.option(
        "Check for updates automatically",
        "Looks once a day for a new Mako and for new agents. While this is off, no host is marked as behind",
        settings.check_for_updates(),
        &ON_OFF,
        Settings::with_check_for_updates,
        cx,
      ),
      self.option(
        "When a Mako update is found",
        "For Mako itself, not its agents. Ask first, or download it and install when you quit Mako. An agent updates only \
         when you press Update on its host",
        settings.install_updates(),
        &[
          ("Ask me", InstallUpdates::Ask),
          ("Install on quit", InstallUpdates::OnQuit),
        ],
        Settings::with_install_updates,
        cx,
      ),
    ];
    let (version, status, is_bad, buttons) = self.update_status(cx);
    let color = if is_bad { self.palette.warn } else { self.palette.muted };
    let status = self
      .option_row(version, status, color)
      .child(div().flex().flex_wrap().gap(px(8.0)).children(buttons));
    div()
      .flex()
      .flex_col()
      .gap(px(24.0))
      .child(heading("Options", 18.0, &self.palette))
      .child(self.group("Appearance", appearance))
      .child(self.group("Refresh and history", refresh))
      .child(self.group("Host view", host))
      .child(self.group("Input and logging", input))
      .child(self.docs_options(cx))
      .child(self.setup_options(cx))
      .child(self.group("Overview", [self.graph_layout(cx)]))
      .child(self.group("Updates", std::iter::once(status).chain(updates)))
  }

  fn graph_layout(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let is_default = *self.settings.overview() == Layout::default();
    let hint = if is_default {
      "Mako remembers how you arrange the graphs. The layout is at its default now."
    } else {
      "Mako remembers how you arranged the graphs. Reset puts every tab back in one graph, in the first order."
    };
    self.option_row("Graph layout", hint, palette.muted).child(
      button("reset-layout", "Reset layout", palette)
        .px(px(16.0))
        .when(is_default, |button| palette.disabled(button.cursor_default(), 0.35))
        .when(!is_default, |button| {
          button.on_click(cx.listener(|this, _, window, cx| {
            this.change_settings(|settings| settings.with_overview(Layout::default()), window, cx);
          }))
        })
        .child("Reset layout")
        .test_support(),
    )
  }

  fn group(&self, title: &'static str, options: impl IntoIterator<Item = Div>) -> Div {
    panel(&self.palette)
      .child(
        panel_header(&self.palette)
          .border_b_0()
          .child(heading(title, 13.0, &self.palette)),
      )
      .children(options)
  }

  fn network_maximum(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let input = &self.options.network_maximum;
    let is_saved = input.read(cx).value().trim() == self.settings.network_maximum().to_string();
    let (hint, color) = if is_saved {
      ("In Mbit/s. Used when Network scale is Fixed", palette.muted)
    } else {
      ("Type a whole number of Mbit/s, from 1 to 999999", palette.warn)
    };
    self.option_row("Fixed network maximum", hint, color).child(
      div()
        .bg(palette.ground)
        .border_2()
        .border_color(palette.line)
        .w(palette.text_width(120.0))
        .child(
          Input::new(input)
            .appearance(false)
            .aria_label("Fixed network maximum")
            .h(crate::widget::scaled(40.0))
            .min_h(px(40.0))
            .text_size(palette.text_size(19.0)),
        ),
    )
  }

  fn option<T: Clone + PartialEq + 'static>(
    &self,
    label: &'static str,
    hint: &'static str,
    now: T,
    choices: &[(&str, T)],
    set: fn(Settings, T) -> Settings,
    cx: &Context<Self>,
  ) -> Div {
    let palette = &self.palette;
    let last = choices.len() - 1;
    let key = match label {
      "Text size" => Some("text_size"),
      "Pixel titles" => Some("pixel_titles"),
      _ => None,
    }
    .filter(|key| File::is_set_outside(key));
    self
      .option_row(label, hint, palette.muted)
      .child(
        div()
          .border_2()
          .border_color(palette.line)
          .flex()
          .flex_wrap()
          .children(choices.iter().enumerate().map(|(index, (name, value))| {
            let (name, value) = (SharedString::from((*name).to_owned()), value.clone());
            let id = SharedString::from(format!("{label}: {name}"));
            segment(id, name, value == now, index == last, palette)
              .when(key.is_none(), |button| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                  if matches!(label, "Text size" | "Pixel titles") {
                    this.options.reveal.set(Some(label));
                  }
                  this.change_settings(|settings| set(settings, value.clone()), window, cx);
                }))
              })
              .test_support()
              .a11y_disabled(key.is_some())
          })),
      )
      .children(key.map(|key| self.outside_tag(key)))
  }

  /// The name of an option and what it does, for the choices to follow.
  fn option_row(&self, label: impl Into<SharedString>, hint: impl Into<SharedString>, color: Rgba) -> Div {
    let palette = &self.palette;
    let label = label.into();
    div()
      .border_color(palette.grid)
      .border_t_2()
      .relative()
      .when(
        self.options.reveal.get().is_some_and(|target| target == label.as_ref()),
        |row| {
          self.options.reveal.set(None);
          row.child(self.scroll_into_view(&Rc::new(Cell::new(true))))
        },
      )
      .flex()
      .flex_wrap()
      .gap_x(px(24.0))
      .gap_y(px(8.0))
      .items_center()
      .justify_between()
      .px(px(20.0))
      .py(px(12.0))
      .child(
        div()
          .flex()
          .flex_auto()
          .flex_col()
          .gap(px(2.0))
          .w(palette.text_width(280.0))
          .min_w(px(0.0))
          .max_w_full()
          .child(div().text_color(palette.strong).child(label))
          .child(
            div()
              .text_color(color)
              .text_size(palette.text_size(18.0))
              .child(hint.into()),
          ),
      )
  }

  fn outside_tag(&self, key: &str) -> impl IntoElement + use<> {
    let tag = format!("Set outside Mako, by MAKO_{}", key.to_uppercase());
    div()
      .id(SharedString::from(format!("{key}-outside")))
      .aria_label(tag.clone())
      .text_color(self.palette.muted)
      .child(tag)
      .test_support()
  }
}

pub struct OptionsScreen {
  pub(crate) font: font::Choices,
  pub(crate) holding: Option<Task<()>>,
  needed: needed::Needed,
  network_maximum: Entity<InputState>,
  pub(crate) orb: orb::Choices,
  redraw_minus: gpui_kit::FocusHandle,
  redraw_plus: gpui_kit::FocusHandle,
  reveal: Cell<Option<&'static str>>,
  pub(crate) setup: setup::Setup,
  pub(crate) themes: themes::Choices,
}

impl OptionsScreen {
  pub fn new(settings: &Settings, window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let maximum = settings.network_maximum().to_string();
    let network_maximum = cx.new(|cx| InputState::new(window, cx).default_value(maximum));
    cx.subscribe_in(
      &network_maximum,
      window,
      |this, input, event: &InputEvent, window, cx| {
        if !matches!(event, InputEvent::Change) {
          return;
        }
        let maximum = input.read(cx).value().trim().parse::<u32>().ok();
        if let Some(maximum) = maximum.filter(|maximum| (1..1_000_000).contains(maximum)) {
          this.change_settings(|settings| settings.with_network_maximum(maximum), window, cx);
        }
        cx.notify();
      },
    )
    .detach();
    Self {
      font: font::Choices::new(window, cx),
      holding: None,
      needed: needed::Needed::default(),
      network_maximum,
      orb: orb::Choices::new(settings, window, cx),
      redraw_minus: cx.focus_handle().tab_index(0).tab_stop(true),
      redraw_plus: cx.focus_handle().tab_index(0).tab_stop(true),
      reveal: Cell::new(None),
      setup: setup::Setup::new(window, cx),
      themes: themes::Choices::new(window, cx),
    }
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.network_maximum.focus_handle(cx).is_focused(window)
      || self.font.filter.focus_handle(cx).is_focused(window)
      || self.setup.typed.focus_handle(cx).is_focused(window)
      || self.themes.filter.focus_handle(cx).is_focused(window)
      || self.themes.name.focus_handle(cx).is_focused(window)
  }
}
