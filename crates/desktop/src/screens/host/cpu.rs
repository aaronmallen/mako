use super::*;

impl Mako {
  pub(super) fn cpu_panel(&self, host: &HostState, snapshot: &Snapshot, width: f32, cx: &Context<Self>) -> Div {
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
}
