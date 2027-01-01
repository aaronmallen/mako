mod legend;
mod pointing;

use std::{
  cell::RefCell,
  collections::{HashMap, HashSet},
  rc::Rc,
};

use gpui_kit::{
  AnyElement, AppContext, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
  MouseMoveEvent, ParentElement, Pixels, Render, Rgba, Role, SharedString, Size, Stateful, StatefulInteractiveElement,
  Styled, Task, TestSupportExt, Window, div, prelude::FluentBuilder, px, relative,
};
use mako_config::Place;
use mako_model::{Metric, Reading, Snapshot, SourceType};
use mako_monitor::{AgentUpdate, HostState, LIVE_WINDOW_MS, Status};
use mako_sources::Stop;

use self::{
  legend::Legend,
  pointing::{Place as Spot, Pointing},
};
use super::{
  Order, Screen,
  agent_update::is_refused,
  sizing::{self, EdgeRow},
};
pub use crate::ui::table::{cell, row};
use crate::{
  app::Mako,
  chart::{Area, Frame, Line, Scale},
  format,
  icon::metric as metric_icon,
  scroll,
  tip::{Mark, Pointer, Values, tip},
  ui::{
    self, TextRole, bar, choice, count, drop,
    graph::{self, Look, graph},
    icon::{self, Icon, LARGE, MEDIUM, SMALL, dot, icon},
    main_button, scaled,
    section::{self, panel, panel_header, panel_title},
    signs::arrows,
    tabs::{self, landing, pill, pills},
    text::strong,
  },
};

/// The space between graphs.
const GAP: f32 = 24.0;
/// The least height of a graph in a row that nobody resized. It grows with the tallest graph of its row.
const GRAPH_HEIGHT: f32 = 240.0;
/// About 22 characters.
const NAME_WIDTH: f32 = 168.0;
/// The least height of a graph in a row with a height of its own.
const LEAST_HEIGHT: f32 = 120.0;
/// The most hosts whose lines bend. With more of them the lines have straight pieces, which draw faster.
const MOST_BENDING: usize = 24;
/// The least width of a graph that shares its row.
const NARROWEST: f32 = 340.0;
/// How many of the last readings of a host say which one is the highest.
const NEWEST: usize = 8;
const POINTS: i64 = 120;
/// The least size of a graph that has the times under it and its whole scale. The width grows with the text.
const ROOMY: (f32, f32) = (560.0, 300.0);
/// How tall the times under a graph are, at the normal text size.
const TIMES: f32 = 16.0;
/// The share of the table each column takes, from Host to Load.
const WIDTHS: [f32; 9] = [0.22, 0.13, 0.055, 0.1, 0.1, 0.1, 0.1, 0.125, 0.07];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Column {
  Cores,
  Metric(Metric),
  Name,
}

/// What the pointer shows of a metric tab on its way to another place.
struct DraggedTab {
  mako: Entity<Mako>,
  metric: Metric,
}

impl Render for DraggedTab {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    // The theme can change while the tab is on its way.
    let palette = &self.mako.read(cx).palette;
    let font = self.mako.read(cx).fonts.text_font(palette.face.custom);
    tabs::moving(metric_icon(self.metric), name(self.metric), palette).font(font)
  }
}

struct History {
  /// The readings of each host, by its name.
  hosts: HashMap<String, Vec<Reading>>,
  range: Range,
  span: (i64, i64),
}

impl Mako {
  /// The least height of a row: all that its tallest box holds beside a low graph. So low a box has no times.
  pub(super) fn least_graph_row(&self, row: usize, boxes: &HashMap<(usize, usize), Size<Pixels>>) -> f32 {
    let height = self.sizing.apply(self.settings.overview().clone()).height(row);
    let times = TIMES * self.text_scale + f32::from(ui::gap::WORD + ui::gap::ROW);
    let graphs = self.settings.overview().rows().get(row).into_iter().flatten();
    let least = graphs.enumerate().filter_map(|(place, tabs)| {
      let graph = self.overview.areas[self.overview.metric(tabs) as usize].get();
      let size = boxes.get(&(row, place))?;
      let times = if self.is_roomy(size.width.into(), height) {
        times
      } else {
        0.0
      };
      Some(f32::from(size.height - graph.size.height) - times + LEAST_HEIGHT)
    });
    least.fold(0.0, f32::max)
  }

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
        .collect::<Result<HashMap<_, _>, mako_monitor::Error>>()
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
    let focus = &self.overview.tab_focus;
    let held = Metric::ALL
      .into_iter()
      .find(|tab| focus[*tab as usize].is_focused(window));
    let layout = self.settings.overview().rows();
    let next = held.and_then(|held| {
      let tabs = layout.iter().flatten().find(|tabs| tabs.contains(&held))?;
      tabs::next(key, tabs, held)
    });
    if let Some(next) = next {
      self.show_metric(next, window, cx);
      return true;
    }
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
    }
    self.follow_focus(window, cx);
    self.follow_legend(window, cx);
    self.follow_pointing(window);
    let palette = self.palette;
    let up = self.hosts.iter().filter(|host| host.is_up()).count();
    let clock = format::clock(self.captured_at, self.settings.clock());
    let width = f32::from(window.viewport_size().width) - 2.0 * GAP;
    let fitting = ((width + GAP) / (NARROWEST * self.width_scale() + GAP))
      .floor()
      .max(1.0) as usize;
    let flat = self.settings.overview().rows().iter().map(Vec::len);
    self.follow_edges(
      flat.map(|count| if count > fitting { 1 } else { count }).collect(),
      window,
      cx,
    );
    let layout = self.sizing.apply(self.settings.overview().clone());
    let rows = layout.rows().iter().enumerate();
    let rows = rows.flat_map(|(at, row)| {
      let lines = row.chunks(fitting).enumerate();
      lines.map(move |(line, graphs)| (at, row, line * fitting, graphs))
    });
    let metric = name(self.legend_metric());
    let readout = if self.overview.pointing.graph().is_some() {
      format!("Values at the pointer for {metric}. Click a host to hide or show its line")
    } else {
      format!("Latest values for {metric}. Click a host to hide or show its line")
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
              .max_w_full()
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
            .child(self.legend(window, cx))
            .child(
              // The room for two lines, so that no other words move the graphs.
              div()
                .line_height(relative(1.25))
                .min_h(scaled(34.0))
                .text_color(palette.muted)
                .text_right()
                .text_badge()
                .child(readout),
            ),
        )
      })
      .child(
        // Tab goes to a group after all that is in none, so it reaches the list of more hosts first.
        div()
          .flex()
          .flex_col()
          .gap(px(GAP))
          .tab_group()
          .children(rows.map(|(at, row, first, graphs)| {
            let height = layout.height(at);
            let names: Vec<_> = row.iter().map(|tabs| name(self.overview.metric(tabs))).collect();
            let is_flat = graphs.len() == row.len();
            let shares = layout.shares(at).filter(|_| is_flat);
            let is_even = shares.is_none();
            let shares = shares.unwrap_or_else(|| vec![1.0; graphs.len()]);
            let room = width - GAP * (graphs.len() as f32 - 1.0);
            let widths = sizing::widths(&shares, room, self.least_width());
            let edges = EdgeRow {
              at,
              height,
              is_flat,
              names: &names,
              stop: names.len() - 1,
              widths: &widths,
            };
            let boxes = self.sizing.boxes.clone();
            div()
              .on_children_prepainted(move |bounds, _, _| {
                let sizes = bounds.iter().map(|bounds| bounds.size).enumerate();
                let sizes = sizes.map(|(place, size)| ((at, first + place), size));
                boxes.borrow_mut().extend(sizes);
              })
              .flex()
              .gap(px(GAP))
              .when_some(height, |row, height| row.min_h(px(height as f32)))
              .children(graphs.iter().enumerate().map(|(place, tabs)| {
                let edges = self.overview.dragging.is_none().then_some(&edges);
                let edges = edges.map(|row| self.edges(row, first + place, window, cx));
                self
                  .graph(tabs, (widths[place], height), cx)
                  .children(edges.into_iter().flatten())
                  .when(is_even, |graph| graph.flex_1())
                  .when(!is_even, |graph| graph.flex_none().w(px(widths[place])))
                  .test_support()
              }))
          }))
          .child(self.host_table(cx)),
      )
  }

  /// Splits a tab out of its graph, merges it into another or gives it another place among its neighbors.
  fn drop_tab(&mut self, tab: Metric, onto: Metric, place: Place, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(layout) = self.settings.overview().moved(tab, onto, place) {
      self.change_settings(|settings| settings.with_overview(layout), window, cx);
      self.overview.open(tab);
    }
    cx.notify();
  }

  /// The places of a box that take a dragged tab.
  fn drop_zones(&self, tab: Metric, tabs: &[Metric], cx: &Context<Self>) -> impl IntoElement + use<> {
    let onto = tabs[0];
    let is_own = tabs.contains(&tab);
    let zone = |label: &'static str, place: Place| {
      let is_open = !(is_own && place == Place::Tabs) && self.settings.overview().moved(tab, onto, place).is_some();
      let words = match place {
        Place::Left | Place::Right if !is_open => "Row is full".into(),
        _ if !is_open => "It is here now".into(),
        Place::Tabs if tabs.len() > 1 => "As a tab".into(),
        Place::Tabs => format!("Onto {}, as a tab", name(onto)),
        _ => label.to_owned(),
      };
      let shown = if is_open && place == Place::Tabs && !self.settings.graph_titles() {
        "As a tab".to_owned()
      } else {
        words.clone()
      };
      let id = SharedString::from(format!("{label}: {}", name(onto)));
      drop::zone::<Tab>(id, shown, is_open, &self.palette)
        .aria_label(words)
        .when(is_open, |zone| {
          zone.on_drop(cx.listener(move |this, tab: &Tab, window, cx| this.drop_tab(tab.0, onto, place, window, cx)))
        })
    };
    let places = if is_own && tabs.len() == 1 {
      only_place(zone)
    } else {
      places(zone, false)
    };
    drop::in_view(places, &self.scroll)
  }

  /// Makes the row with the keyboard focus the selected one.
  fn follow_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let names = self.hosts.iter().map(|host| host.host().name());
    let mut before = std::mem::take(&mut self.overview.focus);
    let focus = names.map(|name| {
      let focus = before
        .remove(name)
        .unwrap_or_else(|| cx.focus_handle().tab_index(0).tab_stop(true));
      (name.clone(), focus)
    });
    self.overview.focus = focus.collect();
    if before.values().any(|focus| focus.is_focused(window)) {
      self.overview.selected = None;
      self.focus_page(window, cx);
    }
    // A graph that is alone in its box has no tab for the keyboard.
    let alone = self
      .settings
      .overview()
      .rows()
      .iter()
      .flatten()
      .filter(|tabs| tabs.len() == 1);
    if alone
      .flatten()
      .any(|tab| self.overview.tab_focus[*tab as usize].is_focused(window))
    {
      self.focus_page(window, cx);
    }
    let focused = self.overview.focus.iter().find(|(_, focus)| focus.is_focused(window));
    self.overview.has_row_focus = focused.is_some();
    if focused.is_some() || !self.focus.is_focused(window) {
      self.overview.selected = focused.map(|(name, _)| name.clone());
    }
  }

  /// Finds the host with the keyboard, and lets go of a host that went away.
  fn follow_pointing(&mut self, window: &Window) {
    let overview = &mut self.overview;
    let mut all = overview.focus.iter().chain(&overview.legend.focus);
    let held = all.find(|(_, focus)| focus.is_focused(window));
    overview.pointing.keyboard = held.map(|(name, _)| name.clone());
    let hosts = &self.hosts;
    overview
      .pointing
      .pointer
      .take_if(|place| matches!(place, Spot::Row(name) if hosts.iter().all(|host| host.host().name() != name)));
  }

  /// One box of the overview. It can be lower than normal in a row with a height of its own.
  fn graph(&self, tabs: &[Metric], (width, height): (f32, Option<u32>), cx: &Context<Self>) -> Stateful<Div> {
    let metric = self.overview.metric(tabs);
    let (title, subtitle) = describe(metric);
    let is_roomy = self.is_roomy(width, height);
    let lead = self.lead(metric);
    let head = if tabs.len() > 1 {
      self.metric_tabs(tabs, cx)
    } else {
      self.graph_line(metric, lead, is_roomy, cx)
    };
    panel(&self.palette)
      .id(SharedString::from(format!("graph-{}", name(tabs[0]))))
      // What shows of the two depends on the room and on "Graph titles".
      .aria_label(format!("{title}. {subtitle}"))
      .role(Role::Group)
      .child(head.test_support())
      .child(
        div()
          .flex()
          .flex_auto()
          .flex_col()
          .pt(ui::gap::WORD)
          .relative()
          .child(self.plot(metric, lead.map(|(host, _)| host), (height.is_some(), is_roomy), cx))
          .children(self.overview.dragging.map(|tab| self.drop_zones(tab, tabs, cx))),
      )
  }

  /// The head of a graph that is alone in its box: what it is, which also drags it, and the host that leads it.
  fn graph_line(
    &self,
    metric: Metric,
    lead: Option<(&HostState, Option<f64>)>,
    is_roomy: bool,
    cx: &Context<Self>,
  ) -> Stateful<Div> {
    let palette = &self.palette;
    let label = name(metric);
    let has_title = self.settings.graph_titles();
    let sign = metric_icon(metric);
    let (title, hint) = if has_title {
      let title = panel_title(Some(sign), label, palette)
        .mx(-ui::gap::WORD)
        .px(ui::gap::WORD)
        .py(px(6.0));
      (title, format!("Drag to move {label}"))
    } else {
      // The icon alone is easy to press, and stands where it stands with the name.
      let title = div()
        .flex()
        .items_center()
        .justify_center()
        .mx(px(-11.0))
        .my(px(-2.0))
        .size(scaled(44.0))
        .child(icon(sign, LARGE, palette.accent_ink));
      (title, format!("{label}. Drag to move it"))
    };
    let handle = section::handle(title.id(label), hint, palette)
      .aria_label(label)
      .flex_none()
      .role(Role::Heading);
    let why = match (self.lit_host(), self.overview.pointing.graph()) {
      (Some(_), _) => None,
      (None, Some(_)) => Some("Highest at the pointer"),
      (None, None) => Some("Highest now"),
    };
    let lead = lead.map(|(host, value)| {
      let value = value.map(|value| format::value(metric, value, self.settings.network_units()));
      let value = value.unwrap_or_else(|| "n/a".into());
      let name = host.host().name();
      div()
        .id(SharedString::from(format!("highest-{label}")))
        .aria_label(why.map_or_else(|| format!("{name}, {value}"), |why| format!("{why}: {name}, {value}")))
        .flex()
        .gap(ui::gap::WORD)
        .items_center()
        .min_w(px(0.0))
        .ml_auto()
        .text_button()
        .when_some(why, |lead, why| lead.tooltip(ui::tooltip(why, palette)))
        .child(dot(SMALL, palette.gem(host.host().color())))
        .child(
          div()
            .min_w(px(0.0))
            .text_color(palette.muted)
            .truncate()
            .child(name.clone()),
        )
        .child(
          strong(div())
            .flex_none()
            .text_color(palette.strong)
            .whitespace_nowrap()
            .child(value),
        )
        .test_support()
    });
    let line = div()
      .id(SharedString::from(format!("line-{label}")))
      .flex()
      .gap(ui::gap::ROW)
      .items_center()
      .min_h(scaled(50.0))
      .pt(px(10.0))
      .px(ui::gap::EDGE)
      .relative()
      .child(self.metric_handle(handle, metric, cx).test_support())
      .when(has_title && is_roomy, |line| {
        line.child(
          div()
            .id(SharedString::from(format!("about-{label}")))
            .flex_1()
            .min_w(px(0.0))
            .text_color(palette.muted)
            .truncate()
            .child(describe(metric).1)
            .test_support(),
        )
      })
      .children(lead);
    self.takes_tabs(line, &[metric], cx)
  }

  /// The shown host whose last readings are the highest on average, and its value now. At the pointer, only the reading
  /// there counts.
  fn highest(&self, metric: Metric) -> Option<(&HostState, f64)> {
    let hosts = self.hosts.iter();
    let shown = hosts.filter(|host| !self.overview.hidden.contains(host.host().name()));
    let means = shown.filter_map(|host| {
      let value = self.value_at_cursor(host, metric)?;
      if self.overview.pointing.graph().is_some() {
        return Some((value, host, value));
      }
      let newest = self.readings(host).rev().take(NEWEST);
      let newest: Vec<_> = newest.filter_map(|reading| reading.value(metric)).collect();
      let mean = newest.iter().sum::<f64>() / newest.len() as f64;
      (!newest.is_empty()).then_some((mean, host, value))
    });
    // The first one stays when two are the same.
    let highest = means.reduce(|best, next| if next.0 > best.0 { next } else { best });
    highest.map(|(_, host, value)| (host, value))
  }

  fn host_row(&self, host: &HostState, is_last: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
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
    let color = palette.gem(host.host().color());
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
        .child(bar::colored(value, color, palette))
        .child(
          div()
            .min_w(self.palette.text_width(44.0))
            .text_right()
            .child(format::percent(value)),
        )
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
        _ if host.is_slow() => "slow to read".to_owned(),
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
          .tooltip(ui::tooltip(words, palette))
          .child(icon(shape, MEDIUM, color))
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
    let row = if is_last {
      ui::table::last_row(palette)
    } else {
      row(palette)
    };
    row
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
      .on_hover({
        let name = name.clone();
        cx.listener(move |this, is_over: &bool, _, cx| {
          this.overview.pointing.hover(Spot::Row(name.clone()), *is_over);
          cx.notify();
        })
      })
      .role(Role::Button)
      .tab_index(0)
      .when(is_selected, |row| row.bg(wash))
      .child(
        strong(cell(WIDTHS[0], ui::gap::EDGE.into(), 12.0))
          .flex()
          .gap(px(10.0))
          .items_center()
          .child(
            div()
              .flex_none()
              .when(!is_up, |dot| dot.opacity(0.6))
              .child(dot(SMALL, if is_up { color } else { palette.muted })),
          )
          .child(
            div()
              .max_w(palette.text_width(NAME_WIDTH))
              .min_w(px(0.0))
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
      .child(cell(WIDTHS[8], 12.0, ui::gap::EDGE.into()).text_right().children(load))
      .test_support()
      .when_some(self.overview.focus.get(&name), |row, focus| row.track_focus(focus))
  }

  fn host_table(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let columns = [
      ("Host", Some(Column::Name), ui::gap::EDGE.into(), false),
      ("Source", None, 12.0, false),
      ("Cores", Some(Column::Cores), 12.0, true),
      ("CPU", Some(Column::Metric(Metric::Cpu)), 12.0, false),
      ("GPU", Some(Column::Metric(Metric::Gpu)), 12.0, false),
      ("Memory", Some(Column::Metric(Metric::Memory)), 12.0, false),
      ("Disk", Some(Column::Metric(Metric::Disk)), 12.0, false),
      ("Network", Some(Column::Metric(Metric::Network)), 12.0, true),
      ("Load", Some(Column::Metric(Metric::Load)), 12.0, true),
    ];
    let head = ui::table::head(palette).children(columns.into_iter().zip(WIDTHS).map(
      |((label, column, left, is_right), width)| {
        let right = if label == "Load" { ui::gap::EDGE.into() } else { 12.0 };
        let cell = cell(width, left, right)
          .flex()
          .when(is_right, |cell| cell.justify_end());
        match column {
          Some(column) => cell.child(self.sort_button(label, column, cx)).into_any_element(),
          None => cell.items_center().child(label).into_any_element(),
        }
      },
    ));
    let hosts = self.sorted_hosts();
    panel(palette)
      .child(
        panel_header(palette)
          .py(px(16.0))
          .child(panel_title(None, "Hosts", palette))
          .child(count(hosts.len().to_string(), palette))
          .child(
            div()
              .ml_auto()
              .text_color(palette.muted)
              .text_hint()
              .max_w_full()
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
            .child(panel_title(None, "No hosts yet", palette))
            .child(
              main_button("first-host", "Add a host", palette)
                .on_click(cx.listener(|this, _, window, cx| {
                  this.go(Screen::Servers, window, cx);
                  this.open_form(window, cx);
                }))
                .child("+ Add host")
                .test_support(),
            ),
        )
      })
      .when(!hosts.is_empty(), |panel| {
        panel.child(
          scroll::Across::new(
            "hosts-bar",
            div().id("hosts").child(
              div()
                .min_w(self.palette.text_width(1200.0))
                .text_button()
                .w_full()
                .child(head)
                .child(
                  div().children(
                    hosts
                      .iter()
                      .enumerate()
                      .map(|(at, host)| self.host_row(host, at + 1 == hosts.len(), cx)),
                  ),
                ),
            ),
          )
          .foot(),
        )
      })
  }

  /// Whether a box of this width in a row of this height has room for the times and the whole scale. A row of the normal
  /// height is tall enough.
  fn is_roomy(&self, width: f32, height: Option<u32>) -> bool {
    width >= ROOMY.0 * self.width_scale() && height.is_none_or(|height| height as f32 >= ROOMY.1)
  }

  /// The value that a host has now. A long range takes the latency from its last point.
  fn latest(&self, host: &HostState, metric: Metric) -> Option<f64> {
    if metric == Metric::Latency && self.overview.range != Range::Live {
      return self.readings(host).next_back()?.latency();
    }
    host.snapshot().as_ref()?.reading().value(metric)
  }

  /// The host that the head of a graph names, and its value: the one that lights up, or else the highest.
  fn lead(&self, metric: Metric) -> Option<(&HostState, Option<f64>)> {
    match self.lit_host() {
      Some(host) => Some((host, self.value_at_cursor(host, metric))),
      None => self.highest(metric).map(|(host, value)| (host, Some(value))),
    }
  }

  /// What the legend shows values of: the graph the pointer was last over.
  fn legend_metric(&self) -> Metric {
    let mut graphs = self.settings.overview().rows().iter().flatten();
    let pointed = graphs.find(|tabs| tabs.contains(&self.overview.pointing.metric));
    self.overview.metric(pointed.map_or(&[], Vec::as_slice))
  }

  /// The host that lights up in every graph: the one pointed at, when it is up and its line shows.
  fn lit_host(&self) -> Option<&HostState> {
    let name = self.overview.pointing.host()?;
    let host = self.hosts.iter().find(|host| host.host().name() == name)?;
    (host.is_up() && !self.overview.hidden.contains(name)).then_some(host)
  }

  fn loaded_history(&self) -> Option<&History> {
    self
      .overview
      .history
      .as_ref()
      .filter(|history| history.range == self.overview.range)
  }

  /// The value of each shown host at the pointer, on a graph with a line for each of them.
  fn marks(&self, pointer: Pointer, metric: Metric, lines: &[Line]) -> Vec<Mark> {
    let hosts = self.hosts.iter();
    let shown = hosts.filter(|host| !self.overview.hidden.contains(host.host().name()));
    let marks = shown.zip(lines).filter_map(|(host, line)| {
      let reading = self.reading_at(pointer, host);
      let (spot, text, value) = match reading.and_then(|reading| Some((reading.at(), reading.value(metric)?))) {
        Some((at, value)) => (
          self.slide.spot(line, at, self.shown_span()),
          format::value(metric, value, self.settings.network_units()),
          value,
        ),
        None if metric == Metric::Latency => (None, "n/a".into(), 0.0),
        None => return None,
      };
      Some(Mark {
        color: self.palette.gem(host.host().color()),
        name: host.host().name().clone().into(),
        spot,
        text,
        value,
      })
    });
    marks.collect()
  }

  /// Lets a part of the head of a box drag the graph of this metric to another place.
  fn metric_handle(&self, part: Stateful<Div>, metric: Metric, cx: &Context<Self>) -> Stateful<Div> {
    let mako = cx.entity();
    part.on_drag(Tab(metric), move |_, _, _, cx| {
      mako.update(cx, |this, cx| {
        this.overview.dragging = Some(metric);
        this.overview.hide_marks();
        cx.notify();
      });
      cx.new(|_| DraggedTab {
        mako: mako.clone(),
        metric,
      })
    })
  }

  fn metric_tab(&self, metric: Metric, is_chosen: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
    let tab = pill(
      name(metric),
      &tabs::Tab::new(metric, name(metric)),
      metric_icon(metric),
      self.settings.graph_titles(),
      is_chosen,
      &self.overview.tab_focus[metric as usize],
      &self.palette,
    )
    .on_click(cx.listener(move |this, _, window, cx| this.show_metric(metric, window, cx)));
    let tab = self.metric_handle(tab, metric, cx);
    let tab = match self.overview.dragging {
      // A tab that lands on itself stays, and does not go to the end of its row.
      Some(moving) if moving == metric => tab.on_drop(cx.listener(|_, _: &Tab, _, cx| cx.notify())),
      Some(_) => tab.children([Place::Before(metric), Place::After(metric)].map(|place| {
        landing::<Tab>(matches!(place, Place::After(_)), &self.palette)
          .on_drop(cx.listener(move |this, tab: &Tab, window, cx| this.drop_tab(tab.0, metric, place, window, cx)))
      })),
      None => tab,
    };
    tab.test_support()
  }

  fn metric_tabs(&self, tabs: &[Metric], cx: &Context<Self>) -> Stateful<Div> {
    let chosen = self.overview.metric(tabs);
    let row = tabs
      .iter()
      .map(|metric| self.metric_tab(*metric, *metric == chosen, cx));
    let row = pills(
      SharedString::from(format!("tabs-{}", name(tabs[0]))),
      "Graphs in this box",
      row,
    );
    self.takes_tabs(row, tabs, cx)
  }

  /// The graph, which runs to the edges of its box, and the times under it where there is room. The host that lights up
  /// shows over the others, and so does the highest one in a small graph.
  fn plot(
    &self,
    metric: Metric,
    lead: Option<&HostState>,
    (is_sized, is_roomy): (bool, bool),
    cx: &Context<Self>,
  ) -> Div {
    let palette = &self.palette;
    let overview = &self.overview;
    let units = self.settings.network_units();
    let span = self.shown_span();
    let hosts = self
      .hosts
      .iter()
      .filter(|host| !overview.hidden.contains(host.host().name()))
      .collect::<Vec<_>>();
    let is_lit = self.lit_host().is_some();
    let lead = lead.map(|host| host.host().name());
    let lead = lead.and_then(|name| hosts.iter().position(|host| host.host().name() == name));
    let shown = hosts
      .into_iter()
      .map(|host| {
        let values = self.readings(host).map(|reading| (reading.at(), reading.value(metric)));
        (palette.gem(host.host().color()), values.collect::<Vec<_>>())
      })
      .collect::<Vec<_>>();
    let greatest = || {
      shown
        .iter()
        .flat_map(|(_, values)| values)
        .filter(|(at, _)| *at >= span.0)
        .filter_map(|(_, value)| *value)
        .fold(0.0, f64::max)
    };
    let top = match metric {
      Metric::Latency => format::latency_ceiling(greatest()),
      Metric::Load => format::ceiling(greatest(), 1.0),
      Metric::Network if overview.range == Range::Live => overview
        .network
        .fit(self.captured_at, format::traffic_ceiling(greatest(), 1e6, units)),
      Metric::Network => format::traffic_ceiling(greatest(), 1e6, units),
      _ => 100.0,
    };
    let empty = (metric == Metric::Latency && greatest() == 0.0).then(|| {
      if self.hosts.iter().all(|host| host.host().source() == SourceType::Local) {
        "No other host to measure yet"
      } else {
        "No latency in this time"
      }
    });
    let (gap, is_live) = (overview.range.gap(), overview.range == Range::Live);
    let smoothing = self.settings.graph_smoothing();
    let mut lines: Vec<_> = shown
      .into_iter()
      .map(|(color, values)| {
        let line = if metric == Metric::Latency {
          Line::latency(&values, span, top, gap, color, smoothing, is_live)
        } else {
          let line = Line::new(values.into_iter(), span, top, gap, color, smoothing);
          if is_live { line.live() } else { line }
        };
        if self.hosts.len() > MOST_BENDING {
          line.straight()
        } else {
          line
        }
      })
      .collect();
    let area = overview.areas[metric as usize].clone();
    let frame = Frame {
      grid: palette.grid,
      height: GRAPH_HEIGHT,
      rows: 4,
    };
    let drawn = area.get();
    let fitted = frame.fitted(drawn.size.height);
    let pointer = overview.pointing.graph();
    let values = pointer.filter(|_| self.legend_metric() == metric).map(|pointer| {
      let time = format::ago(self.shown_at() - self.time_at(pointer));
      let marks = overview.tips[metric as usize].at(pointer, self.shown_at(), is_live, || {
        self.marks(pointer, metric, &lines)
      });
      tip(pointer, time, marks, fitted, drawn, self)
    });
    let marks = (0..=fitted.rows).rev().map(|step| {
      let share = step as f32 / fitted.rows as f32;
      (share, format::mark(metric, top * f64::from(share), units))
    });
    let mut marks: Vec<_> = marks.collect();
    let scale = marks
      .iter()
      .map(|(_, mark)| mark.as_str())
      .collect::<Vec<_>>()
      .join(", ");
    // The lowest value would stand below the graph.
    marks.pop();
    if !is_roomy {
      let middle = marks.len() / 2;
      marks = marks.into_iter().step_by(middle).collect();
    }
    if empty.is_some() {
      // The words stand in the middle, so only the highest value has room.
      marks.truncate(1);
    }
    if let Some(at) = lead {
      let first = lines.remove(at).filled();
      if is_roomy && !is_lit {
        // There is room for every line, so each keeps its place and its strength.
        lines.insert(at, first);
      } else {
        let strength = if is_lit { 0.14 } else { 0.5 };
        lines = lines.into_iter().map(|line| line.faded(strength)).collect();
        lines.push(first.wide(3.0));
      }
    }
    let times = is_roomy.then(|| self.times(span, drawn.size.width));
    let look = Look {
      // The times keep a graph off the round corners of its box.
      corners: (!is_roomy).then_some(palette.ground),
      frame,
      pointer: pointer.map(|pointer| pointer.x),
      slide: self.slide.share(),
      values: marks,
    };
    div()
      .flex()
      .flex_auto()
      .flex_col()
      .gap(ui::gap::WORD)
      .child(
        graph(
          SharedString::from(format!("chart-{}", name(metric))),
          lines,
          look,
          area,
          palette,
        )
        .flex_auto()
        .min_h(px(if is_sized { LEAST_HEIGHT } else { GRAPH_HEIGHT }))
        .on_hover(cx.listener(move |this, is_over: &bool, _, cx| {
          if !is_over {
            this.overview.pointing.leave_graph(metric);
            cx.notify();
          }
        }))
        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
          let area = this.overview.areas[metric as usize].get();
          if let Some(pointer) = Pointer::over(area, event.position).filter(|_| !cx.has_active_drag()) {
            this.overview.pointing.hover(Spot::Graph(pointer), true);
            this.overview.pointing.metric = metric;
            cx.notify();
          }
        }))
        .child(
          div()
            .id(SharedString::from(format!("axis-{}", name(metric))))
            .aria_label(scale)
            .absolute()
            .inset_0()
            .test_support(),
        )
        .children(empty.map(|text| {
          div()
            .id("latency-empty")
            .aria_label(text)
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .px(ui::gap::EDGE)
            .text_center()
            .text_color(palette.muted)
            // The fill keeps the line of the graph out of the words.
            .child(
              div()
                .id("latency-words")
                .min_w_0()
                .bg(palette.panel)
                .px(ui::gap::WORD)
                .child(text)
                .test_support(),
            )
            .test_support()
        }))
        .children(values)
        .test_support(),
      )
      .children(times.map(|times| graph::times(times, palette).mb(ui::gap::ROW)))
  }

  fn ranges(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    ui::choices(
      Range::ALL.into_iter().map(|(label, range)| {
        choice(label, label, range == self.overview.range, palette)
          .on_click(cx.listener(move |this, _, _, cx| {
            this.overview.hide_marks();
            this.overview.loading = None;
            this.overview.range = range;
            this.load_history(cx);
            cx.notify();
          }))
          .test_support()
      }),
      false,
      palette,
    )
  }

  /// The reading of a host nearest to the pointer, unless its line has a gap there.
  fn reading_at<'a>(&'a self, pointer: Pointer, host: &'a HostState) -> Option<&'a Reading> {
    let at = self.time_at(pointer);
    let nearest = self.readings(host).min_by_key(|reading| (reading.at() - at).abs())?;
    ((nearest.at() - at).abs() <= self.overview.range.gap()).then_some(nearest)
  }

  /// The readings behind one host's line, from memory for the live view and from the database for the rest.
  fn readings<'a>(&'a self, host: &'a HostState) -> Box<dyn DoubleEndedIterator<Item = &'a Reading> + 'a> {
    if self.overview.range == Range::Live {
      return Box::new(host.live().iter());
    }
    Box::new(
      self
        .loaded_history()
        .and_then(|history| history.hosts.get(host.host().name()))
        .into_iter()
        .flatten(),
    )
  }

  fn shown_span(&self) -> (i64, i64) {
    self
      .loaded_history()
      .map_or_else(|| self.overview.range.span(self.captured_at), |history| history.span)
  }

  /// Opens a tab and gives it the keyboard.
  fn show_metric(&mut self, metric: Metric, window: &mut Window, cx: &mut Context<Self>) {
    self.overview.open(metric);
    window.focus(&self.overview.tab_focus[metric as usize], cx);
    cx.notify();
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
      .h(scaled(44.0))
      .min_h(px(44.0))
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
    Order::sort(
      &self.overview.order,
      self,
      self.overview.pointing.is_on_row() || self.overview.has_row_focus,
      (column, is_down),
      &mut hosts,
      |host| host.host().name(),
      |hosts| {
        hosts.sort_by(|left, right| {
          let order = match column {
            Column::Name => left.host().name().cmp(right.host().name()),
            _ => number(left).total_cmp(&number(right)),
          };
          if is_down { order.reverse() } else { order }
        })
      },
    );
    hosts
  }

  /// Lets the head of a box take a dragged graph as its last tab.
  fn takes_tabs(&self, head: Stateful<Div>, tabs: &[Metric], cx: &Context<Self>) -> Stateful<Div> {
    let onto = tabs[0];
    let is_target = self.overview.dragging.is_some_and(|tab| !tabs.contains(&tab));
    head
      .on_drop(cx.listener(move |this, tab: &Tab, window, cx| {
        this.drop_tab(tab.0, onto, Place::Tabs, window, cx);
      }))
      .when(is_target, |head| head.child(drop::edge(&self.palette)))
  }

  fn time_at(&self, pointer: Pointer) -> i64 {
    let (from, to) = self.shown_span();
    from + self.slide.moved_ms() + ((to - from) as f64 * f64::from(pointer.x)) as i64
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

  /// The times under a graph this wide, as many as it has room for.
  fn times(&self, span: (i64, i64), width: Pixels) -> Vec<String> {
    let mut times = self.time_labels(span);
    let character = if self.palette.face.custom { 13.6 } else { 8.5 } * self.text_scale;
    let longest = times.iter().map(|time| time.chars().count()).max().unwrap_or_default();
    // The first time starts at the edge of the content, and half of the next one reaches toward it.
    let room = f32::from(ui::gap::EDGE) + 1.5 * longest as f32 * character;
    while times.len() > 2 && (times.len() - 1) as f32 * room > f32::from(width) {
      times = times.into_iter().step_by(2).collect();
    }
    times
  }

  fn value_at_cursor(&self, host: &HostState, metric: Metric) -> Option<f64> {
    match self.overview.pointing.graph() {
      Some(pointer) => self.reading_at(pointer, host)?.value(metric),
      None => self.latest(host, metric),
    }
  }
}

pub struct OverviewScreen {
  /// Where the graph of each metric was drawn, in the order of `Metric::ALL`.
  areas: [Rc<Area>; Metric::ALL.len()],
  /// The tab the user is dragging.
  dragging: Option<Metric>,
  /// The keyboard focus of the row of each host.
  focus: HashMap<String, FocusHandle>,
  has_row_focus: bool,
  hidden: HashSet<String>,
  history: Option<History>,
  pub(crate) legend: Legend,
  loading: Option<Task<()>>,
  network: Scale,
  /// The tabs the user opened, newest first. Each graph shows the newest of its own.
  opened: Vec<Metric>,
  order: RefCell<Option<Order<(Column, bool)>>>,
  pointing: Pointing,
  range: Range,
  selected: Option<String>,
  sort: Option<(Column, bool)>,
  /// The keyboard focus of each tab, in the order of `Metric::ALL`.
  tab_focus: [FocusHandle; Metric::ALL.len()],
  tips: [Values; Metric::ALL.len()],
}

impl OverviewScreen {
  pub fn new(cx: &Context<Mako>) -> Self {
    Self {
      areas: Default::default(),
      dragging: None,
      focus: HashMap::new(),
      has_row_focus: false,
      hidden: HashSet::new(),
      history: None,
      legend: Legend::new(cx),
      loading: None,
      network: Scale::default(),
      opened: Vec::new(),
      order: RefCell::default(),
      pointing: Pointing::default(),
      range: Range::default(),
      selected: None,
      sort: None,
      tab_focus: std::array::from_fn(|_| cx.focus_handle().tab_index(0)),
      tips: Default::default(),
    }
  }

  /// Drops the loaded history, for when the names it goes by have changed.
  pub fn forget_history(&mut self) {
    self.history = None;
    self.loading = None;
  }

  /// Lets go of what the pointer is on, until it moves.
  pub fn hide_marks(&mut self) {
    self.pointing.pointer = None;
  }

  pub fn leave(&mut self) {
    self.hide_marks();
    self.pointing.keyboard = None;
    self.order.take();
    self.tips = Default::default();
    self.network = Scale::default();
    self.legend.close();
  }

  /// The width of the widest graph in view, when the graphs show live readings.
  pub fn live_width(&self) -> Option<Pixels> {
    let widths = self.areas.iter().filter_map(|area| area.take_width());
    widths.reduce(Pixels::max).filter(|_| self.range == Range::Live)
  }

  /// Which of its tabs a graph shows.
  fn metric(&self, tabs: &[Metric]) -> Metric {
    let newest = self.opened.iter().find(|metric| tabs.contains(metric));
    newest.or(tabs.first()).copied().unwrap_or_default()
  }

  fn open(&mut self, metric: Metric) {
    self.opened.retain(|opened| *opened != metric);
    self.opened.insert(0, metric);
    self.pointing.metric = metric;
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
  pub fn metric_focus(&self, metric: Metric) -> FocusHandle {
    self.tab_focus[metric as usize].clone()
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

/// A metric tab on its way to another place.
struct Tab(Metric);

pub const fn name(metric: Metric) -> &'static str {
  match metric {
    Metric::Cpu => "CPU",
    Metric::Disk => "Disk",
    Metric::Gpu => "GPU",
    Metric::Latency => "Latency",
    Metric::Load => "Load",
    Metric::Memory => "Memory",
    Metric::Network => "Network",
  }
}

/// The one place of a box that holds nothing but what is dragged, on both pages.
pub(super) fn only_place<T>(zone: impl Fn(&'static str, Place<T>) -> Stateful<Div>) -> Div {
  div()
    .p(px(6.0))
    .child(zone("Here", Place::Tabs).size_full().test_support())
}

/// The five places of a box on both pages. The middle one is as wide as those beside it, or takes what they leave.
pub(super) fn places<T>(zone: impl Fn(&'static str, Place<T>) -> Stateful<Div>, is_even: bool) -> Div {
  let share = relative(0.26);
  let side = |zone: Stateful<Div>| if is_even { zone.flex_1() } else { zone.w(share) };
  div()
    .flex()
    .flex_col()
    .gap(px(6.0))
    .p(px(6.0))
    .child(zone("Above", Place::Above).h(share).w_full().test_support())
    .child(
      div()
        .flex()
        .flex_1()
        .gap(px(6.0))
        .min_h(px(0.0))
        .child(side(zone("Left", Place::Left)).h_full().test_support())
        .child(zone("Onto", Place::Tabs).flex_1().h_full().test_support())
        .child(side(zone("Right", Place::Right)).h_full().test_support()),
    )
    .child(zone("Below", Place::Below).h(share).w_full().test_support())
}

const fn describe(metric: Metric) -> (&'static str, &'static str) {
  match metric {
    Metric::Cpu => ("CPU usage", "Total busy time per host"),
    Metric::Disk => ("Disk usage", "Used space across each host’s disks and pools"),
    Metric::Gpu => ("GPU usage", "Utilization of the busiest GPU per host"),
    Metric::Latency => ("Latency", "Round trip from this computer to each host"),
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
