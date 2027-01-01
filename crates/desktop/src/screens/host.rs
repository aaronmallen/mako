mod cpu;
mod drag;
mod gpu;
mod latency;
mod load;
mod memory;
mod network;
mod storage;
mod tasks;

use std::{
  cell::{Cell, RefCell},
  collections::{BTreeMap, HashMap, HashSet},
  rc::Rc,
};

use gpui_kit::{
  AnyElement, App, AppContext, Bounds, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
  MouseMoveEvent, ParentElement, Pixels, Rgba, Role, ScrollHandle, SharedString, Size, Stateful,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, canvas, component::input::InputState, div,
  prelude::FluentBuilder, px, relative,
};
use mako_config::{DiskScale, GraphSmoothing, Host, Layout, NetworkScale, Panel, SourceType};
use mako_model::{
  App as Application, AppState, CacheType, DiskUse, Interface, ItemId, Latency, Metric, Process, Snapshot, Starter,
  Tasks,
};
use mako_monitor::{Agent, HostState, LIVE_WINDOW_MS, Sample, Status};
use mako_sources::Stop;

use super::{
  Order, Screen,
  agent_update::is_refused,
  approval::Place,
  kept_back::{self, keeps_back},
  overview,
  sizing::{self, EdgeRow},
};
use crate::{
  app::Mako,
  chart::{Area, Frame, Line, Scale},
  format,
  icon::metric as metric_icon,
  palette::Palette,
  scroll,
  slide::Slide,
  tip::{Mark, Pointer, Values, tip},
  ui::{
    self, Kind, TextRole,
    bar::{bar, meter},
    button, button_of, choice, count, dashed,
    empty::empty,
    field::text_input,
    graph::{Look, graph},
    icon::{self, Icon, LARGE, dot, icon},
    line_toggle, marked, round_button, scaled,
    section::{self, dashed_box, graph_header, page_title, panel, panel_title},
    signs::{arrows, parts},
    table::{cell, head, row},
    tabs::{self, Tab, landing, pill, pills},
  },
};

/// The least height of a graph. It grows with the tallest panel of its row.
const CHART_HEIGHT: f32 = 240.0;
/// The least height of a graph in a row with a height of its own.
const LEAST_CHART: f32 = 60.0;
const LIVE_GAP: i64 = 15_000;

/// What a host moved on each interface before the user asked to count from zero, and when that was.
struct Baseline {
  at: i64,
  totals: BTreeMap<String, (f64, f64)>,
}

/// What the CPU graph of a host shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum CpuGraph {
  Busiest,
  Core(usize),
  #[default]
  Total,
}

impl CpuGraph {
  fn value(self, sample: &Sample) -> Option<f64> {
    match self {
      Self::Busiest => sample.cores().iter().copied().reduce(f64::max),
      Self::Core(core) => sample.cores().get(core).copied(),
      Self::Total => None,
    }
  }
}

/// How a host view looks. The maps go by host name, so that each host keeps its own.
pub struct HostScreen {
  app_focus: HashMap<String, FocusHandle>,
  /// Where the graph of each panel was drawn, in the order of `Panel`.
  areas: [Rc<Area>; Panel::ALL.len()],
  baselines: HashMap<String, Baseline>,
  busiest: Cell<Option<(i64, usize, f64)>>,
  cpu_graphs: HashMap<String, CpuGraph>,
  /// Whether tasks show CPU as a share of one core, and not of the whole host.
  cpu_of_core: bool,
  descending: bool,
  /// The app whose details each host view shows.
  details: HashMap<String, String>,
  disk: Scale,
  download: Scale,
  drag: drag::Drag,
  filter: Entity<InputState>,
  filtering: bool,
  fronts: HashMap<ItemId, Vec<Panel>>,
  host: Option<ItemId>,
  /// Where the pointer is, and on the graph of which panel.
  hover: Option<(usize, Pointer)>,
  /// How much of its height each panel can give away, and what it needs of that.
  gives: [Rc<Cell<(Pixels, f32)>>; Panel::ALL.len()],
  interfaces: HashMap<String, String>,
  layout: Option<Layout<Panel>>,
  /// Whether tasks show memory as a share of all the host has.
  memory_as_share: bool,
  pub(super) name_focus: FocusHandle,
  order: RefCell<Option<Order<TaskOrder>>>,
  over_rows: bool,
  panels: Vec<Panel>,
  /// The hosts that list their containers in place of their apps.
  reset_focus: FocusHandle,
  reset_layout: bool,
  showing_containers: HashSet<String>,
  sort: TaskSort,
  tab_focus: [FocusHandle; Panel::ALL.len()],
  task_focus: Cell<Option<usize>>,
  task_scroll: ScrollHandle,
  tips: [Values; Panel::ALL.len()],
  /// The focus of the button that updates the agent.
  pub(super) update_focus: FocusHandle,
  upload: Scale,
}

impl HostScreen {
  pub fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by name"));
    let mut previous = String::new();
    cx.observe(&filter, move |this, input, cx| {
      let text = input.read(cx).value();
      if previous != text.as_ref() {
        previous = text.to_string();
        this.host_screen.task_scroll.set_offset(Default::default());
      }
      cx.notify();
    })
    .detach();
    Self {
      app_focus: HashMap::new(),
      areas: Default::default(),
      baselines: HashMap::new(),
      busiest: Cell::default(),
      cpu_graphs: HashMap::new(),
      cpu_of_core: false,
      descending: true,
      details: HashMap::new(),
      disk: Scale::default(),
      download: Scale::default(),
      drag: drag::Drag::default(),
      filter,
      filtering: false,
      fronts: HashMap::new(),
      host: None,
      gives: Default::default(),
      hover: None,
      interfaces: HashMap::new(),
      layout: None,
      memory_as_share: false,
      name_focus: cx.focus_handle(),
      order: RefCell::default(),
      over_rows: false,
      panels: Panel::ALL.to_vec(),
      reset_focus: cx.focus_handle().tab_index(0).tab_stop(true),
      reset_layout: false,
      showing_containers: HashSet::new(),
      sort: TaskSort::Cpu,
      tab_focus: std::array::from_fn(|_| cx.focus_handle().tab_index(0)),
      task_focus: Cell::default(),
      task_scroll: ScrollHandle::new(),
      tips: Default::default(),
      update_focus: cx.focus_handle().tab_index(0).tab_stop(true),
      upload: Scale::default(),
    }
  }

  pub fn cancel_drag(&mut self) -> bool {
    self.drag.panel.take().is_some()
  }

  pub fn is_typing(&self, window: &Window, cx: &App) -> bool {
    self.filter.focus_handle(cx).is_focused(window)
  }

  /// The width of the widest graph in view.
  pub fn live_width(&self) -> Option<Pixels> {
    self
      .areas
      .iter()
      .filter_map(|area| area.take_width())
      .reduce(Pixels::max)
  }

  /// Opens with these panels, or with all of them when none are remembered.
  pub fn reset(&mut self, host: Option<&Host>, window: &mut Window, cx: &mut App) {
    self.hover = None;
    self.app_focus.clear();
    self.busiest.set(None);
    self.disk = Scale::default();
    self.download = Scale::default();
    self.drag = drag::Drag::default();
    self.task_focus.set(None);
    self.task_scroll = ScrollHandle::new();
    self.tips = Default::default();
    self.upload = Scale::default();
    self.over_rows = false;
    self.order.take();
    self.host = host.map(Host::id);
    self.reset_layout = false;
    self.layout = host.and_then(|host| host.layout().clone());
    self.panels = host.and_then(Host::panels).unwrap_or_else(|| Panel::ALL.to_vec());
    self.stop_filter(window, cx);
  }

  pub fn stop_filter(&mut self, window: &mut Window, cx: &mut App) {
    self.filtering = false;
    self.filter.update(cx, |filter, cx| filter.set_value("", window, cx));
  }

  /// Hides what the pointer shows on a graph.
  pub(super) fn hide_marks(&mut self) {
    self.hover = None;
  }

  fn apps<'a>(&self, name: &str, snapshot: &'a Snapshot) -> (bool, &'a [Application]) {
    if let Some(containers) = snapshot
      .containers()
      .as_ref()
      .filter(|_| self.showing_containers.contains(name))
    {
      return (true, containers);
    }
    match snapshot.tasks() {
      Tasks::Apps(apps) => (false, apps),
      Tasks::Processes(_) => (false, &[]),
    }
  }

  fn behind(&self, panel: Panel) -> bool {
    let tabs = self.tabs(panel);
    tabs.contains(&panel) && self.front(&tabs) != Some(panel)
  }

  fn front(&self, tabs: &[Panel]) -> Option<Panel> {
    let shown = |panel: &&Panel| self.panels.contains(panel) && tabs.contains(panel);
    self
      .host
      .and_then(|id| self.fronts.get(&id))
      .and_then(|recent| recent.iter().rev().find(shown))
      .or_else(|| tabs.iter().find(shown))
      .copied()
  }

  /// Measures the part of a panel that can get lower, down to this height.
  fn give(&self, panel: Panel, least: f32) -> impl IntoElement + use<> {
    let give = self.gives[panel as usize].clone();
    canvas(move |area, _, _| give.set((area.size.height, least)), |_, _, _, _| {})
      .absolute()
      .inset_0()
  }

  fn open(&mut self, panel: Panel) {
    let tabs = self.tabs(panel);
    if let Some(id) = self.host
      && tabs.len() > 1
    {
      let previous = self.front(&tabs);
      let recent = self.fronts.entry(id).or_default();
      recent.retain(|tab| *tab != panel && Some(*tab) != previous);
      recent.extend(previous.filter(|tab| *tab != panel));
      recent.push(panel);
    }
    self.hover = None;
  }

  fn sort_by(&mut self, sort: TaskSort) {
    self.descending = self.sort != sort || !self.descending;
    self.sort = sort;
  }

  fn tabs(&self, panel: Panel) -> Vec<Panel> {
    self
      .layout
      .as_ref()
      .and_then(|layout| layout.rows().iter().flatten().find(|tabs| tabs.contains(&panel)))
      .into_iter()
      .flatten()
      .filter(|tab| self.panels.contains(tab))
      .copied()
      .collect()
  }

  fn toggle(&mut self, panel: Panel) {
    let is_open = |open: Panel| self.panels.contains(&open) != (open == panel);
    self.panels = Panel::ALL.into_iter().filter(|open| is_open(*open)).collect();
    self.hover = None;
  }

  /// Whether none of the panels of a box show.
  pub(super) fn is_hidden(&self, tabs: &[Panel]) -> bool {
    self.front(tabs).is_none()
  }

  /// The panels of a row that show, from left to right.
  fn visible(&self, row: &[Vec<Panel>]) -> Vec<Panel> {
    row.iter().filter_map(|tabs| self.front(tabs)).collect()
  }

  #[cfg(test)]
  pub fn panel_focus(&self, panel: Panel) -> FocusHandle {
    self.tab_focus[panel as usize].clone()
  }

  #[cfg(test)]
  pub fn update_focus(&self) -> FocusHandle {
    self.update_focus.clone()
  }
}

impl Mako {
  /// What the live panels and the docs of a host have above them: its name, and the boxes that need the user.
  pub(super) fn host_top(&self, host: &HostState, cx: &Context<Self>) -> Div {
    let palette = self.palette;
    let name = host.host().name();
    let notice = self.agent_notice(host);
    let snapshot = host.snapshot().as_ref();
    let description = host.host().description().clone();
    let meta = snapshot.map(|snapshot| {
      format!(
        "{} cores · {} · {}",
        snapshot.core_count(),
        self.size(snapshot.memory().total()),
        format::uptime(snapshot.uptime())
      )
    });
    let (back, label, to) = if self.docs.from_changes.is_some() {
      ("Back to Changes", "← Changes", Screen::Changes)
    } else {
      ("Back to the overview", "← Overview", Screen::Overview)
    };
    let title = div()
      .flex()
      .flex_wrap()
      .gap_x(ui::gap::WORD)
      .gap_y(ui::gap::ROW)
      .items_center()
      .child(
        button("back", back, &palette)
          .on_click(cx.listener(move |this, _, window, cx| this.go(to.clone(), window, cx)))
          .child(arrows(label, palette.text))
          .test_support(),
      )
      .child(dot(
        LARGE,
        if host.is_up() {
          palette.gem(host.host().color())
        } else {
          palette.muted
        },
      ))
      .child(
        page_title(name.clone(), &palette)
          .id("host-name")
          .max_w_full()
          .aria_label(name.to_owned())
          .focus_visible(Styled::underline)
          .role(Role::Heading)
          .test_support()
          .track_focus(&self.host_screen.name_focus),
      )
      .child(self.source_badge(host))
      .child(div().max_w_full().text_color(palette.muted).text_hint().children(meta))
      .child(
        div()
          .flex()
          .flex_wrap()
          .max_w_full()
          .items_center()
          .gap(ui::gap::WORD)
          .child(self.docs_switch(cx))
          .children(if self.host_screen.layout.is_some() {
            Some(self.reset_button(name, cx).into_any_element())
          } else {
            // The button keeps its room, so that it moves no panel when it comes. It never comes while the docs show.
            (!self.docs.is_open).then(|| ui::room("Reset layout").into_any_element())
          }),
      )
      .when(
        self.host_screen.reset_layout && self.host_screen.layout.is_none(),
        |title| {
          title.child(
            div()
              .id("layout-reset")
              .absolute()
              .size(px(1.0))
              .overflow_hidden()
              .role(Role::Status)
              .aria_label(format!("The panels of {name} are back in their first order and size."))
              .test_support(),
          )
        },
      )
      .when(snapshot.is_some() && !self.docs.is_open, |title| {
        title.child(self.panel_toggles(snapshot, cx))
      });
    div()
      .flex()
      .flex_col()
      .gap(ui::gap::SECTION)
      .child(title)
      .when(!description.is_empty(), |page| {
        page.child(
          div()
            .line_height(relative(1.4))
            .max_w(self.palette.text_width(900.0))
            .child(description),
        )
      })
      .children(self.approval_box(Place::Page, host, cx))
      .children(notice.map(|notice| self.agent_strip(name, &notice, cx)))
  }

  /// Does what the page of a host needs before it is drawn.
  pub(super) fn prepare_host(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
    self.prepare_approvals(Place::Page, window, cx);
    let Some(host) = self.hosts.iter().find(|host| host.host().name() == name) else {
      return;
    };
    let has_panels = !self.docs.is_open && host.snapshot().is_some();
    let is_live = has_panels && matches!(host.status(), Status::Connected);
    if !is_live {
      self.sizing.cancel_drag();
    }
    if !cx.has_active_drag() || !is_live {
      self.host_screen.drag.panel = None;
    } else if self.host_screen.drag.panel.is_some() {
      let now = cx.background_executor().now();
      self.host_screen.drag.scroll(&self.scroll, now, window);
    }
    let mut before = std::mem::take(&mut self.host_screen.app_focus);
    if let Some(snapshot) = host.snapshot().as_ref() {
      let (_, apps) = self.host_screen.apps(name, snapshot);
      for app in apps {
        let focus = before
          .remove(app.name())
          .unwrap_or_else(|| cx.focus_handle().tab_index(0).tab_stop(true));
        self.host_screen.app_focus.insert(app.name().clone(), focus);
      }
    }
    if before.values().any(|focus| focus.is_focused(window)) {
      self.focus_page(window, cx);
    }
    let has_button = self.agent_notice(host).is_some_and(|notice| notice.press.is_some());
    if !has_button && self.host_screen.update_focus.is_focused(window) {
      window.focus(&self.host_screen.name_focus, cx);
    }
    let columns = self.host_columns(window);
    let flat = |row: &Vec<Vec<Panel>>| {
      let visible = self.host_screen.visible(row);
      match last_edge(&visible, columns) {
        None => 0,
        Some(_) if visible.len() > columns => 1,
        Some(_) => visible.len(),
      }
    };
    let layout = self.host_layout();
    let rows = layout.rows().iter().filter(|_| has_panels);
    self.follow_edges(rows.map(flat).collect(), window, cx);
  }

  pub(crate) fn press_on_host(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
    if key == "d" {
      self.show_docs(!self.docs.is_open, window, cx);
      return true;
    }
    if self.docs.is_open {
      return self.press_on_docs(key, window, cx);
    }
    let focus = &self.host_screen.tab_focus;
    let held = Panel::ALL
      .into_iter()
      .find(|tab| focus[*tab as usize].is_focused(window));
    if let Some(next) = held.and_then(|held| tabs::next(key, &self.host_screen.tabs(held), held)) {
      self.show_panel(next, window, cx);
      return true;
    }
    match key {
      "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" => {
        let index = usize::from(key.as_bytes()[0] - b'1');
        self.toggle_panel(Panel::ALL[index], window, cx);
      }
      "b" => self.step_interface(-1),
      "f" | "/" => {
        if !self.host_screen.panels.contains(&Panel::Tasks) {
          self.toggle_panel(Panel::Tasks, window, cx);
        }
        self.host_screen.open(Panel::Tasks);
        let mut shown = self
          .hosts
          .iter()
          .filter(|host| self.screen == Screen::Host(host.host().name().clone()));
        // There is no list to narrow, and no field to type into.
        if shown.any(holds_tasks_back) {
          return true;
        }
        self.host_screen.filtering = true;
        let filter = self.host_screen.filter.clone();
        filter.update(cx, |filter, cx| filter.focus(window, cx));
      }
      "left" | "right" => {
        self.host_screen.sort = match self.host_screen.sort {
          TaskSort::Cpu => TaskSort::Memory,
          TaskSort::Memory => TaskSort::Cpu,
        };
      }
      "n" => self.step_interface(1),
      "r" => self.host_screen.descending = !self.host_screen.descending,
      _ => return false,
    }
    true
  }

  pub(crate) fn render_host(
    &mut self,
    name: &str,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> impl IntoElement + use<> {
    self.prepare_host(name, window, cx);
    let Some(host) = self.hosts.iter().find(|host| host.host().name() == name) else {
      return div().child(format!("There is no host named {name}."));
    };
    let body = match host.snapshot() {
      _ if self.docs.is_open => self.render_docs(host, window, cx).into_any_element(),
      Some(snapshot) => self.panels(host, snapshot, window, cx).into_any_element(),
      None => self.absence(host, cx).into_any_element(),
    };
    self.host_top(host, cx).child(body)
  }

  fn absence(&self, host: &HostState, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let seen = host.last_seen().filter(|_| !host.is_up()).map(|at| {
      format!(
        "Last seen at {}. ",
        format::moment(at, self.captured_at, self.settings.clock())
      )
    });
    let agent = host.agent().as_ref();
    let updated = agent
      .map(|agent| format!("Updated to {}", agent.version()))
      .unwrap_or_default();
    let (title, reason) = match host.status() {
      Status::CertificateChanged {
        ..
      } => {
        let reason = "Its certificate changed, so Mako stopped talking to it. Open Servers to review it.";
        ("This host is offline", Some(reason.to_owned()))
      }
      // The strip above says why.
      Status::Offline(_) if is_refused(host) => ("This host is offline", None),
      Status::Offline(reason) => ("This host is offline", Some(reason.clone())),
      Status::Restarting(_) => ("The agent is restarting", None),
      Status::Stopped {
        reason,
        stop,
      } => {
        let reason = match stop {
          Stop::KeyOwner => {
            "Mako needs the name of the account that owns its key, so it stopped talking to this host. Open Servers and \
             choose Fix it."
          }
          Stop::Other => reason,
          Stop::PlainHttp => {
            "Its address starts with http://, and Mako sends no key there. Open Servers and change the address to \
             https://."
          }
        };
        ("Mako stopped talking to this host", Some(reason.to_owned()))
      }
      Status::Connected if host.is_slow() => ("This host is slow to read", None),
      Status::Connected if agent.is_some_and(Agent::is_updated) => (updated.as_str(), None),
      Status::Connected => ("Waiting for its first reading", None),
      Status::Pending => ("Waiting for this host", None),
    };
    let promise = match (host.status(), host.host().source()) {
      (
        Status::CertificateChanged {
          ..
        }
        | Status::Stopped {
          ..
        },
        _,
      ) => "",
      _ if host.is_slow() => "Its agent answers, but has sent no reading for a while. The next one shows here.",
      (Status::Connected, SourceType::Agent) => "The agent is back. Waiting for its first reading.",
      (Status::Connected, _) => "Mako is connected. The first reading comes in a moment.",
      (Status::Restarting(_), _) => "Readings come back in a few seconds. The history it kept stays.",
      (Status::Offline(_), _) if is_refused(host) => "",
      (Status::Pending, _) => "Mako has not heard from it yet. Readings will show here after first contact.",
      (_, SourceType::Agent) => "Its agent will send the readings it kept while away once it reconnects.",
      (_, SourceType::Local) => "Mako will read this computer again in a moment.",
      (_, SourceType::Ssh) => "Its history has a gap until Mako reaches it again.",
      (_, SourceType::TrueNas) => "Mako will read the history TrueNAS kept once it reconnects.",
    };
    let body = format!("{}{promise}", seen.unwrap_or_default());
    let words = empty("absence", title, body, palette)
      .items_center()
      .max_w(palette.text_width(720.0))
      .py(px(48.0))
      .text_center()
      .children(reason.map(|reason| div().max_w_full().text_color(palette.warn).child(reason)))
      .child(
        button("read-docs", "Read its docs", palette)
          .on_click(cx.listener(|this, _, window, cx| this.show_docs(true, window, cx)))
          .child("Read its docs")
          .test_support(),
      );
    panel(palette).items_center().child(words.test_support())
  }

  /// The rows of a host that nobody arranged.
  fn first_host_layout(&self) -> Layout<Panel> {
    let shown = &self.host_screen.panels;
    Layout::first(&self.settings.arranged(&Panel::ALL), shown).with_halves(shown)
  }

  /// How many panels stand side by side at most.
  fn host_columns(&self, window: &Window) -> usize {
    let room = available(window) / self.width_scale();
    if room >= 1248.0 {
      3
    } else if room >= 904.0 {
      2
    } else {
      1
    }
  }

  /// The saved rows of the shown host, or its first ones.
  pub(super) fn host_layout(&self) -> Layout<Panel> {
    let saved = self.host_screen.layout.clone();
    saved.unwrap_or_else(|| self.first_host_layout())
  }

  /// Whether the row of a panel has a height of its own.
  fn is_sized(&self, panel: Panel) -> bool {
    let layout = self.sizing.apply(self.host_layout());
    let mut rows = layout.rows().iter();
    let row = rows.position(|row| row.iter().flatten().any(|other| *other == panel));
    row.is_some_and(|row| layout.height(row).is_some())
  }

  /// The least height of a row: all that its tallest panel holds beside a low graph or list.
  pub(super) fn least_panel_row(&self, row: usize, boxes: &HashMap<(usize, usize), Size<Pixels>>) -> f32 {
    let layout = self.host_layout();
    let visible = layout.rows().get(row).map(|row| self.host_screen.visible(row));
    let least = visible.iter().flatten().enumerate().filter_map(|(place, panel)| {
      let (give, least) = self.host_screen.gives[*panel as usize].get();
      Some(f32::from(boxes.get(&(row, place))?.height - give) + least)
    });
    least.fold(0.0, f32::max)
  }

  /// The graph of a panel over the last two minutes, with the values at the pointer while that is over it.
  fn live_chart(&self, panel: Panel, lines: Vec<Series>, cx: &Context<Self>) -> Stateful<Div> {
    let palette = &self.palette;
    let index = panel as usize;
    let latency = panel == Panel::Latency;
    let area = self.host_screen.areas[index].clone();
    let drawn = area.get();
    let frame = Frame {
      grid: palette.grid,
      height: CHART_HEIGHT,
      rows: 2,
    };
    let span = (self.captured_at - LIVE_WINDOW_MS, self.captured_at);
    let pointer = self.host_screen.hover.filter(|(over, _)| *over == index);
    let smoothing = self.settings.graph_smoothing();
    let drawn_lines: Vec<_> = lines
      .iter()
      .map(|series| series.line(span, smoothing, latency))
      .collect();
    let values = pointer.map(|(_, pointer)| {
      let back = (LIVE_WINDOW_MS as f64 * f64::from(1.0 - pointer.x)) as i64;
      let marks = lines.iter().zip(&drawn_lines).filter_map(|(line, drawn)| {
        line.mark(self.shown_at() - back, span, drawn, &self.slide).or_else(|| {
          latency.then(|| Mark {
            color: line.color,
            name: line.name.into(),
            spot: None,
            text: "n/a".into(),
            value: 0.0,
          })
        })
      });
      let time = format::ago(back);
      tip(
        pointer,
        time,
        self.host_screen.tips[index].at(pointer, self.shown_at(), true, || marks.collect()),
        frame.fitted(drawn.size.height),
        drawn,
        self,
      )
    });
    let least = if self.is_sized(panel) {
      LEAST_CHART
    } else {
      CHART_HEIGHT
    };
    let look = Look {
      corners: None,
      frame,
      pointer: pointer.map(|(_, pointer)| pointer.x),
      slide: self.slide.share(),
      values: Vec::new(),
    };
    let id = SharedString::from(format!("chart-{panel:?}"));
    graph(id, drawn_lines, look, area, palette)
      .flex_auto()
      .min_h(px(least))
      .child(self.host_screen.give(panel, LEAST_CHART))
      .when(matches!(panel, Panel::Latency | Panel::Load), |graph| {
        graph
          .role(Role::Image)
          .aria_label(format!("{} over the last two minutes, graph", panel_name(panel, None)))
      })
      .on_hover(cx.listener(move |this, is_over: &bool, _, cx| {
        if !is_over && this.host_screen.hover.is_some_and(|(over, _)| over == index) {
          this.host_screen.hover = None;
          cx.notify();
        }
      }))
      .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
        let area = this.host_screen.areas[index].get();
        if let Some(pointer) = Pointer::over(area, event.position).filter(|_| !cx.has_active_drag()) {
          this.host_screen.hover = Some((index, pointer));
          cx.notify();
        }
      }))
      .children(values)
  }

  /// What stands in a panel in place of its graph, and the room under it that a lower row takes away.
  fn no_graph(&self, panel: Panel, id: &'static str, words: String) -> [AnyElement; 2] {
    let words = div()
      .id(id)
      .aria_label(words.clone())
      .pb(px(32.0))
      .pt(ui::gap::WORD)
      .px(ui::gap::EDGE)
      .text_color(self.palette.muted)
      .child(words)
      .test_support();
    let rest = div().flex_1().relative().child(self.host_screen.give(panel, 0.0));
    [words.into_any_element(), rest.into_any_element()]
  }

  fn panel_box(&self, open: Panel, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = self.palette;
    let tabs = self.host_screen.tabs(open);
    let has_title = self.settings.graph_titles();
    panel(&palette).when(tabs.len() > 1, |body| {
      let row = tabs.into_iter().map(|tab| {
        let label = panel_name(tab, Some(snapshot));
        let part = pill(
          SharedString::from(format!("tab-{tab:?}")),
          &Tab::new(tab, label),
          panel_icon(tab),
          has_title,
          tab == open,
          &self.host_screen.tab_focus[tab as usize],
          &palette,
        )
        // "Processes" is longer than the name of any graph.
        .when(has_title, |part| part.min_w(palette.text_width(120.0)))
        .on_click(cx.listener(move |this, _, window, cx| this.show_panel(tab, window, cx)));
        self
          .panel_handle(part, tab, label, cx)
          .when(
            self.host_screen.drag.panel.is_some_and(|moving| moving != tab),
            |part| part.children(self.tab_places(tab, cx)),
          )
          .test_support()
      });
      let bar = pills(("panel-tabs", open as usize), "Panels in this box", row);
      body.child(bar.child(self.host_screen.drag.measure(open)))
    })
  }

  fn panel_heading(&self, panel: Panel, snapshot: &Snapshot, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    (self.host_screen.tabs(panel).len() < 2).then(|| {
      let label = panel_name(panel, Some(snapshot));
      let has_title = self.settings.graph_titles();
      let title = if has_title {
        // As tall as a button, so that it keeps its place when the buttons go to a second line.
        panel_title(Some(panel_icon(panel)), label, &self.palette).min_h(scaled(44.0))
      } else {
        // The icon alone is easy to press.
        div()
          .flex()
          .flex_none()
          .items_center()
          .justify_center()
          .mx(px(-11.0))
          .size(scaled(44.0))
          .child(icon(panel_icon(panel), LARGE, self.palette.accent_ink))
      };
      let title = title
        .id(SharedString::from(format!("handle-{panel:?}")))
        .when(!has_title, |title| title.aria_label(label).role(Role::Heading));
      let hint = if has_title {
        format!("Drag to move {label}")
      } else {
        format!("{label}. Drag to move it")
      };
      self
        .panel_handle(section::handle(title, hint, &self.palette), panel, label, cx)
        .test_support()
    })
  }

  /// The head of a panel with a graph: what belongs to its name, and its values at the right of the first line.
  fn panel_head(&self, name: Div, temperature: Option<AnyElement>, value: Option<String>) -> Div {
    let palette = &self.palette;
    graph_header()
      .items_start()
      .child(
        name
          .flex()
          .flex_1()
          .flex_wrap()
          .gap_x(ui::gap::ROW)
          .gap_y(ui::gap::WORD)
          .items_center()
          .min_h(scaled(52.0))
          .min_w(px(0.0)),
      )
      .child(
        div()
          .flex()
          .flex_none()
          .gap(ui::gap::ROW)
          .items_center()
          // Leaves room for the name in a narrow panel.
          .max_w(relative(0.75))
          .min_h(scaled(52.0))
          .text_color(palette.muted)
          .children(temperature)
          .children(value.map(|value| self.reading(value).flex_none())),
      )
  }

  fn panel_toggles(&self, snapshot: Option<&Snapshot>, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let names = Panel::ALL.map(|panel| panel_name(panel, snapshot));
    div()
      .flex()
      .flex_wrap()
      .gap(ui::gap::TIGHT)
      .ml_auto()
      .children(
        Panel::ALL
          .into_iter()
          .zip(names)
          .enumerate()
          .map(|(index, (panel, name))| {
            let is_open = self.host_screen.panels.contains(&panel);
            let behind = self.host_screen.behind(panel);
            let (state, tip) = if behind {
              ("behind a tab", "Bring it to the front")
            } else if is_open {
              ("shown", "Hide it")
            } else {
              ("hidden", "Show it")
            };
            let label = format!("{} {name}", index + 1);
            let kind = if is_open { Kind::Plain } else { Kind::Bare };
            button_of(kind, ("panel", index), format!("{label}, {state}"), palette)
              .tooltip(ui::tooltip(tip, palette))
              .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_panel(panel, window, cx);
                cx.notify();
              }))
              // All eight stand on one line in a window of 1000 pixels.
              .px(ui::gap::WORD)
              .map(|toggle| {
                if behind {
                  dashed(toggle, palette.accent)
                } else if is_open {
                  marked(toggle, palette)
                } else {
                  toggle
                }
              })
              .child(label)
              .test_support()
          }),
      )
  }

  fn panels(&self, host: &HostState, snapshot: &Snapshot, window: &Window, cx: &Context<Self>) -> Div {
    let available = available(window);
    let columns = self.host_columns(window);
    let screen = &self.host_screen;
    if screen.panels.is_empty() {
      let words = "All eight panels are hidden. Press 1 to 8 to bring one back.";
      let empty = dashed_box(&self.palette)
        .items_center()
        .py(px(32.0))
        .text_center()
        .text_color(self.palette.muted)
        .id("no-panels")
        .aria_label(words)
        .child(words)
        .test_support();
      return div().child(empty);
    }
    let layout = self.sizing.apply(self.host_layout());
    let mut rows = div().flex().flex_col().gap(ui::gap::SECTION);
    for (at, row) in layout.rows().iter().enumerate() {
      let visible = screen.visible(row);
      let names: Vec<_> = visible.iter().map(|open| panel_name(*open, Some(snapshot))).collect();
      let is_flat = visible.len() <= columns;
      // A hidden panel leaves its room to the others.
      let shares = layout.shares(at).filter(|_| is_flat);
      let shares = shares.map(|shares| {
        let shares = shares.iter().zip(row);
        let shares = shares.filter(|(_, tabs)| !screen.is_hidden(tabs));
        shares.map(|(share, _)| *share).collect::<Vec<_>>()
      });
      let count = if is_flat { visible.len() } else { columns };
      let shares = shares.unwrap_or_else(|| vec![1.0; count]);
      let gaps = 24.0 * (count as f32 - 1.0);
      let widths = sizing::widths(&shares, available - gaps, self.least_width());
      let edges = last_edge(&visible, columns).map(|stop| EdgeRow {
        at,
        height: layout.height(at),
        is_flat,
        names: &names,
        stop,
        widths: &widths,
      });
      let edges = edges.as_ref().filter(|_| screen.drag.panel.is_none());
      for (index, chunk) in visible.chunks(columns).enumerate() {
        let first = index * columns;
        // A list alone in its row is as tall as what it lists.
        let is_list = *chunk == [Panel::Tasks];
        let height = layout.height(at).filter(|_| !is_list);
        let half = columns > 1 && row.len() == 1 && layout.shares(at).is_some() && !is_list;
        let count = if half { 2 } else { chunk.len() } as f32;
        let even = (available - 24.0 * (count - 1.0)) / count;
        let boxes = self.sizing.boxes.clone();
        let line = div()
          .flex()
          .gap(ui::gap::SECTION)
          .on_children_prepainted(move |bounds, _, _| {
            let sizes = bounds.iter().map(|bounds| bounds.size).enumerate();
            let sizes = sizes.map(|(place, size)| ((at, first + place), size));
            boxes.borrow_mut().extend(sizes);
          })
          .when_some(height, |line, height| line.min_h(px(height as f32)));
        rows = rows.child(line.children(chunk.iter().enumerate().map(|(place, &open)| {
          let width = if is_flat && !half { widths[place] } else { even };
          let edges = edges.filter(|_| !is_list);
          let edges = edges.map(|row| self.edges(row, first + place, window, cx));
          let panel = match open {
            Panel::Cpu => self.cpu_panel(host, snapshot, width, cx),
            Panel::Gpu => self.gpu_panel(host, snapshot, cx),
            Panel::Latency => self.latency_panel(host, snapshot, cx),
            Panel::Load => self.load_panel(host, snapshot, cx),
            Panel::Memory => self.memory_panel(host, snapshot, cx),
            Panel::Network => self.network_panel(host, snapshot, cx),
            Panel::Storage => self.storage_panel(host, snapshot, cx),
            Panel::Tasks => self.task_panel(host, snapshot, chunk.len() > 1, window, cx),
          };
          panel
            .id(SharedString::from(format!("panel-{open:?}")))
            .aria_label(panel_name(open, Some(snapshot)))
            .role(Role::Group)
            .relative()
            .when_some(screen.drag.panel, |body, moving| {
              let own = open == moving || screen.tabs(open).contains(&moving);
              body
                .when(own, |body| body.opacity(0.6))
                .child(self.panel_places(open, &layout, &visible, columns, snapshot, cx))
            })
            .children(edges.into_iter().flatten())
            .w(px(width))
            .test_support()
        })));
      }
    }
    rows
  }

  /// A rate with its name, in the head of a panel.
  fn rate(&self, name: &'static str, value: String) -> Div {
    div()
      .flex()
      .gap(ui::gap::TIGHT)
      .items_baseline()
      .child(arrows(name, self.palette.muted).text_hint())
      .child(self.reading(value).min_w(self.palette.text_width(94.0)))
  }

  fn reading(&self, text: String) -> Div {
    div()
      .min_w(self.palette.text_width(56.0))
      .text_color(self.palette.strong)
      .text_right()
      .text_figure()
      .child(text)
  }

  /// Puts the panels of the shown host back in their first order and size.
  fn reset_button(&self, name: &str, cx: &Context<Self>) -> impl IntoElement + use<> {
    let palette = &self.palette;
    let hint = format!("Puts the panels of {name} back in the order and the sizes Mako starts with");
    dashed(button("reset-host-layout", "Reset layout", palette), palette.line)
      .tooltip(ui::tooltip(hint, palette))
      .on_click(cx.listener(|this, event: &gpui_kit::ClickEvent, window, cx| {
        let Screen::Host(name) = &this.screen else { return };
        let screen = &mut this.host_screen;
        match this.monitor.change_layout(name, &screen.panels, |_| None) {
          Ok(()) => {
            this.sizing.drop_change();
            screen.layout = None;
            screen.reset_layout = true;
            screen.hover = None;
            if event.is_keyboard() {
              window.focus(&screen.name_focus, cx);
            }
          }
          Err(error) => this.error = Some(format!("The settings were not saved: {error}").into()),
        }
        cx.notify();
      }))
      .child("Reset layout")
      .test_support()
      .track_focus(&self.host_screen.reset_focus)
  }

  fn size(&self, bytes: u64) -> String {
    format::size(bytes as f64, self.settings.units())
  }

  /// Opens a panel that shares its box, and gives its tab the keyboard.
  fn show_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
    self.host_screen.open(panel);
    window.focus(&self.host_screen.tab_focus[panel as usize], cx);
    cx.notify();
  }

  /// A few choices, of which one is in force.
  fn switch<T: Copy + PartialEq + 'static>(
    &self,
    label: &'static str,
    now: T,
    choices: &[(&'static str, T)],
    set: impl Fn(&mut Self, T) + Clone + 'static,
    cx: &Context<Self>,
  ) -> Div {
    let palette = &self.palette;
    ui::choices(
      choices.iter().map(|(name, value)| {
        let (set, value) = (set.clone(), *value);
        let id = SharedString::from(format!("{label}: {name}"));
        choice(id, *name, value == now, palette)
          .on_click(cx.listener(move |this, _, _, cx| {
            set(this, value);
            cx.notify();
          }))
          .test_support()
      }),
      false,
      palette,
    )
  }

  /// Shows or hides a panel, and remembers it for this host.
  fn toggle_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
    if self.host_screen.behind(panel) {
      self.host_screen.open(panel);
      if self.host_screen.is_typing(window, cx) {
        self.focus_page(window, cx);
      }
      return;
    }
    // The rows change with the panels.
    self.sizing.cancel_drag();
    self.finish_edge(cx);
    if self.host_screen.drag.panel == Some(panel) {
      self.host_screen.drag.panel = None;
    }
    self.host_screen.toggle(panel);
    if self.host_screen.panels.contains(&panel) {
      self.host_screen.open(panel);
    }
    for tab in Panel::ALL {
      if self.host_screen.tab_focus[tab as usize].is_focused(window)
        && (!self.host_screen.panels.contains(&tab) || self.host_screen.tabs(tab).len() < 2)
      {
        self.focus_page(window, cx);
      }
    }
    let Screen::Host(name) = &self.screen else {
      return;
    };
    if let Err(error) = self.monitor.set_panels(name, self.host_screen.panels.clone()) {
      log::warn!("cannot remember the panels of {name}: {error}");
    }
  }

  fn traffic(&self, bytes: f64) -> String {
    format::traffic(bytes, self.settings.network_units())
  }

  /// A share of the whole over time, as the only line of its graph.
  fn usage(&self, host: &HostState, name: &'static str, values: impl Iterator<Item = (i64, Option<f64>)>) -> Series {
    Series {
      color: self.palette.gem(host.host().color()),
      dashed: false,
      filled: true,
      name,
      text: Box::new(format::percent),
      top: 100.0,
      values: values.collect(),
    }
  }

  fn usage_chart(&self, host: &HostState, panel: Panel, metric: Metric, cx: &Context<Self>) -> Stateful<Div> {
    let values = host.live().iter().map(|reading| (reading.at(), reading.value(metric)));
    self.live_chart(panel, vec![self.usage(host, overview::name(metric), values)], cx)
  }
}

/// One line of a live graph, and how to write its values.
struct Series {
  color: Rgba,
  dashed: bool,
  filled: bool,
  name: &'static str,
  text: Box<dyn Fn(f64) -> String>,
  top: f64,
  values: Vec<(i64, Option<f64>)>,
}

impl Series {
  fn dashed(mut self) -> Self {
    self.dashed = true;
    self
  }

  /// Fills the room under the line.
  fn filled(mut self) -> Self {
    self.filled = true;
    self
  }

  fn line(&self, span: (i64, i64), smoothing: GraphSmoothing, is_latency: bool) -> Line {
    let line = if is_latency {
      Line::latency(&self.values, span, self.top, LIVE_GAP, self.color, smoothing, true)
    } else {
      let values = self.values.iter().copied();
      Line::new(values, span, self.top, LIVE_GAP, self.color, smoothing).live()
    };
    let line = if self.dashed { line.dashed() } else { line };
    if self.filled { line.filled() } else { line }
  }

  /// The value nearest to a moment, unless the line has a gap there or that reading has no value. Its mark stands on the
  /// line as it is drawn.
  fn mark(&self, at: i64, span: (i64, i64), line: &Line, slide: &Slide) -> Option<Mark> {
    let (read, value) = self.values.iter().min_by_key(|(read, _)| (read - at).abs())?;
    let value = value.filter(|_| (read - at).abs() <= LIVE_GAP)?;
    Some(Mark {
      color: self.color,
      name: self.name.into(),
      spot: slide.spot(line, *read, span),
      text: (self.text)(value),
      value,
    })
  }
}

#[derive(PartialEq)]
struct TaskOrder {
  descending: bool,
  filter: String,
  sort: TaskSort,
  title: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskSort {
  Cpu,
  Memory,
}

/// The width that the panels have.
fn available(window: &Window) -> f32 {
  f32::from(window.viewport_size().width).min(1360.0) - 48.0
}

/// A line under a graph, with room for this many characters.
fn caption(id: &'static str, text: String, room: u8, palette: &Palette) -> impl IntoElement + use<> {
  parts([(text.clone(), room)], palette.muted)
    .id(id)
    .aria_label(text)
    .text_hint()
    .test_support()
}

/// Two lines under a graph, beside each other where they fit.
fn captions(left: impl IntoElement, right: impl IntoElement) -> Div {
  div()
    .flex()
    .flex_wrap()
    .gap_x(ui::gap::SECTION)
    .gap_y(ui::gap::TIGHT)
    .justify_between()
    .child(left)
    .child(right)
}

/// The place of the last of these panels with an edge under it. A list that is alone in its line is as tall as what it
/// lists, and has none.
fn last_edge(visible: &[Panel], columns: usize) -> Option<usize> {
  let mut lines = visible.chunks(columns).enumerate().rev();
  let (line, panels) = lines.find(|(_, line)| **line != [Panel::Tasks])?;
  Some(line * columns + panels.len() - 1)
}

/// Whether a host sends no processes, since it has not approved this Mako.
fn holds_tasks_back(host: &HostState) -> bool {
  keeps_back(host) && host.snapshot().as_ref().is_some_and(Snapshot::tasks_withheld)
}

fn panel_icon(panel: Panel) -> &'static Icon {
  match panel {
    Panel::Cpu => metric_icon(Metric::Cpu),
    Panel::Gpu => metric_icon(Metric::Gpu),
    Panel::Latency => metric_icon(Metric::Latency),
    Panel::Load => metric_icon(Metric::Load),
    Panel::Memory => metric_icon(Metric::Memory),
    Panel::Network => metric_icon(Metric::Network),
    Panel::Storage => metric_icon(Metric::Disk),
    Panel::Tasks => &icon::LIST,
  }
}

fn panel_name(panel: Panel, snapshot: Option<&Snapshot>) -> &'static str {
  match panel {
    Panel::Cpu => "CPU",
    Panel::Gpu => "GPU",
    Panel::Latency => "Latency",
    Panel::Load => "Load",
    Panel::Memory => "Memory",
    Panel::Network => "Network",
    Panel::Storage => storage_title(snapshot),
    Panel::Tasks => match snapshot.map(Snapshot::tasks) {
      Some(Tasks::Apps(_)) => "Apps",
      _ => "Processes",
    },
  }
}

fn share(part: u64, whole: u64) -> f64 {
  if whole == 0 {
    return 0.0;
  }
  (part as f64 / whole as f64 * 100.0).min(100.0)
}

fn storage_title(snapshot: Option<&Snapshot>) -> &'static str {
  match snapshot.map(Snapshot::tasks) {
    Some(Tasks::Apps(_)) => "Pools",
    _ => "Disks",
  }
}

/// The part of a panel that stands under its graph.
fn under_graph() -> Div {
  div()
    .flex()
    .flex_col()
    .gap(ui::gap::ROW)
    .pb(ui::gap::GROUP)
    .pt(ui::gap::ROW)
    .px(ui::gap::EDGE)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod series {
    use super::*;

    mod mark {
      use pretty_assertions::assert_eq;

      use super::*;

      fn series(top: f64, values: Vec<(i64, Option<f64>)>) -> Series {
        Series {
          color: gpui_kit::rgb(0),
          dashed: false,
          filled: false,
          name: "Down",
          text: Box::new(format::rate),
          top,
          values,
        }
      }

      fn mark(series: &Series, at: i64, span: (i64, i64)) -> Option<Mark> {
        series.mark(
          at,
          span,
          &series.line(span, GraphSmoothing::Low, false),
          &Slide::new(std::time::Instant::now()),
        )
      }

      #[test]
      fn it_places_each_line_on_its_own_scale() {
        let down = series(100e6, vec![(50, Some(20e6))]);
        let up = series(1e6, vec![(50, Some(5e5))]);
        let marks = [down, up].map(|line| mark(&line, 50, (0, 100)).unwrap());
        assert_eq!(
          marks.each_ref().map(|mark| mark.spot),
          [Some((0.5, 0.2)), Some((0.5, 0.5))]
        );
        assert_eq!(
          marks.each_ref().map(|mark| mark.text.as_str()),
          ["20.0 MB/s", "500 KB/s"]
        );
      }

      #[test]
      fn it_takes_no_value_from_another_moment() {
        let line = series(100.0, vec![(0, Some(1.0)), (1000, None), (2000, Some(3.0))]);
        assert!(mark(&line, 1100, (0, 2000)).is_none());
        // The mark stands on the smoothed line, and its value is the reading.
        let last = mark(&line, 1600, (0, 2000)).unwrap();
        assert_eq!((last.value, last.spot), (3.0, Some((1.0, 0.025))));
        assert!(mark(&line, 2001 + LIVE_GAP, (0, 2000)).is_none());
      }
    }
  }
}
