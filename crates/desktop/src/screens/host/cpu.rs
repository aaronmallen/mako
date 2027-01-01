use super::*;

/// From the edge of a core to its name: its ring and the space inside that.
const CORE_SIDE: Pixels = px(6.0);
/// The least width of a core.
const CORE_WIDTH: f32 = 116.0;
/// The most cores beside each other.
const MOST_COLUMNS: f32 = 8.0;
/// The least width of a panel whose title, choices and values stand on one line.
const ONE_LINE: f32 = 480.0;

impl Mako {
  pub(super) fn cpu_panel(&self, host: &HostState, snapshot: &Snapshot, width: f32, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let scale = self.width_scale();
    // The columns reach from edge to edge, with a gap between two. In a wide panel the bars need more than the least.
    let gap = f32::from(ui::gap::ROW);
    let room = width - 2.0 * f32::from(ui::gap::EDGE - CORE_SIDE) + gap;
    let columns = (room / (CORE_WIDTH * scale + gap)).floor().clamp(1.0, MOST_COLUMNS) as u16;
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
      line_toggle(("core", core), format!("Graph core {core}"), is_shown, palette)
        .on_click({
          let set_graph = set_graph.clone();
          cx.listener(move |this, _, _, cx| {
            set_graph(this, next);
            cx.notify();
          })
        })
        .px(ui::gap::TIGHT)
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
    let switch = (!cores.is_empty()).then(|| {
      let choices = [("Total", CpuGraph::Total), ("Busiest core", CpuGraph::Busiest)];
      self.switch("CPU graph", graph, &choices, set_graph.clone(), cx)
    });
    let model = host.host().cpu_name().clone();
    let model = model.map(|name| div().max_w_full().text_color(palette.muted).child(name));
    let name = div().children(self.panel_heading(Panel::Cpu, snapshot, cx));
    let (name, below) = if width >= ONE_LINE * scale {
      (name.children(switch).children(model), None)
    } else {
      let below = div().flex().flex_wrap().gap(ui::gap::WORD).w_full();
      (name, Some(below.children(model).children(switch)))
    };
    let head = self.panel_head(name, snapshot.cpu_temperature(), Some(format::percent(snapshot.cpu())));
    let words = if cores.is_empty() {
      muted("This host does not report each core over SSH.".into())
    } else {
      caption
    };
    self
      .panel_box(Panel::Cpu, snapshot, cx)
      .child(head.children(below))
      .child(chart.test_support())
      .child(
        under_graph()
          .when(!cores.is_empty(), |under| {
            let cores = cores.iter().enumerate().map(|(index, percent)| core(index, *percent));
            under.child(
              div()
                .gap_x(ui::gap::ROW)
                .grid()
                .grid_cols(columns)
                .mx(-CORE_SIDE)
                .children(cores),
            )
          })
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap_x(ui::gap::SECTION)
              .gap_y(ui::gap::TIGHT)
              .justify_between()
              .text_size(ui::text::HINT)
              .child(words)
              .child(load),
          ),
      )
  }
}
