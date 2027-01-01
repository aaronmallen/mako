mod legend;

use std::{
  cell::{Cell, RefCell},
  collections::{HashMap, HashSet},
  rc::Rc,
};

use gpui_kit::{
  AnyElement, AppContext, Bounds, Context, Div, DragMoveEvent, Entity, FocusHandle, FontWeight, InteractiveElement,
  IntoElement, MouseMoveEvent, ParentElement, Pixels, Render, Rgba, Role, SharedString, Size, Stateful,
  StatefulInteractiveElement, Styled, Task, TestSupportExt, Window, component::tooltip::Tooltip, div,
  prelude::FluentBuilder, px, relative,
};
use mako_config::Place;
use mako_model::{Metric, Reading, Snapshot, SourceType};
use mako_monitor::{AgentUpdate, HostState, LIVE_WINDOW_MS, Status};
use mako_sources::Stop;

use self::legend::Legend;
use super::{
  Order, Screen,
  agent_update::is_refused,
  sizing::{self, EdgeRow},
};
use crate::{
  app::Mako,
  chart::{Frame, Line, Scale, chart},
  format,
  icon::metric as metric_icon,
  palette::Palette,
  scroll,
  tip::{Mark, Pointer, Values, tip},
  ui::icon::{self, Icon, LARGE, MEDIUM, SMALL, dot, icon},
  widget::{arrows, bar, button, count, heading, panel, segment, strong},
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
/// The least width of a graph with a time at each quarter.
const NARROW: f32 = 200.0;
const POINTS: i64 = 120;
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
    div()
      .bg(palette.wash)
      .border_2()
      .border_color(palette.accent)
      .flex()
      .font(self.mako.read(cx).fonts.text_font(palette.face.custom))
      .gap(px(10.0))
      .items_center()
      .opacity(0.9)
      .px(px(14.0))
      .py(px(8.0))
      .text_color(palette.accent_ink)
      .text_size(palette.text_size(20.0))
      .child(icon(metric_icon(self.metric), LARGE, palette.accent_ink))
      .child(name(self.metric))
  }
}

struct History {
  /// The readings of each host, by its name.
  hosts: HashMap<String, Vec<Reading>>,
  range: Range,
  span: (i64, i64),
}

impl Mako {
  /// The least height of a row: all that its tallest box holds beside a low graph.
  pub(super) fn least_graph_row(&self, row: usize, boxes: &HashMap<(usize, usize), Size<Pixels>>) -> f32 {
    let graphs = self.settings.overview().rows().get(row).into_iter().flatten();
    let least = graphs.enumerate().filter_map(|(place, tabs)| {
      let graph = self.overview.areas[self.overview.metric(tabs) as usize].get();
      Some(f32::from(boxes.get(&(row, place))?.height - graph.size.height) + LEAST_HEIGHT)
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
    self.follow_legend(window, cx);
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
    let readout = if self.overview.hover.is_some() {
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
                .min_h(crate::widget::scaled(42.5))
                .text_color(palette.muted)
                .text_right()
                .text_size(palette.text_size(17.0))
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
                  .graph(tabs, graphs.len(), height.is_some(), cx)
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
        .text_size(palette.text_size(19.0))
        .when(!is_open, |zone| zone.opacity(0.3))
        .when(is_open, |zone| {
          zone
            .drag_over::<Tab>(move |style, _, _, _| style.bg(lit))
            .on_drop(cx.listener(move |this, tab: &Tab, window, cx| this.drop_tab(tab.0, onto, place, window, cx)))
        })
        .child(if is_side && !is_open && row >= 3 {
          "Row is full"
        } else {
          label
        })
    };
    places(zone, false)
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
    let focused = self.overview.focus.iter().find(|(_, focus)| focus.is_focused(window));
    self.overview.has_row_focus = focused.is_some();
    if focused.is_some() || !self.focus.is_focused(window) {
      self.overview.selected = focused.map(|(name, _)| name.clone());
    }
  }

  fn gpu_note(&self) -> Option<String> {
    let pending = self
      .hosts
      .iter()
      .filter(|host| host.snapshot().as_ref().is_some_and(|s| s.gpus_pending()))
      .map(|host| format!("{}: waiting for its first GPU reading.", host.host().name()))
      .collect::<Vec<_>>();
    let names: Vec<&str> = self
      .hosts
      .iter()
      .filter(|host| {
        host
          .snapshot()
          .as_ref()
          .is_some_and(|snapshot| snapshot.gpus().is_empty() && !snapshot.gpus_pending())
      })
      .map(|host| host.host().name().as_str())
      .collect();
    let missing = match names[..] {
      [] => None,
      [only] => Some(format!("{only} reports no GPU, so it has no line here.")),
      [ref rest @ .., last] => Some(format!(
        "{} and {last} report no GPU, so they have no line here.",
        rest.join(", ")
      )),
    };
    let text = pending.into_iter().chain(missing).collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
  }

  /// One graph of the overview, with its tabs. It can be lower than normal in a row with a height of its own.
  fn graph(&self, tabs: &[Metric], row: usize, is_sized: bool, cx: &Context<Self>) -> Stateful<Div> {
    let palette = &self.palette;
    let metric = self.overview.metric(tabs);
    let (title, subtitle) = describe(metric);
    let note = (metric == Metric::Gpu).then(|| self.gpu_note()).flatten();
    let has_title = self.settings.graph_titles();
    let graph = panel(palette)
      .id(SharedString::from(format!("graph-{}", name(tabs[0]))))
      .when(!has_title, |graph| {
        graph.aria_label(format!("{title}. {subtitle}")).role(Role::Group)
      });
    graph.child(self.metric_tabs(tabs, cx).test_support()).child(
      div()
        .flex()
        .flex_auto()
        .flex_col()
        .gap(px(16.0))
        .px(px(24.0))
        .py(px(20.0))
        .relative()
        .when(has_title, |graph| {
          graph.child(
            div()
              .flex()
              .flex_col()
              .gap(px(4.0))
              .child(heading(title, 15.0, palette))
              .child(div().text_color(palette.muted).child(subtitle)),
          )
        })
        .child(self.plot(metric, is_sized, cx))
        .children(note.map(|note| {
          div()
            .id("gpu-note")
            .aria_label(note.clone())
            .text_color(palette.muted)
            .text_size(palette.text_size(18.0))
            .child(note)
            .test_support()
        }))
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
          .tooltip(move |window, cx| Tooltip::new(words.clone()).build(window, cx))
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
          .child(div().flex_none().when(!is_up, |dot| dot.opacity(0.6)).child(dot(
            SMALL,
            if is_up {
              palette.gem(host.host().color())
            } else {
              palette.muted
            },
          )))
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
              .text_size(palette.text_size(18.0))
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
        panel.child(scroll::Across::new(
          "hosts-bar",
          div().id("hosts").child(
            div()
              .min_w(self.palette.text_width(1200.0))
              .text_size(palette.text_size(19.0))
              .w_full()
              .child(head)
              .child(
                div()
                  .id("host-rows")
                  .on_hover(cx.listener(|this, over: &bool, _, cx| {
                    this.overview.over_rows = *over;
                    cx.notify();
                  }))
                  .children(hosts.into_iter().map(|host| self.host_row(host, cx))),
              ),
          ),
        ))
      })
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

  /// The value of each shown host at the pointer, on a graph with a line for each of them.
  fn marks(&self, pointer: Pointer, metric: Metric, lines: &[Line]) -> Vec<Mark> {
    let hosts = self.hosts.iter();
    let shown = hosts.filter(|host| !self.overview.hidden.contains(host.host().name()));
    let marks = shown.zip(lines).filter_map(|(host, line)| {
      let reading = self.reading_at(pointer, host);
      let (spot, text, value) = match reading.and_then(|reading| Some((reading.at(), reading.value(metric)?))) {
        Some((at, value)) => (
          line.at(at, self.shown_span()),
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
      .h(crate::widget::scaled(50.0))
      .min_h(px(50.0))
      .items_center()
      .justify_center()
      .min_w(palette.text_width(110.0))
      .on_click(cx.listener(move |this, _, _, cx| {
        this.overview.open(metric);
        cx.notify();
      }))
      .on_drag(Tab(metric), move |_, _, _, cx| {
        mako.update(cx, |this, cx| {
          this.overview.dragging = Some(metric);
          this.overview.hover = None;
          cx.notify();
        });
        cx.new(|_| DraggedTab {
          mako: mako.clone(),
          metric,
        })
      })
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
        this.drop_tab(tab.0, metric, place, window, cx);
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
            .h(crate::widget::scaled(50.0))
            .min_h(px(50.0))
            .left(px(-2.0))
            .top_0()
            .w(px(2.0)),
        )
      })
      .child(icon(metric_icon(metric), LARGE, color))
      .child(label)
      .children(landing.map(|(_, is_after)| {
        let edge = div()
          .absolute()
          .bg(palette.accent)
          .h(crate::widget::scaled(50.0))
          .min_h(px(50.0))
          .top_0()
          .w(px(4.0));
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
        this.drop_tab(tab.0, onto, Place::Tabs, window, cx);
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

  fn plot(&self, metric: Metric, is_sized: bool, cx: &Context<Self>) -> Div {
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
      Metric::Latency => format::latency_ceiling(highest()),
      Metric::Load => format::ceiling(highest(), 1.0),
      Metric::Network if overview.range == Range::Live => overview
        .network
        .fit(self.captured_at, format::traffic_ceiling(highest(), 1e6, units)),
      Metric::Network => format::traffic_ceiling(highest(), 1e6, units),
      _ => 100.0,
    };
    let empty = (metric == Metric::Latency && highest() == 0.0).then(|| {
      if self.hosts.iter().all(|host| host.host().source() == SourceType::Local) {
        "No other host to measure yet"
      } else {
        "No latency in this time"
      }
    });
    let (gap, is_live) = (overview.range.gap(), overview.range == Range::Live);
    let smoothing = self.settings.graph_smoothing();
    let lines: Vec<_> = shown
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
    let values = overview.hover.map(|pointer| {
      let is_here = self.legend_metric() == metric;
      let time = is_here.then(|| format::ago(self.captured_at - self.time_at(pointer)));
      let marks = overview.tips[metric as usize].at(pointer, self.captured_at, || self.marks(pointer, metric, &lines));
      tip(pointer, time, marks, fitted, drawn, self)
    });
    let y_labels = (0..=fitted.rows).rev();
    let y_labels = y_labels.map(|step| format::mark(metric, top / fitted.rows as f64 * step as f64, units));
    let y_labels: Vec<String> = y_labels.collect();
    let axis = |labels: Vec<String>| {
      div()
        .flex()
        .justify_between()
        .text_color(palette.muted)
        .text_size(palette.text_size(17.0))
        .children(labels)
    };
    let mut times = self.time_labels(span);
    let room = f32::from(drawn.size.width);
    if room < NARROW * self.text_scale {
      times = times.into_iter().step_by(2).collect();
    }
    let character = if palette.face.custom { 13.6 } else { 8.5 } * self.text_scale;
    while times.len() > 2 && times.iter().map(|time| time.chars().count() + 1).sum::<usize>() as f32 * character > room
    {
      times = times.into_iter().step_by(2).collect();
    }
    let y_axis = |labels| {
      axis(labels)
        .flex_col()
        .flex_none()
        .min_w(self.palette.text_width(64.0))
        .text_right()
    };
    div()
      .flex()
      .flex_auto()
      .flex_col()
      .gap(px(8.0))
      .child(
        div()
          .flex()
          .flex_auto()
          .gap(px(12.0))
          .min_h(px(if is_sized { LEAST_HEIGHT } else { GRAPH_HEIGHT }))
          .child(
            y_axis(y_labels.clone())
              .id(SharedString::from(format!("axis-{}", name(metric))))
              .aria_label(y_labels.join(", "))
              .test_support(),
          )
          .child(
            div()
              .id(SharedString::from(format!("chart-{}", name(metric))))
              .cursor_crosshair()
              .flex_1()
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
              .children(empty.map(|text| {
                div()
                  .id("latency-empty")
                  .aria_label(text)
                  .absolute()
                  .inset_0()
                  .flex()
                  .items_center()
                  .justify_center()
                  .text_color(palette.muted)
                  .child(text)
                  .test_support()
              }))
              .children(values)
              .test_support(),
          ),
      )
      .child(
        div()
          .flex()
          .gap(px(12.0))
          // The same labels again, unseen, give the times the left edge of the graph.
          .child(y_axis(y_labels).h(px(0.0)).invisible())
          .child(axis(times).flex_1().min_w(px(0.0))),
      )
  }

  fn ranges(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    div()
      .bg(palette.panel)
      .border_2()
      .border_color(palette.line)
      .flex()
      .flex_wrap()
      .max_w_full()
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
      .h(crate::widget::scaled(44.0))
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
      self.overview.over_rows || self.overview.has_row_focus,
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
      None if metric == Metric::Latency && self.overview.range != Range::Live => self.readings(host).last()?.latency(),
      None => host.snapshot().as_ref()?.reading().value(metric),
    }
  }
}

pub struct OverviewScreen {
  /// Where the graph of each metric was drawn, in the order of `Metric::ALL`.
  areas: [Rc<Cell<Bounds<Pixels>>>; Metric::ALL.len()],
  /// The tab the user is dragging.
  dragging: Option<Metric>,
  /// The keyboard focus of the row of each host.
  focus: HashMap<String, FocusHandle>,
  has_row_focus: bool,
  hidden: HashSet<String>,
  history: Option<History>,
  /// Where the pointer is on the graph it was last over.
  hover: Option<Pointer>,
  /// The tab under a dragged one, and whether that one would land after it.
  landing: Option<(Metric, bool)>,
  pub(crate) legend: Legend,
  loading: Option<Task<()>>,
  network: Scale,
  /// The tabs the user opened, newest first. Each graph shows the newest of its own.
  opened: Vec<Metric>,
  order: RefCell<Option<Order<(Column, bool)>>>,
  over_rows: bool,
  /// A metric of the graph the pointer was last over, whose values the legend shows.
  pointed: Metric,
  range: Range,
  selected: Option<String>,
  sort: Option<(Column, bool)>,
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
      hover: None,
      landing: None,
      legend: Legend::new(cx),
      loading: None,
      network: Scale::default(),
      opened: Vec::new(),
      order: RefCell::default(),
      over_rows: false,
      pointed: Metric::default(),
      range: Range::default(),
      selected: None,
      sort: None,
      tips: Default::default(),
    }
  }

  /// Drops the loaded history, for when the names it goes by have changed.
  pub fn forget_history(&mut self) {
    self.history = None;
    self.loading = None;
  }

  /// Takes the values at the pointer away.
  pub fn hide_marks(&mut self) {
    self.hover = None;
  }

  pub fn leave(&mut self) {
    self.hover = None;
    self.over_rows = false;
    self.order.take();
    self.tips = Default::default();
    self.network = Scale::default();
    self.legend.close();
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

/// A metric tab on its way to another place.
struct Tab(Metric);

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
    Metric::Latency => "Latency",
    Metric::Load => "Load",
    Metric::Memory => "Memory",
    Metric::Network => "Network",
  }
}

/// The split places of both pages. A host also takes a tab in the middle of a box.
pub(super) fn places<T>(zone: impl Fn(&'static str, Place<T>) -> Stateful<Div>, middle: bool) -> Div {
  let share = relative(0.26);
  let side = |zone: Stateful<Div>| if middle { zone.flex_1() } else { zone.w(share) };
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
        .child(side(zone("Left", Place::Left)).h_full().test_support())
        .when(middle, |row| {
          row.child(zone("Onto", Place::Tabs).flex_1().h_full().test_support())
        })
        .child(side(zone("Right", Place::Right)).h_full().test_support()),
    )
    .child(zone("Below", Place::Below).h(share).w_full().test_support())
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
