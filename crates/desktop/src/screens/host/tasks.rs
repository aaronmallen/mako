use super::*;

/// The least height of a list beside a graph, in such a row.
const LEAST_LIST: f32 = 160.0;
const TASK_ROWS: usize = 50;

struct TaskRow {
  color: Option<gpui_kit::Rgba>,
  cpu: f64,
  flags: Option<Application>,
  last: String,
  memory: u64,
  name: String,
  second: String,
}

impl Mako {
  pub(super) fn task_panel(
    &self,
    host: &HostState,
    snapshot: &Snapshot,
    beside: bool,
    window: &Window,
    cx: &Context<Self>,
  ) -> Div {
    if holds_tasks_back(host) {
      return self.kept_back_tasks(host, snapshot, cx);
    }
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
        .gap(ui::gap::WORD)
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
        .h(crate::ui::scaled(44.0))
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
    let head = head(palette)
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
        let text = if snapshot.tasks_pending() || snapshot.tasks_withheld() {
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
            .p(ui::gap::EDGE)
            .text_color(palette.muted)
            .child(text)
            .test_support(),
        )
      });
    let table = div().min_w(self.palette.text_width(720.0)).w_full().child(head);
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
        // The bar at the right stays clear of the round corner.
        .when(!capped, |list| list.mb(ui::corner::SECTION))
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
      div().child(scroll::Across::new("tasks-bar", div().id("tasks").child(table.child(list))).foot())
    };
    self
      .panel_box(Panel::Tasks, snapshot, cx)
      .child(
        graph_header()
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
                .w(palette.text_width(280.0))
                .when(beside, |field| field.w_full())
                .max_w_full()
                .child(text_input(&screen.filter, "Filter by name", false, palette))
                .test_support(),
            )
          })
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap_x(ui::gap::EDGE)
              .gap_y(ui::gap::WORD)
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
                  .gap(ui::gap::WORD)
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
                  .gap(ui::gap::WORD)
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
          row(palette)
            .px(ui::gap::EDGE)
            .text_color(palette.muted)
            .text_hint()
            .child(format!("Showing {limit} of the processes, sorted by {sort}.")),
        )
      })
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
      .flex()
      .flex_wrap()
      .gap_x(px(28.0))
      .gap_y(ui::gap::WORD)
      .items_center()
      .px(ui::gap::EDGE)
      .py(ui::gap::ROW)
      .child(panel_title(None, app.name().clone(), palette))
      .children(
        facts
          .into_iter()
          .filter(|(_, value)| !value.is_empty())
          .map(|(label, value)| {
            div()
              .flex()
              .gap(ui::gap::WORD)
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
          .child("Close")
          .test_support(),
      )
  }

  /// What stands in the place of the processes that a host keeps back.
  fn kept_back_tasks(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let words = empty(
      "tasks-kept-back",
      kept_back::title("processes"),
      self.why_kept_back(host),
      &self.palette,
    );
    self
      .panel_box(Panel::Tasks, snapshot, cx)
      .child(graph_header().children(self.panel_heading(Panel::Tasks, snapshot, cx)))
      .child(
        words
          .pt(ui::gap::WORD)
          .children(self.approval_button("tasks", host, cx))
          .test_support(),
      )
      .child(
        div()
          .flex_1()
          .relative()
          .child(self.host_screen.give(Panel::Tasks, 0.0)),
      )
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
      line_toggle(
        SharedString::from(format!("app-{}", task.name)),
        format!("Show the details of {}", task.name),
        is_open,
        palette,
      )
      // Its name stands where the others do, and its ring beside that.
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
      .px(ui::gap::WORD)
      .underline()
      .child(name)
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
