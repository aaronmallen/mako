mod drag;

use std::{
  cell::{Cell, RefCell},
  collections::{BTreeMap, HashMap, HashSet},
  rc::Rc,
};

use gpui_kit::{
  App, AppContext, Bounds, Context, Div, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
  MouseMoveEvent, ParentElement, Pixels, Rgba, Role, ScrollHandle, SharedString, Size, Stateful,
  StatefulInteractiveElement, Styled, TestSupportExt, Window, canvas,
  component::{
    input::{Input, InputState},
    tooltip::Tooltip,
  },
  div,
  prelude::FluentBuilder,
  px, relative,
};
use mako_config::{DiskScale, GraphSmoothing, Host, Layout, NetworkScale, Panel, SourceType};
use mako_model::{
  App as Application, AppState, CacheType, DiskUse, Interface, ItemId, Latency, Metric, Process, Snapshot, Tasks,
};
use mako_monitor::{Agent, HostState, LIVE_WINDOW_MS, Sample, Status};
use mako_sources::Stop;

use super::{
  Order, Screen,
  agent_update::is_refused,
  approval::Place,
  overview::{self, cell, row},
  sizing::{self, EdgeRow},
};
use crate::{
  app::Mako,
  chart::{Frame, Line, Scale, chart},
  format,
  icon::metric as metric_icon,
  scroll,
  tip::{Mark, Pointer, Values, tip},
  ui::icon::{self, Icon, LARGE, dot, icon},
  widget::{
    arrows, bar, button, count, heading, meter, panel, panel_header, panel_title, parts, segment, strong, toggled,
  },
};

/// The least height of a graph. It grows with the tallest panel of its row.
const CHART_HEIGHT: f32 = 120.0;
/// The top of the disk graph when its scale is fixed, in bytes a second.
const DISK_TOP: f64 = 200e6;
/// The least height of a graph in a row with a height of its own.
const LEAST_CHART: f32 = 60.0;
/// The least height of a list beside a graph, in such a row.
const LEAST_LIST: f32 = 160.0;
const LIVE_GAP: i64 = 15_000;
/// Bytes a second in one megabit a second.
const MEGABIT: f64 = 125_000.0;
const TASK_ROWS: usize = 50;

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
  areas: [Rc<Cell<Bounds<Pixels>>>; Panel::ALL.len() + 1],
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
  tab_focus: [FocusHandle; 6],
  task_focus: Cell<Option<usize>>,
  task_scroll: ScrollHandle,
  tips: [Values; Panel::ALL.len() + 1],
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
      tab_focus: std::array::from_fn(|_| cx.focus_handle().tab_index(0).tab_stop(true)),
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
    self.panels = host
      .and_then(|host| host.panels().clone())
      .unwrap_or_else(|| Panel::ALL.to_vec());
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
      .gap_x(px(12.0))
      .gap_y(px(12.0))
      .items_center()
      .child(
        button("back", back, &palette)
          .bg(palette.panel)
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
        heading(name.clone(), 18.0, &palette)
          .id("host-name")
          .max_w_full()
          .aria_label(name.to_owned())
          .focus_visible(Styled::underline)
          .role(Role::Heading)
          .test_support()
          .track_focus(&self.host_screen.name_focus),
      )
      .child(self.source_badge(host))
      .child(div().text_color(palette.muted).max_w_full().children(meta))
      .child(
        div()
          .flex()
          .flex_wrap()
          .max_w_full()
          .items_center()
          .gap(px(12.0))
          .child(self.docs_switch(cx))
          .when(self.host_screen.layout.is_some(), |row| {
            let hint = format!("Puts the panels of {name} back in the order and the sizes Mako starts with");
            row.child(
              button("reset-host-layout", "Reset layout", &palette)
                .border_dashed()
                .px(px(12.0))
                .text_size(palette.text_size(18.0))
                .hover(move |style| style.bg(palette.wash).border_color(palette.accent))
                .active(move |style| style.bg(palette.accent).text_color(palette.on_accent))
                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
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
                .track_focus(&self.host_screen.reset_focus),
            )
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
      .gap(px(24.0))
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
    match key {
      "1" | "2" | "3" | "4" | "5" | "6" => {
        let index = usize::from(key.as_bytes()[0] - b'1');
        self.toggle_panel(Panel::ALL[index], window, cx);
      }
      "b" => self.step_interface(-1),
      "f" | "/" => {
        if !self.host_screen.panels.contains(&Panel::Tasks) {
          self.toggle_panel(Panel::Tasks, window, cx);
        }
        self.host_screen.open(Panel::Tasks);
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
    panel(palette)
      .id("absence")
      .aria_label(format!("{title}. {body}"))
      .gap(px(12.0))
      .items_center()
      .px(px(24.0))
      .py(px(48.0))
      .text_center()
      .child(heading(title.to_owned(), 15.0, palette))
      .child(
        div()
          .max_w(self.palette.text_width(560.0))
          .text_color(palette.muted)
          .child(body),
      )
      .children(reason.map(|reason| {
        div()
          .max_w(self.palette.text_width(720.0))
          .text_color(palette.warn)
          .child(reason)
      }))
      .child(
        button("read-docs", "Read its docs", palette)
          .mt(px(8.0))
          .on_click(cx.listener(|this, _, window, cx| this.show_docs(true, window, cx)))
          .child("Read its docs")
          .test_support(),
      )
      .test_support()
  }

  fn app_row(&self, app: &Application) -> TaskRow {
    let palette = &self.palette;
    let (state, color) = match app.state() {
      _ if app.action_required() => ("action required", palette.warn),
      AppState::Crashed => ("crashed", palette.warn),
      AppState::Deploying => ("deploying", palette.accent_ink),
      AppState::Running => ("running", palette.good),
      AppState::Stopped => ("stopped", palette.muted),
      AppState::Stopping => ("stopping", palette.muted),
      AppState::Suspended => ("suspended", palette.muted),
    };
    TaskRow {
      color: Some(color),
      cpu: app.cpu(),
      flags: Some(app.clone()),
      last: match app.update() {
        Some(update) => format!("{} → {update}", app.version()),
        None => app.version().clone(),
      },
      memory: app.memory(),
      name: app.name().clone(),
      second: state.into(),
    }
  }

  fn cpu_panel(&self, host: &HostState, snapshot: &Snapshot, width: f32, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let columns = ((width - 24.0) / (170.0 * self.width_scale())).floor().clamp(1.0, 8.0) as u16;
    let load = match snapshot.load() {
      Some([one, five, fifteen]) => parts(
        [
          ("Load average ".into(), 0),
          (format!("1m {one:.2}"), 8),
          ("· ".into(), 0),
          (format!("5m {five:.2}"), 8),
          ("· ".into(), 0),
          (format!("15m {fifteen:.2}"), 9),
        ],
        palette.muted,
      ),
      None => div().text_color(palette.muted).child("Load average  n/a"),
    };
    let name = host.host().name().clone();
    let cores = snapshot.cores();
    let graph = self
      .host_screen
      .cpu_graphs
      .get(&name)
      .copied()
      .filter(|graph| !matches!(graph, CpuGraph::Core(core) if *core >= cores.len()))
      .unwrap_or_default();
    let set_graph = {
      let name = name.clone();
      move |this: &mut Self, graph: CpuGraph| {
        this.host_screen.cpu_graphs.insert(name.clone(), graph);
      }
    };
    let chart = match graph {
      CpuGraph::Total => self.usage_chart(host, Panel::Cpu, Metric::Cpu, cx),
      graph => {
        let values = host.samples().iter().map(|sample| (sample.at(), graph.value(sample)));
        self.live_chart(Some(Panel::Cpu), vec![self.usage(host, "CPU", values)], cx)
      }
    };
    let muted = |text: String| div().text_color(palette.muted).child(text);
    let caption = match graph {
      CpuGraph::Busiest => {
        let (_, core, percent) = self
          .host_screen
          .busiest
          .get()
          .filter(|(at, _, _)| self.captured_at - at < 1000)
          .unwrap_or_else(|| {
            let busiest = cores.iter().enumerate().max_by(|left, right| left.1.total_cmp(right.1));
            let (core, percent) = busiest.map_or((0, 0.0), |(core, percent)| (core, *percent));
            let value = (self.captured_at, core, percent);
            self.host_screen.busiest.set(Some(value));
            value
          });
        parts(
          [
            ("Graph shows the busiest core.".into(), 0),
            ("Right now that is".into(), 0),
            (format!("c{core} at {percent:.0}%"), 12),
          ],
          palette.muted,
        )
      }
      CpuGraph::Core(core) => muted(format!(
        "Graph shows core c{core}. Click it again to go back to the total"
      )),
      CpuGraph::Total => muted("Graph shows the total. Click a core to graph it".into()),
    };
    let core = |core: usize, percent: f64| {
      let is_shown = graph == CpuGraph::Core(core);
      let next = if is_shown {
        CpuGraph::Total
      } else {
        CpuGraph::Core(core)
      };
      let (ring, wash) = (palette.strong, palette.wash);
      div()
        .id(("core", core))
        .aria_label(format!("Graph core {core}"))
        .aria_toggled(toggled(is_shown))
        .border_2()
        .border_color(if is_shown { palette.accent } else { palette.panel })
        .cursor_pointer()
        .flex()
        .focus_visible(move |style| style.border_color(ring))
        .gap(px(8.0))
        .hover(move |style| style.bg(wash))
        .items_center()
        .min_h(px(32.0 * self.text_scale.max(1.0)))
        .on_click({
          let set_graph = set_graph.clone();
          cx.listener(move |this, _, _, cx| {
            set_graph(this, next);
            cx.notify();
          })
        })
        .px(px(4.0))
        .role(Role::Button)
        .tab_index(0)
        .when(is_shown, |core| core.bg(wash))
        .child(
          div()
            .min_w(self.palette.text_width(30.0))
            .text_color(palette.muted)
            .child(format!("c{core}")),
        )
        .child(bar(percent, palette))
        .child(
          div()
            .min_w(self.palette.text_width(44.0))
            .text_right()
            .child(format::percent(percent)),
        )
        .test_support()
    };
    self
      .panel_box(Panel::Cpu, snapshot, cx)
      .child(
        panel_header(palette)
          .children(self.panel_heading(Panel::Cpu, snapshot, cx))
          .children(host.host().cpu_name().clone().map(|name| {
            div()
              .max_w_full()
              .whitespace_normal()
              .text_color(palette.muted)
              .child(name)
          }))
          .when(!cores.is_empty(), |header| {
            let choices = [("Total", CpuGraph::Total), ("Busiest core", CpuGraph::Busiest)];
            header.child(self.switch("CPU graph", graph, &choices, set_graph.clone(), cx))
          })
          .child(
            div().ml_auto().text_color(palette.muted).children(
              snapshot
                .cpu_temperature()
                .map(|celsius| format::temperature(celsius, self.settings.temperature()))
                // Room for one more digit, so that a hot CPU does not break the line.
                .map(|text| div().min_w(palette.text_width(56.0)).text_right().child(text)),
            ),
          )
          .child(self.reading(format::percent(snapshot.cpu()))),
      )
      .child(
        div()
          .flex()
          .flex_auto()
          .flex_col()
          .gap(px(16.0))
          .px(px(20.0))
          .py(px(16.0))
          .child(chart.test_support())
          .child(if cores.is_empty() {
            muted("This host does not report each core over SSH.".into())
          } else {
            caption
          })
          .when(!cores.is_empty(), |body| {
            let cores = cores.iter().enumerate().map(|(index, percent)| core(index, *percent));
            body.child(
              div()
                .gap_x(px(12.0))
                .gap_y(px(2.0))
                .grid()
                .grid_cols(columns)
                .children(cores),
            )
          })
          .child(load),
      )
  }

  /// Everything known about one app.
  fn details(&self, name: &str, app: &Application, total: u64, is_container: bool, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let row = self.app_row(app);
    let mut facts = vec![
      ("State", row.second),
      (if is_container { "Description" } else { "Version" }, row.last),
      ("CPU", self.task_cpu(app.cpu(), name)),
      (
        "Memory",
        format!("{} ({:.1}%)", self.size(app.memory()), share(app.memory(), total)),
      ),
    ];
    if let Some(disk) = app.disk() {
      facts.push((
        "Disk",
        match disk {
          DiskUse::Rate(read, write) => format!("read {} · write {}", format::rate(read), format::rate(write)),
          DiskUse::Total(read, written) => {
            let units = self.settings.units();
            format!(
              "read {} · written {}",
              format::size(read, units),
              format::size(written, units)
            )
          }
        },
      ));
    }
    if let Some((down, up)) = app.network() {
      facts.push(("Network", format!("↓ {} · ↑ {}", self.traffic(down), self.traffic(up))));
    }
    div()
      .bg(palette.wash)
      .border_b_2()
      .border_color(palette.grid)
      .flex()
      .flex_wrap()
      .gap_x(px(28.0))
      .gap_y(px(8.0))
      .items_center()
      .px(px(20.0))
      .py(px(12.0))
      .child(
        div()
          .text_color(palette.strong)
          .text_size(palette.text_size(24.0))
          .child(app.name().clone()),
      )
      .children(
        facts
          .into_iter()
          .filter(|(_, value)| !value.is_empty())
          .map(|(label, value)| {
            div()
              .flex()
              .gap(px(8.0))
              .child(div().text_color(palette.muted).child(label))
              .child(arrows(&value, palette.strong))
          }),
      )
      .child(
        button("close-details", "Close the details", palette)
          .ml_auto()
          .on_click({
            let name = name.to_owned();
            cx.listener(move |this, _, _, cx| {
              this.host_screen.details.remove(&name);
              cx.notify();
            })
          })
          .text_size(palette.text_size(18.0))
          .child("Close")
          .test_support(),
      )
  }

  fn gpu_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let busiest = snapshot.busiest_gpu();
    let header = panel_header(palette)
      .children(self.panel_heading(Panel::Gpu, snapshot, cx))
      .child(
        div()
          .ml_auto()
          .min_w(crate::widget::scaled(56.0))
          .text_right()
          .text_color(palette.muted)
          .children(
            busiest
              .and_then(|gpu| gpu.temperature())
              .map(|celsius| format::temperature(celsius, self.settings.temperature())),
          ),
      )
      .when(!snapshot.gpus_pending(), |header| {
        header.child(self.reading(busiest.map_or_else(|| "n/a".into(), |gpu| format::percent(gpu.usage()))))
      });
    if busiest.is_none() {
      let text = if snapshot.gpus_pending() {
        "Waiting for its first reading."
      } else {
        "This host reports no GPU."
      };
      let rest = div().flex_1().relative().child(self.host_screen.give(Panel::Gpu, 0.0));
      let body = self.panel_box(Panel::Gpu, snapshot, cx).child(header).child(
        div()
          .id("gpu-empty")
          .aria_label(text)
          .px(px(20.0))
          .py(px(32.0))
          .text_color(palette.muted)
          .child(text)
          .test_support(),
      );
      return body.child(rest);
    }
    let cards = snapshot.gpus().iter().map(|gpu| {
      let mut meters = Vec::new();
      if snapshot.gpus().len() > 1 {
        meters.push(meter("Usage", gpu.usage(), format::percent(gpu.usage()), palette));
      }
      if let (Some(used), Some(total)) = (gpu.memory_used(), gpu.memory_total()) {
        let text = format!("{} / {}", self.size(used), self.size(total));
        meters.push(meter("VRAM", share(used, total), text, palette));
      }
      if let Some(fan) = gpu.fan() {
        meters.push(meter("Fan", fan, format::percent(fan), palette));
      }
      if let Some(power) = gpu.power() {
        let (percent, text) = match gpu.power_limit().filter(|limit| *limit > 0.0) {
          Some(limit) => (power / limit * 100.0, format!("{power:.0} / {limit:.0} W")),
          None => (0.0, format!("{power:.0} W")),
        };
        meters.push(meter("Power", percent, text, palette));
      }
      div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(gpu.name().to_owned())
        .children(meters)
    });
    self.panel_box(Panel::Gpu, snapshot, cx).child(header).child(
      div()
        .flex()
        .flex_auto()
        .flex_col()
        .gap(px(16.0))
        .px(px(20.0))
        .py(px(16.0))
        .child(self.usage_chart(host, Panel::Gpu, Metric::Gpu, cx).test_support())
        .children(cards),
    )
  }

  /// The interface a host view shows: the one the user chose, or the first.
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

  fn interface<'a>(&self, host: &HostState, interfaces: &'a [Interface]) -> Option<&'a Interface> {
    let chosen = self.host_screen.interfaces.get(host.host().name());
    let chosen = chosen.or(host.host().interface().as_ref());
    interfaces
      .iter()
      .find(|interface| Some(interface.name()) == chosen)
      .or(interfaces.first())
  }

  fn latency(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let latency = if host.host().source() == SourceType::Local {
      Latency::Local
    } else {
      snapshot.latency()
    };
    let reason = format::latency_reason(latency);
    let value = match latency {
      Latency::Milliseconds(ms) => format::milliseconds(ms),
      _ => "n/a".into(),
    };
    let label = format!(
      "Latency to this host, {value}{}",
      reason.map_or_else(String::new, |why| format!(", {why}"))
    );
    let values: Vec<_> = host
      .live()
      .iter()
      .filter(|reading| reading.at() >= self.captured_at - LIVE_WINDOW_MS)
      .map(|reading| (reading.at(), reading.latency()))
      .collect();
    let highest = values.iter().filter_map(|(_, value)| *value).reduce(f64::max);
    div()
      .border_t_2()
      .border_color(palette.grid)
      .pt(px(14.0))
      .mx(px(20.0))
      .mb(px(16.0))
      .flex()
      .flex_col()
      .gap(px(10.0))
      .child(
        div()
          .id("host-latency")
          .role(Role::Group)
          .aria_label(label)
          .flex()
          .flex_wrap()
          .items_baseline()
          .gap_x(px(14.0))
          .gap_y(px(2.0))
          .child(div().text_color(palette.muted).child("Latency to this host"))
          .child(
            div()
              .text_color(palette.strong)
              .text_size(palette.text_size(26.0))
              .child(value),
          )
          .children(reason)
          .test_support(),
      )
      .when_some(highest, |body, highest| {
        let top = format::latency_ceiling(highest);
        let series = Series {
          color: palette.gem(host.host().color()),
          dashed: false,
          name: "Latency",
          text: Box::new(format::milliseconds),
          top,
          values,
        };
        let scale = format!(
          "Top of graph: {} ms. The interface above does not change it.",
          format::count(top as usize)
        );
        body
          .child(self.live_chart(None, vec![series], cx).test_support())
          .child(
            div()
              .id("latency-scale")
              .aria_label(scale.clone())
              .text_color(palette.muted)
              .child(scale)
              .test_support(),
          )
      })
  }

  /// The graph of a panel over the last two minutes, with the values at the pointer while that is over it.
  fn live_chart(&self, panel: Option<Panel>, lines: Vec<Series>, cx: &Context<Self>) -> Stateful<Div> {
    let palette = &self.palette;
    // Latency shares the Network panel but has its own pointer and cached values.
    let index = panel.map_or(Panel::ALL.len(), |panel| panel as usize);
    let latency = panel.is_none();
    let area = self.host_screen.areas[index].clone();
    let drawn = area.get();
    let frame = Frame {
      grid: palette.grid,
      height: if latency { 80.0 } else { CHART_HEIGHT },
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
        line.mark(self.captured_at - back, span, drawn).or_else(|| {
          latency.then(|| Mark {
            color: line.color,
            name: line.name.into(),
            spot: None,
            text: "n/a".into(),
            value: 0.0,
          })
        })
      });
      let time = Some(format::ago(back));
      tip(
        pointer,
        time,
        self.host_screen.tips[index].at(pointer, self.captured_at, || marks.collect()),
        frame.fitted(drawn.size.height),
        drawn,
        self,
      )
    });
    div()
      .id(SharedString::from(panel.map_or_else(
        || "chart-Latency".to_owned(),
        |panel| format!("chart-{panel:?}"),
      )))
      .cursor_crosshair()
      .when(latency, |graph| {
        graph
          .flex_none()
          .h(px(frame.height))
          .role(Role::Image)
          .aria_label("Latency over the last two minutes, graph")
      })
      .when_some(panel, |graph, panel| {
        let least = if self.is_sized(panel) {
          LEAST_CHART
        } else {
          CHART_HEIGHT
        };
        graph
          .flex_auto()
          .min_h(px(least))
          .child(self.host_screen.give(panel, LEAST_CHART))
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
      .relative()
      .child(chart(drawn_lines, frame, area))
      .children(values)
  }

  fn memory_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let memory = snapshot.memory();
    let total = memory.total();
    let used = share(memory.used(), total);
    let cache = match memory.cache() {
      CacheType::Arc => "ZFS ARC",
      CacheType::Page => "Cached",
    };
    let part = |name: &'static str, bytes: u64| meter(name, share(bytes, total), self.size(bytes), palette);
    let used_text = format!("{} / {}", self.size(memory.used()), self.size(total));
    let swap = (memory.swap_total() > 0).then(|| {
      let text = format!("{} / {}", self.size(memory.swap_used()), self.size(memory.swap_total()));
      meter("Swap", share(memory.swap_used(), memory.swap_total()), text, palette)
    });
    self
      .panel_box(Panel::Memory, snapshot, cx)
      .child(
        panel_header(palette)
          .children(self.panel_heading(Panel::Memory, snapshot, cx))
          .child(self.reading(format::percent(used)).ml_auto()),
      )
      .child(
        div()
          .flex()
          .flex_auto()
          .flex_col()
          .gap(px(16.0))
          .px(px(20.0))
          .py(px(16.0))
          .child(self.usage_chart(host, Panel::Memory, Metric::Memory, cx).test_support())
          .child(
            div()
              .flex()
              .flex_col()
              .gap(px(6.0))
              .child(meter("Used", used, used_text, palette))
              .child(part(cache, memory.cached()))
              .children(memory.arc_free().map(|free| part("ARC free", free)))
              .child(part("Free", memory.free()))
              .children(swap),
          ),
      )
  }

  fn network_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let interfaces = snapshot.interfaces();
    let has_title = self.settings.graph_titles();
    let heading = self.panel_heading(Panel::Network, snapshot, cx);
    let Some(interface) = self.interface(host, interfaces) else {
      return self
        .panel_box(Panel::Network, snapshot, cx)
        .map(|body| {
          let text = div()
            .text_color(palette.muted)
            .child("This host reports no network traffic.");
          let words = div().px(px(20.0)).py(px(32.0));
          match heading {
            Some(title) if has_title => body
              .child(panel_header(palette).py(px(8.0)).child(title))
              .child(words.child(text)),
            title => body.child(
              words
                .flex()
                .gap(px(32.0))
                .items_center()
                .children(title)
                .child(text.min_w(px(0.0))),
            ),
          }
        })
        .when(host.is_up(), |body| body.child(self.latency(host, snapshot, cx)));
    };
    let step = |id: &'static str, label: &'static str, arrow: &'static str, by: isize| {
      button(id, label, palette)
        .on_click(cx.listener(move |this, _, _, cx| {
          this.step_interface(by);
          cx.notify();
        }))
        .w(crate::widget::scaled(44.0))
        .min_w(px(44.0))
        .child(arrows(arrow, palette.text))
        .test_support()
    };
    let rates = |pick: fn(&Interface) -> f64| {
      host.samples().iter().map(move |sample| {
        let mut interfaces = sample.interfaces().iter();
        let interface = interfaces.find(|other| other.name() == interface.name());
        (sample.at(), interface.map(pick))
      })
    };
    let units = self.settings.network_units();
    let fitting = |pick: fn(&Interface) -> f64| {
      let highest = rates(pick).filter_map(|(_, rate)| rate).fold(0.0, f64::max);
      format::traffic_ceiling(highest, 1e5, units)
    };
    let down_top = self
      .host_screen
      .download
      .fit(self.captured_at, fitting(Interface::download));
    let up_top = self
      .host_screen
      .upload
      .fit(self.captured_at, fitting(Interface::upload));
    let (down_top, up_top, scale) = match self.settings.network_scale() {
      NetworkScale::Auto => (down_top, up_top, "auto, each direction"),
      NetworkScale::Fixed => {
        let top = f64::from(self.settings.network_maximum()) * MEGABIT;
        (top, top, "fixed")
      }
      NetworkScale::Shared => (down_top.max(up_top), down_top.max(up_top), "auto, shared"),
    };
    let words = ("Solid is down, dashed is up.".to_owned(), 0);
    let (label, scale) = (("Top of graph:".to_owned(), 0), (format!("({scale})"), 0));
    let scale = if self.settings.network_scale() == NetworkScale::Auto {
      let down = (format!("↓ {}", self.traffic(down_top)), 14);
      let up = (format!("↑ {}", self.traffic(up_top)), 14);
      parts([words, label, down, up, scale], palette.muted)
    } else {
      let top = (self.traffic(down_top), 12);
      parts([words, label, top, scale], palette.muted)
    };
    let line = |name, color, top, pick: fn(&Interface) -> f64| Series {
      color,
      dashed: false,
      name,
      text: Box::new(move |rate| format::traffic(rate, units)),
      top,
      values: rates(pick).collect(),
    };
    let color = palette.gem(host.host().color());
    let lines = vec![
      line("Down", color, down_top, Interface::download),
      line("Up", palette.muted, up_top, Interface::upload).dashed(),
    ];
    let name = host.host().name().clone();
    let (mut down, mut up) = host.totals().get(interface.name()).copied().unwrap_or_default();
    let baseline = self.host_screen.baselines.get(&name);
    let since = baseline.map_or_else(
      || "This session".to_owned(),
      |baseline| {
        let before = baseline.totals.get(interface.name()).copied().unwrap_or_default();
        // The totals of an edited host start at zero again, below what they were at the reset.
        if down >= before.0 && up >= before.1 {
          (down, up) = (down - before.0, up - before.1);
        }
        format!("Since {}", format::clock(baseline.at, self.settings.clock()))
      },
    );
    let units = self.settings.units();
    let down = (format!("↓ {}", format::size(down, units)), 12);
    let up = (format!("↑ {}", format::size(up, units)), 12);
    let totals = parts([(since, 0), down, up], palette.text);
    let rate = |label: &'static str, bytes: f64| {
      div()
        .flex()
        .gap(px(8.0))
        .items_baseline()
        .child(arrows(label, palette.muted))
        .child(
          div()
            .text_color(palette.strong)
            .text_size(palette.text_size(26.0))
            .min_w(palette.text_width(94.0))
            .text_right()
            .child(self.traffic(bytes)),
        )
    };
    let choice = div()
      .flex()
      .gap(px(8.0))
      .items_center()
      .ml_auto()
      .max_w_full()
      .child(step("previous-interface", "Previous interface", "◀", -1))
      .child(
        div()
          .min_w(px(0.0))
          .whitespace_normal()
          .text_center()
          .text_color(palette.strong)
          .child(interface.name().clone()),
      )
      .child(step("next-interface", "Next interface", "▶", 1));
    let (header, beside) = if has_title {
      (Some((heading, choice)), None)
    } else {
      (None, Some((heading, choice)))
    };
    let (title, choice) = beside.map_or((None, None), |(title, choice)| (title, Some(choice)));
    self
      .panel_box(Panel::Network, snapshot, cx)
      .children(header.map(|(title, choice)| panel_header(palette).py(px(8.0)).children(title).child(choice)))
      .child(
        div()
          .flex()
          .flex_auto()
          .flex_col()
          .gap(px(16.0))
          .px(px(20.0))
          .py(px(16.0))
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap_x(px(32.0))
              .gap_y(px(8.0))
              .when(!has_title, |line| line.items_center())
              .children(title)
              .child(rate("↓ down", interface.download()))
              .child(rate("↑ up", interface.upload()))
              .children(choice),
          )
          .child(self.live_chart(Some(Panel::Network), lines, cx).test_support())
          .child(scale)
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap_x(px(16.0))
              .gap_y(px(8.0))
              .items_center()
              .child(totals)
              .child(
                button("reset-totals", "Reset totals", palette)
                  .ml_auto()
                  .on_click(cx.listener(move |this, _, _, cx| {
                    let host = this.hosts.iter().find(|host| *host.host().name() == name);
                    let baseline = host.map(|host| Baseline {
                      at: mako_model::now(),
                      totals: host.totals().clone(),
                    });
                    if let Some(baseline) = baseline {
                      this.host_screen.baselines.insert(name.clone(), baseline);
                    }
                    cx.notify();
                  }))
                  .text_size(palette.text_size(18.0))
                  .child("Reset totals")
                  .test_support(),
              ),
          ),
      )
      .when(host.is_up(), |body| body.child(self.latency(host, snapshot, cx)))
  }

  fn panel_box(&self, open: Panel, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = self.palette;
    let tabs = self.host_screen.tabs(open);
    panel(&palette).when(tabs.len() > 1, |body| {
      body.child(
        div()
          .id(("panel-tabs", open as usize))
          .relative()
          .child(self.host_screen.drag.measure(open, true))
          .role(Role::TabList)
          .aria_label("Panels in this box")
          .flex()
          .flex_wrap()
          .border_b_2()
          .border_color(palette.grid)
          .children(tabs.into_iter().map(|tab| {
            let selected = tab == open;
            let label = panel_name(tab, Some(snapshot));
            let ink = if selected { palette.accent_ink } else { palette.muted };
            strong(div())
              .id(SharedString::from(format!("tab-{tab:?}")))
              .role(Role::Tab)
              .aria_label(label)
              .aria_selected(selected)
              .track_focus(&self.host_screen.tab_focus[tab as usize])
              .flex()
              .flex_1()
              .items_center()
              .justify_center()
              .gap(px(10.0))
              .min_w(palette.text_width(120.0))
              .min_h(px((48.0 * self.text_scale).max(48.0)))
              .border_r_2()
              .border_color(palette.line)
              .text_size(palette.text_size(20.0))
              .text_color(ink)
              .when(selected, |tab| tab.bg(palette.wash))
              .hover(move |style| style.bg(palette.wash).text_color(palette.text))
              .relative()
              .focus_visible(move |style| style.border(px(3.0)).border_color(palette.accent))
              .when(selected, |tab| {
                tab.child(
                  div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(3.0))
                    .bg(palette.accent),
                )
              })
              .on_click(cx.listener(move |this, _, window, cx| {
                this.host_screen.open(tab);
                if this.host_screen.is_typing(window, cx) && tab != Panel::Tasks {
                  this.focus_page(window, cx);
                }
                cx.notify();
              }))
              .map(|element| self.panel_handle(element, tab, label, cx))
              .child(icon(panel_icon(tab), LARGE, ink))
              .child(label)
              .when(
                self.host_screen.drag.panel.is_some_and(|moving| moving != tab),
                |element| element.children(self.tab_places(tab, cx)),
              )
              .test_support()
          })),
      )
    })
  }

  fn panel_heading(&self, panel: Panel, snapshot: &Snapshot, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
    (self.host_screen.tabs(panel).len() < 2).then(|| {
      let label = panel_name(panel, Some(snapshot));
      let has_title = self.settings.graph_titles();
      let title = if has_title {
        panel_title(Some(panel_icon(panel)), label, &self.palette)
      } else {
        // The icon alone is easy to press, and takes the room of a line of text.
        div()
          .flex()
          .flex_none()
          .items_center()
          .justify_center()
          .mx(px(-11.0))
          .my(px(-8.0))
          .size(crate::widget::scaled(44.0))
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
      let wash = self.palette.wash;
      self
        .panel_handle(title, panel, label, cx)
        .hover(move |style| style.bg(wash))
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
        .test_support()
    })
  }

  fn panel_toggles(&self, snapshot: Option<&Snapshot>, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let names = Panel::ALL.map(|panel| panel_name(panel, snapshot));
    div()
      .flex()
      .flex_wrap()
      .gap(px(4.0))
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
            button(("panel", index), format!("{label}, {state}"), palette)
              .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
              .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_panel(panel, window, cx);
                cx.notify();
              }))
              .px(px(8.0))
              .text_size(palette.text_size(18.0))
              .map(|toggle| {
                if behind {
                  toggle.border_dashed().border_color(palette.accent)
                } else if is_open {
                  toggle.bg(palette.wash).text_color(palette.accent_ink)
                } else {
                  toggle.line_through().text_color(palette.muted)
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
      return div()
        .border_2()
        .border_dashed()
        .border_color(self.palette.line)
        .text_color(self.palette.muted)
        .text_center()
        .px(px(20.0))
        .py(px(32.0))
        .child("All six panels are hidden. Press 1 to 6 to bring one back.");
    }
    let layout = self.sizing.apply(self.host_layout());
    let mut rows = div().flex().flex_col().gap(px(24.0));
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
          .gap(px(24.0))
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
            .child(screen.drag.measure(open, false))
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

  fn reading(&self, text: String) -> Div {
    div()
      .min_w(self.palette.text_width(56.0))
      .text_color(self.palette.strong)
      .text_right()
      .text_size(self.palette.text_size(26.0))
      .child(text)
  }

  fn size(&self, bytes: u64) -> String {
    format::size(bytes as f64, self.settings.units())
  }

  fn step_interface(&mut self, by: isize) {
    self.host_screen.download = Scale::default();
    self.host_screen.upload = Scale::default();
    let Screen::Host(name) = &self.screen else {
      return;
    };
    let Some(host) = self.hosts.iter().find(|host| host.host().name() == name) else {
      return;
    };
    let Some(interfaces) = host.snapshot().as_ref().map(Snapshot::interfaces) else {
      return;
    };
    let Some(shown) = self.interface(host, interfaces) else {
      return;
    };
    let at = interfaces.iter().position(|interface| interface.name() == shown.name());
    let next = (at.unwrap_or_default() as isize + by).rem_euclid(interfaces.len() as isize);
    let next = interfaces[next as usize].name().clone();
    if let Err(error) = self.monitor.set_interface(name, next.clone()) {
      log::warn!("cannot remember the interface of {name}: {error}");
    }
    self.host_screen.interfaces.insert(name.clone(), next);
  }

  fn storage_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let has_title = self.settings.graph_titles();
    let heading = self.panel_heading(Panel::Storage, snapshot, cx);
    let (header, mut title) = if has_title { (heading, None) } else { (None, heading) };
    let rates = snapshot.disk_read().zip(snapshot.disk_write()).map(|(read, write)| {
      let highest = host
        .samples()
        .iter()
        .flat_map(|sample| [sample.disk_read(), sample.disk_write()])
        .flatten()
        .fold(0.0, f64::max);
      let (top, scale) = match self.settings.disk_scale() {
        DiskScale::Auto => (
          self
            .host_screen
            .disk
            .fit(self.captured_at, format::ceiling(highest, 1e6)),
          "auto",
        ),
        DiskScale::Fixed => (DISK_TOP, "fixed"),
      };
      let line = |name, color, pick: fn(&Sample) -> Option<f64>| Series {
        color,
        dashed: false,
        name,
        text: Box::new(format::rate),
        top,
        values: host
          .samples()
          .iter()
          .map(|sample| (sample.at(), pick(sample)))
          .collect(),
      };
      let lines = vec![
        line("Read", palette.gem(host.host().color()), Sample::disk_read),
        line("Write", palette.muted, Sample::disk_write).dashed(),
      ];
      let rate = |label: &'static str, bytes: f64| {
        div()
          .flex()
          .gap(px(8.0))
          .items_baseline()
          .child(div().text_color(palette.muted).child(label))
          .child(
            div()
              .text_color(palette.strong)
              .text_size(palette.text_size(26.0))
              .min_w(palette.text_width(94.0))
              .text_right()
              .child(format::rate(bytes)),
          )
      };
      div()
        .flex()
        .flex_auto()
        .flex_col()
        .gap(px(16.0))
        .child(
          div()
            .flex()
            .flex_wrap()
            .gap_x(px(32.0))
            .gap_y(px(8.0))
            .when(!has_title, |line| line.items_center())
            .children(title.take())
            .child(rate("read", read))
            .child(rate("write", write)),
        )
        .child(self.live_chart(Some(Panel::Storage), lines, cx).test_support())
        .child(parts(
          [
            ("Solid is read, dashed is write.".into(), 0),
            ("Top of graph:".into(), 0),
            (format::rate(top), 12),
            (format!("({scale})"), 0),
          ],
          palette.muted,
        ))
    });
    let rest = rates.is_none().then(|| {
      div()
        .flex_1()
        .relative()
        .child(self.host_screen.give(Panel::Storage, 0.0))
    });
    let volumes = snapshot.volumes().iter().map(|volume| {
      let percent = volume.percent();
      let text = format!("{percent:.0}% of {}", self.size(volume.total()));
      meter(volume.name().clone(), percent, text, palette)
    });
    self
      .panel_box(Panel::Storage, snapshot, cx)
      .children(header.map(|title| panel_header(palette).child(title)))
      .child(
        div()
          .flex()
          .when(rest.is_none(), |body| body.flex_auto())
          .flex_col()
          .gap(px(16.0))
          .px(px(20.0))
          .py(px(16.0))
          .children(title.map(|title| div().flex().child(title)))
          .children(rates)
          .child(div().flex().flex_col().gap(px(6.0)).children(volumes)),
      )
      .children(rest)
  }

  /// A few joined buttons, of which one is on.
  fn switch<T: Copy + PartialEq + 'static>(
    &self,
    label: &'static str,
    now: T,
    choices: &[(&'static str, T)],
    set: impl Fn(&mut Self, T) + Clone + 'static,
    cx: &Context<Self>,
  ) -> Div {
    let palette = &self.palette;
    div()
      .border_2()
      .border_color(palette.line)
      .flex()
      .max_w_full()
      .flex_wrap()
      .children(choices.iter().enumerate().map(|(index, (name, value))| {
        let (set, value) = (set.clone(), *value);
        let id = SharedString::from(format!("{label}: {name}"));
        segment(id, *name, value == now, index + 1 == choices.len(), palette)
          .on_click(cx.listener(move |this, _, _, cx| {
            set(this, value);
            cx.notify();
          }))
          .px(px(12.0))
          .text_size(palette.text_size(18.0))
          .test_support()
      }))
  }

  /// A task's CPU in the unit the user chose. Hosts report it as a share of the whole host.
  fn task_cpu(&self, percent: f64, host: &str) -> String {
    format!("{:.1}%", percent * self.task_cpu_factor(host))
  }

  fn task_cpu_factor(&self, host: &str) -> f64 {
    let host = self.hosts.iter().find(|state| state.host().name() == host);
    let cores = host.and_then(|host| host.snapshot().as_ref()).map(Snapshot::core_count);
    match cores {
      Some(cores) if self.host_screen.cpu_of_core => cores.max(1) as f64,
      _ => 1.0,
    }
  }

  fn task_panel(
    &self,
    host: &HostState,
    snapshot: &Snapshot,
    beside: bool,
    window: &Window,
    cx: &Context<Self>,
  ) -> Div {
    let palette = &self.palette;
    let screen = &self.host_screen;
    let name = host.host().name();
    let tasks = snapshot.tasks();
    let total = snapshot.memory().total();
    let containers = snapshot.containers().as_ref();
    let (containers_shown, apps) = screen.apps(name, snapshot);
    let details = screen
      .details
      .get(name)
      .and_then(|chosen| apps.iter().find(|app| app.name() == chosen));
    let filter = screen.filter.read(cx).value().to_lowercase();
    let (title, second, last, mut rows) = match tasks {
      _ if containers_shown => (
        "Containers",
        "State",
        "Description",
        apps.iter().map(|app| self.app_row(app)).collect::<Vec<_>>(),
      ),
      Tasks::Apps(apps) => (
        "Apps",
        "State",
        "Version",
        apps.iter().map(|app| self.app_row(app)).collect::<Vec<_>>(),
      ),
      Tasks::Processes(processes) => ("Processes", "PID", "User", processes.iter().map(process_row).collect()),
    };
    let (updates, actions) = if containers_shown {
      (0, 0)
    } else {
      snapshot.app_counts()
    };
    rows.retain(|row| filter.is_empty() || row.name.to_lowercase().contains(&filter));
    let held = screen.over_rows || screen.app_focus.values().any(|focus| focus.is_focused(window));
    let key = TaskOrder {
      descending: screen.descending,
      filter: filter.clone(),
      sort: screen.sort,
      title,
    };
    Order::sort(
      &screen.order,
      self,
      held,
      key,
      &mut rows,
      |task| if task.flags.is_some() { &task.name } else { &task.second },
      |rows| {
        rows.sort_by(|left, right| {
          let order = match screen.sort {
            TaskSort::Cpu => left.cpu.total_cmp(&right.cpu),
            TaskSort::Memory => left.memory.cmp(&right.memory),
          };
          let order = if screen.descending { order.reverse() } else { order };
          order.then_with(|| left.name.cmp(&right.name))
        })
      },
    );
    let limit = match tasks {
      Tasks::Apps(_) => rows.len(),
      Tasks::Processes(_) => TASK_ROWS,
    };
    rows.truncate(limit);
    let capped = matches!(tasks, Tasks::Processes(_)) && rows.len() == limit;
    let shown = rows.len().to_string();
    let flag = |id: &'static str, symbol, text: String, color| {
      div()
        .id(id)
        .aria_label(text.clone())
        .flex()
        .gap(px(8.0))
        .items_center()
        .text_color(color)
        .child(icon(symbol, LARGE, color))
        .child(text)
        .test_support()
    };
    let sorter = |label: &'static str, sort: TaskSort| {
      let arrow = (screen.sort == sort).then_some(if screen.descending { "▼" } else { "▲" });
      let strong = palette.strong;
      div()
        .id(label)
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
          this.host_screen.sort_by(sort);
          cx.notify();
        }))
        .role(Role::Button)
        .tab_index(0)
        .child(label)
        .children(arrow.map(|arrow| arrows(arrow, palette.accent_ink)))
        .test_support()
    };
    let factor = self.task_cpu_factor(name);
    let head = row(palette)
      .border_t_0()
      .text_color(palette.muted)
      .child(cell(0.28, 20.0, 12.0).child("Name"))
      .child(cell(0.18, 12.0, 12.0).child(second))
      .child(cell(0.2, 12.0, 12.0).flex().child(sorter("CPU", TaskSort::Cpu)))
      .child(
        cell(0.16, 12.0, 12.0)
          .flex()
          .justify_end()
          .child(sorter("Memory", TaskSort::Memory)),
      )
      .child(cell(0.18, 12.0, 20.0).text_right().child(last));
    let is_empty = rows.is_empty();
    let focused = rows.iter().position(|row| {
      screen
        .app_focus
        .get(&row.name)
        .is_some_and(|focus| focus.is_focused(window))
    });
    if screen.task_focus.replace(focused) != focused
      && beside
      && let Some(index) = focused
    {
      screen.task_scroll.scroll_to_item(index);
    }
    let list = div()
      .id("task-rows")
      .on_hover(cx.listener(|this, over: &bool, _, cx| {
        this.host_screen.over_rows = *over;
        cx.notify();
      }))
      .children(rows.into_iter().map(|task| {
        let selected = details.filter(|app| beside && app.name() == &task.name);
        let row = self.task_row(task, name, (factor, total), cx);
        match selected {
          Some(app) => div()
            .child(row)
            .child(self.details(name, app, total, containers_shown, cx)),
          None => row,
        }
      }))
      .when(is_empty, |panel| {
        let text = if snapshot.tasks_pending() {
          "Waiting for its first reading."
        } else if filter.is_empty() {
          "Nothing to list."
        } else {
          "No name matches this filter."
        };
        panel.child(
          div()
            .id("tasks-empty")
            .aria_label(text)
            .p(px(20.0))
            .text_color(palette.muted)
            .child(text)
            .test_support(),
        )
      });
    let table = div()
      .min_w(self.palette.text_width(720.0))
      .text_size(palette.text_size(19.0))
      .w_full()
      .child(head);
    let table = if beside {
      let content = table
        .flex()
        .flex_col()
        .h_full()
        .child(scroll::upright_area(list, &screen.task_scroll).flex_1());
      let across = scroll::Across::new("tasks-bar", div().id("tasks").flex_1().min_h(px(0.)).child(content)).fill();
      // Keep the table out of the row height calculation, even with hundreds of apps.
      div()
        .relative()
        .flex_1()
        .min_h(px(if self.is_sized(Panel::Tasks) { LEAST_LIST } else { 320.0 }))
        .child(screen.give(Panel::Tasks, LEAST_LIST))
        .child(
          div()
            .absolute()
            .inset_0()
            .pr(px(scroll::WIDTH))
            .flex()
            .flex_col()
            .child(across),
        )
        .child(scroll::upright_bar("task-list-bar", &screen.task_scroll))
    } else {
      div().child(scroll::Across::new(
        "tasks-bar",
        div().id("tasks").child(table.child(list)),
      ))
    };
    self
      .panel_box(Panel::Tasks, snapshot, cx)
      .child(
        panel_header(palette)
          .children(self.panel_heading(Panel::Tasks, snapshot, cx))
          .when(containers.is_some(), |header| {
            let name = name.clone();
            let set = move |this: &mut Self, is_shown: bool| {
              if is_shown {
                this.host_screen.showing_containers.insert(name.clone());
              } else {
                this.host_screen.showing_containers.remove(&name);
              }
            };
            let choices = [("Apps", false), ("Containers", true)];
            header.child(self.switch("List", containers_shown, &choices, set, cx))
          })
          .child(count(shown, palette))
          .when(screen.filtering, |header| {
            header.child(
              div()
                .id("task-filter")
                .bg(palette.ground)
                .border_2()
                .border_color(palette.line)
                .w(palette.text_width(280.0))
                .when(beside, |field| field.w_full())
                .max_w_full()
                .child(
                  Input::new(&screen.filter)
                    .appearance(false)
                    .h(crate::widget::scaled(36.0))
                    .min_h(px(36.0))
                    .text_size(palette.text_size(19.0)),
                )
                .test_support(),
            )
          })
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap_x(px(20.0))
              .gap_y(px(8.0))
              .items_center()
              .ml_auto()
              .when(updates > 0, |flags| {
                let text = format!("{updates} {}", if updates == 1 { "update" } else { "updates" });
                flags.child(flag("task-updates", &icon::UPDATE, text, palette.accent_ink))
              })
              .when(actions > 0, |flags| {
                flags.child(flag(
                  "task-actions",
                  &icon::ACTION,
                  format!("{actions} action required"),
                  palette.warn,
                ))
              })
              .child(
                div()
                  .flex()
                  .gap(px(8.0))
                  .items_center()
                  .child(div().text_color(palette.muted).child("CPU of"))
                  .child(self.switch(
                    "CPU of",
                    screen.cpu_of_core,
                    &[("Host", false), ("One core", true)],
                    |this, of_core| this.host_screen.cpu_of_core = of_core,
                    cx,
                  )),
              )
              .child(
                div()
                  .flex()
                  .gap(px(8.0))
                  .items_center()
                  .child(div().text_color(palette.muted).child("Memory as"))
                  .child(self.switch(
                    "Memory as",
                    screen.memory_as_share,
                    &[("Size", false), ("Share", true)],
                    |this, as_share| this.host_screen.memory_as_share = as_share,
                    cx,
                  )),
              ),
          ),
      )
      .children(
        details
          .filter(|_| !beside)
          .map(|app| self.details(name, app, total, containers_shown, cx)),
      )
      .child(table)
      .when(capped, |panel| {
        let sort = match screen.sort {
          TaskSort::Cpu => "CPU",
          TaskSort::Memory => "memory",
        };
        panel.child(
          div()
            .border_color(palette.grid)
            .border_t_2()
            .px(px(20.0))
            .py(px(10.0))
            .text_color(palette.muted)
            .text_size(palette.text_size(18.0))
            .child(format!("Showing {limit} of the processes, sorted by {sort}.")),
        )
      })
  }

  /// One app, container or process. The scale is what its CPU is multiplied by, and all the memory of its host.
  fn task_row(&self, task: TaskRow, host: &str, scale: (f64, u64), cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let (factor, total) = scale;
    let cpu = task.cpu * factor;
    let memory = if self.host_screen.memory_as_share {
      format!("{:.1}%", share(task.memory, total))
    } else {
      self.size(task.memory)
    };
    let name = div().min_w(px(0.0)).child(task.name.clone());
    let name = if task.flags.is_some() {
      let focus = &self.host_screen.app_focus[&task.name];
      let is_open = self.host_screen.details.get(host) == Some(&task.name);
      let (ring, wash) = (palette.strong, palette.wash);
      name
        .id(SharedString::from(format!("app-{}", task.name)))
        .aria_label(format!("Show the details of {}", task.name))
        .aria_toggled(toggled(is_open))
        .border_2()
        .border_color(if is_open { palette.accent } else { palette.panel })
        .cursor_pointer()
        .focus_visible(move |style| style.border_color(ring))
        .hover(move |style| style.bg(wash))
        .ml(px(-10.0))
        .on_click({
          let (host, app) = (host.to_owned(), task.name);
          cx.listener(move |this, _, _, cx| {
            if this.host_screen.details.get(&host) == Some(&app) {
              this.host_screen.details.remove(&host);
            } else {
              this.host_screen.details.insert(host.clone(), app.clone());
            }
            cx.notify();
          })
        })
        .px(px(8.0))
        .py(px(4.0))
        .role(Role::Button)
        .tab_index(0)
        .underline()
        .when(is_open, |name| name.bg(wash))
        .test_support()
        .track_focus(focus)
        .into_any_element()
    } else {
      name.into_any_element()
    };
    let has_update = task.flags.as_ref().is_some_and(|app| app.update().is_some());
    let needs_action = task.flags.as_ref().is_some_and(Application::action_required);
    row(palette)
      .min_h(px(46.0 * self.text_scale.max(1.0)))
      .child(
        cell(0.28, 20.0, 12.0)
          .flex()
          .gap(px(10.0))
          .items_center()
          .text_color(palette.strong)
          .child(name)
          .when(has_update, |name| {
            name.child(icon(&icon::UPDATE, LARGE, palette.accent_ink))
          })
          .when(needs_action, |name| {
            name.child(icon(&icon::ACTION, LARGE, palette.warn))
          }),
      )
      .child(
        cell(0.18, 12.0, 12.0)
          .when_some(task.color, Styled::text_color)
          .child(task.second),
      )
      .child(
        cell(0.2, 12.0, 12.0)
          .flex()
          .gap(px(10.0))
          .items_center()
          .child(bar(cpu, palette))
          .child(
            div()
              .min_w(palette.text_width(52.0))
              .text_right()
              .child(format!("{cpu:.1}%")),
          ),
      )
      .child(
        cell(0.16, 12.0, 12.0)
          .min_w(palette.text_width(104.0))
          .text_right()
          .child(memory),
      )
      .child(
        cell(0.18, 12.0, 20.0)
          .flex()
          .justify_end()
          .overflow_hidden()
          .child(arrows(&task.last, palette.muted)),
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
      name,
      text: Box::new(format::percent),
      top: 100.0,
      values: values.collect(),
    }
  }

  fn usage_chart(&self, host: &HostState, panel: Panel, metric: Metric, cx: &Context<Self>) -> Stateful<Div> {
    let values = host.live().iter().map(|reading| (reading.at(), reading.value(metric)));
    self.live_chart(Some(panel), vec![self.usage(host, overview::name(metric), values)], cx)
  }
}

/// One line of a live graph, and how to write its values.
struct Series {
  color: Rgba,
  dashed: bool,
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

  fn line(&self, span: (i64, i64), smoothing: GraphSmoothing, is_latency: bool) -> Line {
    if is_latency {
      return Line::latency(&self.values, span, self.top, LIVE_GAP, self.color, smoothing, true);
    }
    let values = self.values.iter().copied();
    let line = Line::new(values, span, self.top, LIVE_GAP, self.color, smoothing).live();
    if self.dashed { line.dashed() } else { line }
  }

  /// The value nearest to a moment, unless the line has a gap there or that reading has no value. Its mark stands on the
  /// line as it is drawn.
  fn mark(&self, at: i64, span: (i64, i64), line: &Line) -> Option<Mark> {
    let (read, value) = self.values.iter().min_by_key(|(read, _)| (read - at).abs())?;
    let value = value.filter(|_| (read - at).abs() <= LIVE_GAP)?;
    Some(Mark {
      color: self.color,
      name: self.name.into(),
      spot: line.at(*read, span),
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

struct TaskRow {
  color: Option<gpui_kit::Rgba>,
  cpu: f64,
  flags: Option<Application>,
  last: String,
  memory: u64,
  name: String,
  second: String,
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

/// The place of the last of these panels with an edge under it. A list that is alone in its line is as tall as what it
/// lists, and has none.
fn last_edge(visible: &[Panel], columns: usize) -> Option<usize> {
  let mut lines = visible.chunks(columns).enumerate().rev();
  let (line, panels) = lines.find(|(_, line)| **line != [Panel::Tasks])?;
  Some(line * columns + panels.len() - 1)
}

fn panel_icon(panel: Panel) -> &'static Icon {
  match panel {
    Panel::Cpu => metric_icon(Metric::Cpu),
    Panel::Gpu => metric_icon(Metric::Gpu),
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
    Panel::Memory => "Memory",
    Panel::Network => "Network",
    Panel::Storage => storage_title(snapshot),
    Panel::Tasks => match snapshot.map(Snapshot::tasks) {
      Some(Tasks::Apps(_)) => "Apps",
      _ => "Processes",
    },
  }
}

fn process_row(process: &Process) -> TaskRow {
  TaskRow {
    color: None,
    cpu: process.cpu(),
    flags: None,
    last: process.user().clone(),
    memory: process.memory(),
    name: process.name().clone(),
    second: process.pid().to_string(),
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
          name: "Down",
          text: Box::new(format::rate),
          top,
          values,
        }
      }

      fn mark(series: &Series, at: i64, span: (i64, i64)) -> Option<Mark> {
        series.mark(at, span, &series.line(span, GraphSmoothing::Low, false))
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
