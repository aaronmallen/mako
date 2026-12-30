use std::{
  cell::Cell,
  collections::{HashMap, HashSet},
  rc::Rc,
};

use gpui_kit::{
  AnyElement, AppContext, Bounds, Context, Div, DragMoveEvent, FocusHandle, FontWeight, InteractiveElement,
  IntoElement, MouseMoveEvent, ParentElement, Pixels, Render, Rgba, Role, SharedString, Stateful,
  StatefulInteractiveElement, Styled, Task, TestSupportExt, Window, component::tooltip::Tooltip, deferred, div,
  prelude::FluentBuilder, px, relative,
};
use mako_config::Place;
use mako_model::{Metric, Reading, Snapshot};
use mako_monitor::{AgentUpdate, HostState, LIVE_WINDOW_MS, Status};
use mako_sources::Stop;

use super::{Screen, agent_update::is_refused};
use crate::{
  app::Mako,
  chart::{Frame, Line, chart, spot},
  format,
  icon::{self, Icon, gem, icon},
  palette::Palette,
  tip::{Mark, Pointer, tip},
  widget::{TEXT_FONT, arrows, bar, button, count, heading, panel, segment, strong, toggled},
};

/// The space between graphs.
const GAP: f32 = 24.0;
const GRAPH_HEIGHT: f32 = 240.0;
/// How many heights a line can have in 16-bit.
const GRAPH_STEPS: u8 = 70;
const LEGEND_SIZE: usize = 4;
/// About 22 characters.
const NAME_WIDTH: f32 = 168.0;
/// The least width of a graph that shares its row.
const NARROWEST: f32 = 340.0;
const POINTS: i64 = 120;
/// The share of the table each column takes, from Host to Load.
const WIDTHS: [f32; 9] = [0.22, 0.13, 0.055, 0.1, 0.1, 0.1, 0.1, 0.125, 0.07];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Column {
  Cores,
  Metric(Metric),
  Name,
}

struct History {
  hosts: Vec<(String, Vec<Reading>)>,
  range: Range,
  span: (i64, i64),
}

impl Mako {
  /// Loads the readings a long range needs, once per point of its chart. Only Overview shows them.
  pub(crate) fn load_history(&mut self, cx: &mut Context<Self>) {
    let range = self.overview.range;
    if range == Range::Live || self.screen != Screen::Overview {
      return;
    }
    let span = range.span(self.captured_at);
    let is_current =
      |history: &History| history.range == range && history.span == span && history.hosts.len() == self.hosts.len();
    if self.overview.loading.is_some() || self.overview.history.as_ref().is_some_and(is_current) {
      return;
    }
    let names: Vec<String> = self.hosts.iter().map(|host| host.host().name().clone()).collect();
    let monitor = self.monitor.clone();
    let load = cx.background_executor().spawn(async move {
      names
        .into_iter()
        .map(|name| {
          let readings = monitor.history(&name, span.0, span.1, POINTS)?;
          Ok((name, readings))
        })
        .collect::<Result<Vec<_>, mako_monitor::Error>>()
    });
    self.overview.loading = Some(cx.spawn(async move |this, cx| {
      let loaded = load.await;
      let _ = this.update(cx, |this, cx| {
        this.overview.loading = None;
        match loaded {
          Ok(hosts) => {
            this.overview.history = Some(History {
              hosts,
              range,
              span,
            });
          }
          Err(error) => this.error = Some(error.to_string().into()),
        }
        cx.notify();
      });
    }));
  }

  pub(crate) fn press_on_overview(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let names: Vec<String> = self
      .sorted_hosts()
      .iter()
      .map(|host| host.host().name().clone())
      .collect();
    let at = self
      .overview
      .selected
      .as_ref()
      .and_then(|selected| names.iter().position(|name| name == selected));
    let next = match key {
      "down" => at.map_or(0, |at| (at + 1).min(names.len().saturating_sub(1))),
      "up" => at.map_or(0, |at| at.saturating_sub(1)),
      "enter" => {
        if let Some(at) = at {
          self.go(Screen::Host(names[at].clone()), window, cx);
        }
        return true;
      }
      _ => return false,
    };
    self.overview.selected = names.get(next).cloned();
    if let Some(focus) = names.get(next).and_then(|name| self.overview.focus.get(name)) {
      window.focus(focus, cx);
    }
    true
  }

  pub(crate) fn render_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    if !cx.has_active_drag() {
      self.overview.dragging = None;
      self.overview.landing = None;
    }
    self.follow_focus(window, cx);
    let palette = self.palette;
    let up = self.hosts.iter().filter(|host| host.is_up()).count();
    let clock = format::clock(self.captured_at, self.settings.clock());
    let width = f32::from(window.viewport_size().width) - 2.0 * GAP;
    let fitting = ((width + GAP) / (NARROWEST + GAP)).floor().max(1.0) as usize;
    let rows = self
      .settings
      .overview()
      .rows()
      .iter()
      .flat_map(|row| row.chunks(fitting));
    let metric = name(self.legend_metric());
    let readout = if self.overview.hover.is_some() {
      format!("Cursor values for {metric}. Click a host to hide its line")
    } else {
      format!("Latest values for {metric}. Click a host to hide its line")
    };
    div()
      .flex()
      .flex_col()
      .gap(px(GAP))
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap(px(12.0))
          .items_center()
          .justify_between()
          .child(
            div()
              .id("hosts-up")
              .aria_label(format!("{up} of {} hosts up", self.hosts.len()))
              .text_color(palette.muted)
              .child(format!("{up} of {} hosts up · updated {clock}", self.hosts.len()))
              .test_support(),
          )
          .child(self.ranges(cx)),
      )
      .when(!self.hosts.is_empty(), |page| {
        page.child(
          div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .items_end()
            .child(self.legend(cx))
            .child(div().text_color(palette.muted).text_size(px(17.0)).child(readout)),
        )
      })
      .children(rows.map(|row| {
        div()
          .flex()
          .gap(px(GAP))
          .items_start()
          .children(row.iter().map(|tabs| self.graph(tabs, row.len(), window, cx).flex_1()))
      }))
      .child(self.host_table(cx))
  }

  /// Splits a tab out of its graph, merges it into another or gives it another place among its neighbors.
  fn drop_tab(&mut self, tab: Metric, onto: Metric, place: Place, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(layout) = self.settings.overview().moved(tab, onto, place) {
      self.change_settings(|settings| settings.with_overview(layout), window, cx);
      self.overview.open(tab);
    }
    cx.notify();
  }

  /// The places where a dragged tab can split out next to a graph.
  fn drop_zones(&self, tab: Metric, tabs: &[Metric], row: usize, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let onto = tabs[0];
    let zone = |label: &'static str, place: Place| {
      let is_open = self.settings.overview().moved(tab, onto, place).is_some();
      let is_side = matches!(place, Place::Left | Place::Right);
      let accent = palette.accent;
      let lit = palette.wash.blend(Rgba {
        a: 0.3,
        ..accent
      });
      div()
        .id(SharedString::from(format!("{label}: {}", name(onto))))
        .bg(palette.wash)
        .border_2()
        .border_color(accent)
        .border_dashed()
        .flex()
        .items_center()
        .justify_center()
        .text_color(palette.accent_ink)
        .text_size(px(19.0))
        .when(!is_open, |zone| zone.opacity(0.3))
        .when(is_open, |zone| {
          zone
            .drag_over::<Tab>(move |style, _, _, _| style.bg(lit))
            .on_drop(cx.listener(move |this, tab: &Tab, window, cx| this.drop_tab(tab.metric, onto, place, window, cx)))
        })
        .child(if is_side && !is_open && row >= 3 {
          "Row is full"
        } else {
          label
        })
    };
    let share = relative(0.26);
    div()
      .absolute()
      .bottom_0()
      .flex()
      .flex_col()
      .gap(px(6.0))
      .left_0()
      .p(px(6.0))
      .right_0()
      .top_0()
      .child(zone("Above", Place::Above).h(share).w_full().test_support())
      .child(
        div()
          .flex()
          .flex_1()
          .gap(px(6.0))
          .justify_between()
          .child(zone("Left", Place::Left).h_full().w(share).test_support())
          .child(zone("Right", Place::Right).h_full().w(share).test_support()),
      )
      .child(zone("Below", Place::Below).h(share).w_full().test_support())
  }

  /// Makes the row with the keyboard focus the selected one.
  fn follow_focus(&mut self, window: &Window, cx: &Context<Self>) {
    let names = self.hosts.iter().map(|host| host.host().name());
    let mut before = std::mem::take(&mut self.overview.focus);
    let focus = names.map(|name| {
      let focus = before
        .remove(name)
        .unwrap_or_else(|| cx.focus_handle().tab_index(0).tab_stop(true));
      (name.clone(), focus)
    });
    self.overview.focus = focus.collect();
    let focused = self.overview.focus.iter().find(|(_, focus)| focus.is_focused(window));
    if focused.is_some() || !self.focus.is_focused(window) {
      self.overview.selected = focused.map(|(name, _)| name.clone());
    }
  }

  fn gpu_note(&self) -> Option<String> {
    let names: Vec<&str> = self
      .hosts
      .iter()
      .filter(|host| {
        host
          .snapshot()
          .as_ref()
          .is_some_and(|snapshot| snapshot.gpus().is_empty())
      })
      .map(|host| host.host().name().as_str())
      .collect();
    match names[..] {
      [] => None,
      [only] => Some(format!("{only} reports no GPU, so it has no line here.")),
      [ref rest @ .., last] => Some(format!(
        "{} and {last} report no GPU, so they have no line here.",
        rest.join(", ")
      )),
    }
  }

  /// One graph of the overview, with its tabs.
  fn graph(&self, tabs: &[Metric], row: usize, window: &Window, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let metric = self.overview.metric(tabs);
    let (title, subtitle) = describe(metric);
    let note = (metric == Metric::Gpu).then(|| self.gpu_note()).flatten();
    panel(palette).child(self.metric_tabs(tabs, cx)).child(
      div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .px(px(24.0))
        .py(px(20.0))
        .relative()
        .child(
          div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(heading(title, 15.0, palette))
            .child(div().text_color(palette.muted).child(subtitle)),
        )
        .child(self.plot(metric, window, cx))
        .children(note.map(|note| div().text_color(palette.muted).text_size(px(18.0)).child(note)))
        .children(self.overview.dragging.map(|tab| self.drop_zones(tab, tabs, row, cx))),
    )
  }

  fn host_row(&self, host: &HostState, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let name = host.host().name().clone();
    let is_up = host.is_up();
    let notice = self.agent_notice(host).filter(|notice| notice.tone.has_mark());
    let has_gone = host
      .agent()
      .as_ref()
      .is_some_and(|agent| *agent.update() == AgentUpdate::NotBack);
    let snapshot = host.snapshot().as_ref();
    let reading = snapshot.map(|snapshot| snapshot.reading());
    let share = |metric: Metric| -> AnyElement {
      let Some(reading) = &reading else {
        return div().into_any_element();
      };
      let Some(value) = reading.value(metric) else {
        return div().text_color(palette.muted).child("n/a").into_any_element();
      };
      div()
        .flex()
        .gap(px(10.0))
        .items_center()
        .child(bar(value, palette))
        .child(div().min_w(px(44.0)).text_right().child(format::percent(value)))
        .into_any_element()
    };
    let cpu = if reading.is_none() {
      let text = match (host.status(), host.last_seen()) {
        (
          Status::CertificateChanged {
            ..
          },
          _,
        ) => "certificate changed".to_owned(),
        (
          Status::Stopped {
            stop, ..
          },
          _,
        ) => match stop {
          Stop::KeyOwner => "needs the key owner".to_owned(),
          Stop::Other => "stopped".to_owned(),
          Stop::PlainHttp => "http:// address".to_owned(),
        },
        (Status::Restarting(_), _) => "restarting".to_owned(),
        (Status::Offline(_), _) if has_gone => "not back after its update".to_owned(),
        (Status::Offline(_), _) if is_refused(host) => "agent too old".to_owned(),
        (_, Some(at)) => format!(
          "last seen {}",
          format::moment(at, self.captured_at, self.settings.clock())
        ),
        (Status::Pending, None) => host.detail().clone(),
        (_, None) => "never seen".to_owned(),
      };
      div()
        .text_color(palette.muted)
        .whitespace_nowrap()
        .child(text)
        .into_any_element()
    } else {
      share(Metric::Cpu)
    };
    let (updates, actions) = snapshot.map(Snapshot::app_counts).unwrap_or_default();
    let app_words = describe_apps(updates, actions);
    let app_count = |id: &str, shape: &'static Icon, count: usize, color: Rgba| {
      let words = SharedString::from(app_words.clone());
      (count > 0).then(|| {
        div()
          .id(SharedString::from(format!("{id}-{name}")))
          .aria_label(count.to_string())
          .flex()
          .flex_none()
          .font_weight(FontWeight::NORMAL)
          .gap(px(4.0))
          .items_center()
          .text_color(color)
          .tooltip(move |window, cx| Tooltip::new(words.clone()).build(window, cx))
          .child(icon(shape, color))
          .child(count.to_string())
          .test_support()
      })
    };
    let units = self.settings.network_units();
    let network = reading.as_ref().map(|reading| {
      format!(
        "↓ {} ↑ {}",
        format::short_traffic(reading.download().unwrap_or_default(), units),
        format::short_traffic(reading.upload().unwrap_or_default(), units)
      )
    });
    let load = reading
      .as_ref()
      .map(|reading| reading.load().map_or_else(|| "n/a".into(), |load| format!("{load:.2}")));
    let wash = palette.wash;
    let is_selected = self.overview.selected.as_ref() == Some(&name);
    row(palette)
      .id(SharedString::from(format!("host-{name}")))
      .aria_label(match (&notice, app_words.is_empty()) {
        (Some(notice), _) => format!("Open {name}, {}", notice.spoken()),
        (None, false) => format!("Open {name}, {app_words}"),
        (None, true) => format!("Open {name}"),
      })
      .aria_selected(is_selected)
      .cursor_pointer()
      .focus_visible(move |style| style.bg(wash))
      .hover(move |style| style.bg(wash))
      .on_click({
        let name = name.clone();
        cx.listener(move |this, _, window, cx| this.go(Screen::Host(name.clone()), window, cx))
      })
      .role(Role::Button)
      .tab_index(0)
      .when(is_selected, |row| row.bg(wash))
      .child(
        strong(cell(WIDTHS[0], 24.0, 12.0))
          .flex()
          .gap(px(10.0))
          .items_center()
          .child(div().flex_none().when(!is_up, |gem| gem.opacity(0.6)).child(gem(
            14.0,
            if is_up {
              palette.gem(host.host().color())
            } else {
              palette.muted
            },
          )))
          .child(
            div()
              .max_w(px(NAME_WIDTH))
              .min_w(px(0.0))
              .truncate()
              .when(!is_up, |name| name.text_color(palette.muted))
              .child(name.clone()),
          )
          .children(notice.and_then(|notice| self.agent_mark(&name, &notice, is_selected)))
          .children(app_count("app-updates", &icon::UPDATE, updates, palette.accent_ink))
          .children(app_count("app-actions", &icon::ACTION, actions, palette.warn)),
      )
      .child(cell(WIDTHS[1], 12.0, 12.0).flex().child(self.source_badge(host)))
      .child(
        cell(WIDTHS[2], 12.0, 12.0)
          .text_right()
          .children(snapshot.map(|snapshot| snapshot.core_count().to_string())),
      )
      .child(cell(WIDTHS[3], 12.0, 12.0).child(cpu))
      .child(cell(WIDTHS[4], 12.0, 12.0).child(share(Metric::Gpu)))
      .child(cell(WIDTHS[5], 12.0, 12.0).child(share(Metric::Memory)))
      .child(cell(WIDTHS[6], 12.0, 12.0).child(share(Metric::Disk)))
      .child(
        cell(WIDTHS[7], 12.0, 12.0)
          .flex()
          .justify_end()
          .children(network.map(|network| arrows(&network, palette.text))),
      )
      .child(cell(WIDTHS[8], 12.0, 24.0).text_right().children(load))
      .test_support()
      .when_some(self.overview.focus.get(&name), |row, focus| row.track_focus(focus))
  }

  fn host_table(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let columns = [
      ("Host", Some(Column::Name), 24.0, false),
      ("Source", None, 12.0, false),
      ("Cores", Some(Column::Cores), 12.0, true),
      ("CPU", Some(Column::Metric(Metric::Cpu)), 12.0, false),
      ("GPU", Some(Column::Metric(Metric::Gpu)), 12.0, false),
      ("Memory", Some(Column::Metric(Metric::Memory)), 12.0, false),
      ("Disk", Some(Column::Metric(Metric::Disk)), 12.0, false),
      ("Network", Some(Column::Metric(Metric::Network)), 12.0, true),
      ("Load", Some(Column::Metric(Metric::Load)), 12.0, true),
    ];
    let head = row(palette)
      .border_t_0()
      .text_color(palette.muted)
      .children(
        columns
          .into_iter()
          .zip(WIDTHS)
          .map(|((label, column, left, is_right), width)| {
            let right = if label == "Load" { 24.0 } else { 12.0 };
            let cell = cell(width, left, right)
              .flex()
              .when(is_right, |cell| cell.justify_end());
            match column {
              Some(column) => cell.child(self.sort_button(label, column, cx)).into_any_element(),
              None => cell.items_center().child(label).into_any_element(),
            }
          }),
      );
    let hosts = self.sorted_hosts();
    panel(palette)
      .child(
        div()
          .border_b_2()
          .border_color(palette.grid)
          .flex()
          .flex_wrap()
          .gap(px(12.0))
          .items_center()
          .px(px(24.0))
          .py(px(16.0))
          .child(heading("Hosts", 13.0, palette))
          .child(count(hosts.len().to_string(), palette))
          .child(
            div()
              .ml_auto()
              .text_color(palette.muted)
              .text_size(px(18.0))
              .child("Click a host for its full btop view"),
          ),
      )
      .when(hosts.is_empty(), |panel| {
        panel.child(
          div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .items_center()
            .p(px(48.0))
            .child(heading("No hosts yet", 15.0, palette))
            .child(
              button("first-host", "Add a host", palette)
                .bg(palette.accent)
                .on_click(cx.listener(|this, _, window, cx| {
                  this.go(Screen::Servers, window, cx);
                  this.open_form(window, cx);
                }))
                .text_color(palette.on_accent)
                .child("+ Add host")
                .test_support(),
            ),
        )
      })
      .when(!hosts.is_empty(), |panel| {
        panel.child(
          div().id("hosts").overflow_x_scroll().restrict_scroll_to_axis().child(
            div()
              .min_w(px(1280.0))
              .text_size(px(19.0))
              .w_full()
              .child(head)
              .children(hosts.into_iter().map(|host| self.host_row(host, cx))),
          ),
        )
      })
  }

  fn legend(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let mut entries: Vec<_> = self.hosts.iter().map(|host| self.legend_entry(host, cx)).collect();
    let rest = entries.split_off(entries.len().min(LEGEND_SIZE));
    let hidden = self
      .hosts
      .iter()
      .skip(LEGEND_SIZE)
      .filter(|host| self.overview.hidden.contains(host.host().name()))
      .count();
    let more = match hidden {
      0 => format!("+{} more", rest.len()),
      hidden => format!("+{} more · {hidden} hidden", rest.len()),
    };
    let is_open = self.overview.legend_open;
    div()
      .flex()
      .flex_wrap()
      .gap(px(8.0))
      .justify_end()
      .children(entries)
      .when(!rest.is_empty(), |legend| {
        legend.child(
          div()
            .relative()
            .child(
              button("more-hosts", more.clone(), palette)
                .aria_expanded(is_open)
                .on_click(cx.listener(|this, _, _, cx| {
                  this.overview.legend_open = !this.overview.legend_open;
                  cx.notify();
                }))
                .text_size(px(18.0))
                .when(is_open, |button| button.bg(palette.wash).text_color(palette.accent_ink))
                .child(more)
                .test_support(),
            )
            .when(is_open, |anchor| {
              anchor.child(
                deferred(
                  panel(palette)
                    .id("more-hosts-list")
                    .absolute()
                    .gap(px(6.0))
                    .max_h(px(320.0))
                    .min_w(px(280.0))
                    .occlude()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                      this.overview.legend_open = false;
                      cx.notify();
                    }))
                    .overflow_y_scroll()
                    .p(px(8.0))
                    .right_0()
                    .top(px(50.0))
                    .children(rest),
                )
                .with_priority(1),
              )
            }),
        )
      })
  }

  fn legend_entry(&self, host: &HostState, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let name = host.host().name().clone();
    let is_hidden = self.overview.hidden.contains(&name);
    let metric = self.legend_metric();
    let is_up = host.is_up();
    let value = match (self.value_at_cursor(host, metric), host.status()) {
      (Some(value), _) => format::value(metric, value, self.settings.network_units()),
      (
        None,
        Status::CertificateChanged {
          ..
        }
        | Status::Offline(_)
        | Status::Stopped {
          ..
        },
      ) => "offline".to_owned(),
      (None, Status::Pending) => "pending".to_owned(),
      (None, Status::Restarting(_)) => "restarting".to_owned(),
      (None, Status::Connected) => "n/a".to_owned(),
    };
    button(SharedString::from(format!("legend-{name}")), name.clone(), palette)
      .aria_toggled(toggled(!is_hidden))
      .justify_start()
      .on_click({
        let name = name.clone();
        cx.listener(move |this, _, _, cx| {
          if !this.overview.hidden.remove(&name) {
            this.overview.hidden.insert(name.clone());
          }
          cx.notify();
        })
      })
      .px(px(12.0))
      .text_size(px(18.0))
      .when(!is_up, Styled::border_dashed)
      .when(is_hidden || !is_up, |entry| entry.text_color(palette.muted))
      .child(
        div()
          .when(is_hidden, |gem| gem.opacity(0.3))
          .when(!is_up, |gem| gem.opacity(0.6))
          .child(gem(
            14.0,
            if is_up {
              palette.gem(host.host().color())
            } else {
              palette.muted
            },
          )),
      )
      .child(name)
      .child(strong(div()).min_w(px(64.0)).ml_auto().text_right().child(value))
      .test_support()
  }

  /// What the legend shows values of: the graph the pointer was last over.
  fn legend_metric(&self) -> Metric {
    let mut graphs = self.settings.overview().rows().iter().flatten();
    let pointed = graphs.find(|tabs| tabs.contains(&self.overview.pointed));
    self.overview.metric(pointed.map_or(&[], Vec::as_slice))
  }

  fn loaded_history(&self) -> Option<&History> {
    self
      .overview
      .history
      .as_ref()
      .filter(|history| history.range == self.overview.range)
  }

  /// The value of each shown host at the pointer, on a graph with this top.
  fn marks(&self, pointer: Pointer, metric: Metric, top: f64) -> Vec<Mark> {
    let hosts = self.hosts.iter();
    let shown = hosts.filter(|host| !self.overview.hidden.contains(host.host().name()));
    let marks = shown.filter_map(|host| {
      let reading = self.reading_at(pointer, host)?;
      let value = reading.value(metric)?;
      let (x, y) = spot(reading.at(), value, self.shown_span(), top);
      Some(Mark {
        color: self.palette.gem(host.host().color()),
        name: host.host().name().clone().into(),
        spot: (x.clamp(0.0, 1.0), y),
        text: format::value(metric, value, self.settings.network_units()),
        value,
      })
    });
    marks.collect()
  }

  fn metric_tab(
    &self,
    metric: Metric,
    is_chosen: bool,
    is_first: bool,
    cx: &Context<Self>,
  ) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let label = name(metric);
    let color = if is_chosen { palette.accent_ink } else { palette.muted };
    let ring = palette.strong;
    let mako = cx.entity();
    let landing = self.overview.landing.filter(|(tab, _)| *tab == metric);
    strong(div())
      .id(label)
      .aria_label(label)
      .aria_selected(is_chosen)
      .border_b(px(3.0))
      .border_color(if is_chosen { palette.accent } else { palette.panel })
      .cursor_pointer()
      .flex()
      .flex_1()
      .focus_visible(move |style| style.border_color(ring))
      .gap(px(10.0))
      .h(px(50.0))
      .items_center()
      .justify_center()
      .min_w(px(110.0))
      .on_click(cx.listener(move |this, _, _, cx| {
        this.overview.open(metric);
        cx.notify();
      }))
      .on_drag(
        Tab {
          metric,
          palette: *palette,
        },
        move |tab, _, _, cx| {
          mako.update(cx, |this, cx| {
            this.overview.dragging = Some(metric);
            this.overview.hover = None;
            cx.notify();
          });
          cx.new(|_| *tab)
        },
      )
      .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<Tab>, _, cx| {
        let (bounds, pointer) = (event.bounds, event.event.position);
        let landing = if this.overview.dragging != Some(metric) && bounds.contains(&pointer) {
          Some((metric, pointer.x > bounds.center().x))
        } else {
          this.overview.landing.filter(|(tab, _)| *tab != metric)
        };
        if landing != this.overview.landing {
          this.overview.landing = landing;
          cx.notify();
        }
      }))
      .on_drop(cx.listener(move |this, tab: &Tab, window, cx| {
        let is_after = this.overview.landing.is_some_and(|(_, is_after)| is_after);
        let place = if is_after {
          Place::After(metric)
        } else {
          Place::Before(metric)
        };
        this.drop_tab(tab.metric, metric, place, window, cx);
      }))
      .relative()
      .role(Role::Tab)
      .tab_index(0)
      .text_color(color)
      .when(is_chosen, |tab| tab.bg(palette.wash))
      .when(!is_first, |tab| {
        tab.child(
          div()
            .absolute()
            .bg(palette.line)
            .h(px(50.0))
            .left(px(-2.0))
            .top_0()
            .w(px(2.0)),
        )
      })
      .child(icon(icon::metric(metric), color))
      .child(label)
      .children(landing.map(|(_, is_after)| {
        let edge = div().absolute().bg(palette.accent).h(px(50.0)).top_0().w(px(4.0));
        if is_after { edge.right_0() } else { edge.left_0() }
      }))
      .test_support()
  }

  fn metric_tabs(&self, tabs: &[Metric], cx: &Context<Self>) -> Stateful<Div> {
    let palette = &self.palette;
    let (chosen, onto) = (self.overview.metric(tabs), tabs[0]);
    let is_target = self.overview.dragging.is_some_and(|tab| !tabs.contains(&tab));
    div()
      .id(SharedString::from(format!("tabs-{}", name(onto))))
      .border_b_2()
      .border_color(palette.grid)
      .flex()
      .flex_wrap()
      .on_drop(cx.listener(move |this, tab: &Tab, window, cx| {
        this.drop_tab(tab.metric, onto, Place::Tabs, window, cx);
      }))
      .overflow_hidden()
      .relative()
      .children(
        tabs
          .iter()
          .map(|metric| self.metric_tab(*metric, *metric == chosen, *metric == onto, cx)),
      )
      .when(is_target, |bar| {
        bar.child(
          div()
            .absolute()
            .border_2()
            .border_color(palette.accent)
            .border_dashed()
            .bottom(px(2.0))
            .left(px(2.0))
            .right(px(2.0))
            .top(px(2.0)),
        )
      })
  }

  fn plot(&self, metric: Metric, window: &Window, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let overview = &self.overview;
    let units = self.settings.network_units();
    let span = self.shown_span();
    let shown = self
      .hosts
      .iter()
      .filter(|host| !overview.hidden.contains(host.host().name()))
      .map(|host| {
        let values = self.readings(host).map(|reading| (reading.at(), reading.value(metric)));
        (palette.gem(host.host().color()), values.collect::<Vec<_>>())
      })
      .collect::<Vec<_>>();
    let highest = || {
      shown
        .iter()
        .flat_map(|(_, values)| values)
        .filter(|(at, _)| *at >= span.0)
        .filter_map(|(_, value)| *value)
        .fold(0.0, f64::max)
    };
    let top = match metric {
      Metric::Load => format::ceiling(highest(), 1.0),
      Metric::Network => format::traffic_ceiling(highest(), 1e6, units),
      _ => 100.0,
    };
    let lines = shown
      .into_iter()
      .map(|(color, values)| Line::new(values.into_iter(), span, top, overview.range.gap(), color))
      .collect();
    let area = overview.areas[metric as usize].clone();
    let frame = Frame {
      grid: palette.grid,
      height: GRAPH_HEIGHT,
      rows: 4,
      steps: GRAPH_STEPS,
      style: self.settings.graph_style(),
    };
    let drawn = area.get();
    let y_labels = (0..=4).rev().map(|step| match (metric, step) {
      (Metric::Load | Metric::Network, 0) => "0".to_owned(),
      (Metric::Load, _) => format!("{}", top / 4.0 * f64::from(step)),
      _ => format::value(metric, top / 4.0 * f64::from(step), units),
    });
    let axis = |labels: Vec<String>| {
      div()
        .flex()
        .justify_between()
        .text_color(palette.muted)
        .text_size(px(17.0))
        .children(labels)
    };
    div()
      .flex()
      .gap(px(12.0))
      .child(
        axis(y_labels.collect())
          .flex_col()
          .flex_none()
          .h(px(GRAPH_HEIGHT))
          .min_w(px(64.0))
          .text_right(),
      )
      .child(
        div()
          .flex()
          .flex_1()
          .flex_col()
          .gap(px(8.0))
          .min_w(px(0.0))
          .child(
            div()
              .id(SharedString::from(format!("chart-{}", name(metric))))
              .cursor_crosshair()
              .on_hover(cx.listener(move |this, is_over: &bool, _, cx| {
                if !is_over && this.overview.pointed == metric {
                  this.overview.hover = None;
                  cx.notify();
                }
              }))
              .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let area = this.overview.areas[metric as usize].get();
                if let Some(pointer) = Pointer::over(area, event.position).filter(|_| !cx.has_active_drag()) {
                  this.overview.hover = Some(pointer);
                  this.overview.pointed = metric;
                  cx.notify();
                }
              }))
              .relative()
              .child(chart(lines, frame, area))
              .children(overview.hover.map(|pointer| {
                let is_here = self.legend_metric() == metric;
                let time = is_here.then(|| format::ago(self.captured_at - self.time_at(pointer)));
                let marks = self.marks(pointer, metric, top);
                tip(pointer, time, marks, frame, drawn, window.viewport_size(), palette)
              }))
              .test_support(),
          )
          .child(axis(self.time_labels(span))),
      )
  }

  fn ranges(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    div()
      .bg(palette.panel)
      .border_2()
      .border_color(palette.line)
      .flex()
      .children(Range::ALL.into_iter().map(|(label, range)| {
        segment(label, label, range == self.overview.range, true, palette)
          .on_click(cx.listener(move |this, _, _, cx| {
            this.overview.hover = None;
            this.overview.loading = None;
            this.overview.range = range;
            this.load_history(cx);
            cx.notify();
          }))
          .px(px(16.0))
          .test_support()
      }))
  }

  /// The reading of a host nearest to the pointer, unless its line has a gap there.
  fn reading_at<'a>(&'a self, pointer: Pointer, host: &'a HostState) -> Option<&'a Reading> {
    let at = self.time_at(pointer);
    let nearest = self.readings(host).min_by_key(|reading| (reading.at() - at).abs())?;
    ((nearest.at() - at).abs() <= self.overview.range.gap()).then_some(nearest)
  }

  /// The readings behind one host's line, from memory for the live view and from the database for the rest.
  fn readings<'a>(&'a self, host: &'a HostState) -> Box<dyn Iterator<Item = &'a Reading> + 'a> {
    if self.overview.range == Range::Live {
      return Box::new(host.live().iter());
    }
    Box::new(
      self
        .loaded_history()
        .into_iter()
        .flat_map(|history| &history.hosts)
        .filter(|(name, _)| name == host.host().name())
        .flat_map(|(_, readings)| readings),
    )
  }

  fn shown_span(&self) -> (i64, i64) {
    self
      .loaded_history()
      .map_or_else(|| self.overview.range.span(self.captured_at), |history| history.span)
  }

  fn sort_button(&self, label: &'static str, column: Column, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let strong = palette.strong;
    let arrow = match self.overview.sort {
      Some((sorted, is_down)) if sorted == column => Some(if is_down { "▼" } else { "▲" }),
      _ => None,
    };
    div()
      .id(SharedString::from(format!("sort-{label}")))
      .aria_label(format!("Sort by {label}"))
      .cursor_pointer()
      .flex()
      .focus_visible(move |style| style.text_color(strong))
      .gap(px(6.0))
      .h(px(44.0))
      .hover(move |style| style.text_color(strong))
      .items_center()
      .on_click(cx.listener(move |this, _, _, cx| {
        let is_down = match this.overview.sort {
          Some((sorted, is_down)) if sorted == column => !is_down,
          _ => column != Column::Name,
        };
        this.overview.sort = Some((column, is_down));
        cx.notify();
      }))
      .role(Role::Button)
      .tab_index(0)
      .child(label)
      .children(arrow.map(|arrow| arrows(arrow, palette.accent_ink)))
      .test_support()
  }

  /// The hosts in table order, which is the order of the servers screen until a column sorts them.
  fn sorted_hosts(&self) -> Vec<&HostState> {
    let mut hosts: Vec<&HostState> = self.hosts.iter().collect();
    let Some((column, is_down)) = self.overview.sort else {
      return hosts;
    };
    let number = |host: &HostState| {
      let snapshot = host.snapshot().as_ref();
      match column {
        Column::Cores => snapshot.map(|snapshot| snapshot.core_count() as f64),
        Column::Metric(metric) => snapshot.and_then(|snapshot| snapshot.reading().value(metric)),
        Column::Name => None,
      }
      .unwrap_or(-1.0)
    };
    hosts.sort_by(|left, right| {
      let order = match column {
        Column::Name => left.host().name().cmp(right.host().name()),
        _ => number(left).total_cmp(&number(right)),
      };
      if is_down { order.reverse() } else { order }
    });
    hosts
  }

  fn time_at(&self, pointer: Pointer) -> i64 {
    let (from, to) = self.shown_span();
    from + ((to - from) as f64 * f64::from(pointer.x)) as i64
  }

  fn time_labels(&self, (from, to): (i64, i64)) -> Vec<String> {
    let clock = self.settings.clock();
    (0..=4)
      .map(|step| {
        let at = from + (to - from) / 4 * step;
        match (self.overview.range, step) {
          (Range::Live, 4) => "now".to_owned(),
          (Range::Live, _) => format!("-{}s", (to - at) / 1000),
          (Range::Day, 0) => format!("{} {}", format::weekday(at), format::time(at, clock)),
          (Range::Day | Range::Hour | Range::SixHours, _) => format::time(at, clock),
          (Range::Month | Range::Week, _) => format::day(at),
        }
      })
      .collect()
  }

  fn value_at_cursor(&self, host: &HostState, metric: Metric) -> Option<f64> {
    match self.overview.hover {
      Some(pointer) => self.reading_at(pointer, host)?.value(metric),
      None => host.snapshot().as_ref()?.reading().value(metric),
    }
  }
}

#[derive(Default)]
pub struct OverviewScreen {
  /// Where the graph of each metric was drawn, in the order of `Metric::ALL`.
  areas: [Rc<Cell<Bounds<Pixels>>>; 6],
  /// The tab the user is dragging.
  dragging: Option<Metric>,
  /// The keyboard focus of the row of each host.
  focus: HashMap<String, FocusHandle>,
  hidden: HashSet<String>,
  history: Option<History>,
  /// Where the pointer is on the graph it was last over.
  hover: Option<Pointer>,
  /// The tab under a dragged one, and whether that one would land after it.
  landing: Option<(Metric, bool)>,
  legend_open: bool,
  loading: Option<Task<()>>,
  /// The tabs the user opened, newest first. Each graph shows the newest of its own.
  opened: Vec<Metric>,
  /// A metric of the graph the pointer was last over, whose values the legend shows.
  pointed: Metric,
  range: Range,
  selected: Option<String>,
  sort: Option<(Column, bool)>,
}

impl OverviewScreen {
  /// Drops the loaded history, for when the names it goes by have changed.
  pub fn forget_history(&mut self) {
    self.history = None;
    self.loading = None;
  }

  pub fn leave(&mut self) {
    self.hover = None;
    self.legend_open = false;
  }

  /// Which of its tabs a graph shows.
  fn metric(&self, tabs: &[Metric]) -> Metric {
    let newest = self.opened.iter().find(|metric| tabs.contains(metric));
    newest.or(tabs.first()).copied().unwrap_or_default()
  }

  fn open(&mut self, metric: Metric) {
    self.opened.retain(|opened| *opened != metric);
    self.opened.insert(0, metric);
    self.pointed = metric;
  }

  /// The span of the loaded history, and whether a load runs.
  #[cfg(test)]
  pub fn loaded(&self) -> (Option<(i64, i64)>, bool) {
    (
      self.history.as_ref().map(|history| history.span),
      self.loading.is_some(),
    )
  }

  #[cfg(test)]
  pub fn selected(&self) -> Option<&str> {
    self.selected.as_deref()
  }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Range {
  Day,
  Hour,
  #[default]
  Live,
  Month,
  SixHours,
  Week,
}

impl Range {
  const ALL: [(&'static str, Self); 6] = [
    ("Live", Self::Live),
    ("1h", Self::Hour),
    ("6h", Self::SixHours),
    ("24h", Self::Day),
    ("7d", Self::Week),
    ("30d", Self::Month),
  ];

  /// How far apart two points may be before the line breaks.
  const fn gap(self) -> i64 {
    match self {
      Self::Live => 15_000,
      _ => self.length() / POINTS * 5 / 2,
    }
  }

  const fn length(self) -> i64 {
    const HOUR: i64 = 60 * 60 * 1000;
    match self {
      Self::Day => 24 * HOUR,
      Self::Hour => HOUR,
      Self::Live => LIVE_WINDOW_MS,
      Self::Month => 30 * 24 * HOUR,
      Self::SixHours => 6 * HOUR,
      Self::Week => 7 * 24 * HOUR,
    }
  }

  /// The span that ends at the next whole point, so points keep their place between two loads.
  const fn span(self, now: i64) -> (i64, i64) {
    let step = self.length() / POINTS;
    let to = match self {
      Self::Live => now,
      _ => (now / step + 1) * step,
    };
    (to - self.length(), to)
  }
}

/// A metric tab on its way to another place, which is also what the pointer carries.
#[derive(Clone, Copy)]
struct Tab {
  metric: Metric,
  palette: Palette,
}

impl Render for Tab {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let palette = &self.palette;
    div()
      .bg(palette.wash)
      .border_2()
      .border_color(palette.accent)
      .flex()
      .font_family(TEXT_FONT)
      .gap(px(10.0))
      .items_center()
      .opacity(0.9)
      .px(px(14.0))
      .py(px(8.0))
      .text_color(palette.accent_ink)
      .text_size(px(20.0))
      .child(icon(icon::metric(self.metric), palette.accent_ink))
      .child(name(self.metric))
  }
}

pub fn cell(width: f32, left: f32, right: f32) -> Div {
  div()
    .flex_none()
    .min_w(px(0.0))
    .pl(px(left))
    .pr(px(right))
    .w(relative(width))
}

pub const fn name(metric: Metric) -> &'static str {
  match metric {
    Metric::Cpu => "CPU",
    Metric::Disk => "Disk",
    Metric::Gpu => "GPU",
    Metric::Load => "Load",
    Metric::Memory => "Memory",
    Metric::Network => "Network",
  }
}

pub fn row(palette: &Palette) -> Div {
  div()
    .border_color(palette.grid)
    .border_t_2()
    .flex()
    .items_center()
    .min_h(px(52.0))
    .w_full()
}

const fn describe(metric: Metric) -> (&'static str, &'static str) {
  match metric {
    Metric::Cpu => ("CPU usage", "Total busy time per host"),
    Metric::Disk => ("Disk usage", "Used space across each host’s disks and pools"),
    Metric::Gpu => ("GPU usage", "Utilization of the busiest GPU per host"),
    Metric::Load => ("Load average", "1 minute load average per host"),
    Metric::Memory => ("Memory usage", "Used RAM per host. ZFS ARC counts as cache"),
    Metric::Network => ("Network traffic", "Download rate summed over each host’s interfaces"),
  }
}

/// What the numbers after the name of a host mean.
fn describe_apps(updates: usize, actions: usize) -> String {
  let updates = match updates {
    0 => None,
    1 => Some("1 app update".to_owned()),
    count => Some(format!("{count} app updates")),
  };
  let actions = match actions {
    0 => None,
    1 => Some("1 app needs action".to_owned()),
    count => Some(format!("{count} apps need action")),
  };
  updates.into_iter().chain(actions).collect::<Vec<_>>().join(", ")
}
