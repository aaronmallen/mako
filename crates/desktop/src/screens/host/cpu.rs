use super::*;

/// From the edge of a core to its name: its ring and the space inside that.
const CORE_SIDE: Pixels = px(6.0);
/// The least width of a core.
const CORE_WIDTH: f32 = 116.0;
/// The least width of a core with its temperature.
const CORE_WIDTH_WITH_TEMPERATURE: f32 = 168.0;
/// The most cores beside each other.
const MOST_COLUMNS: f32 = 8.0;
/// The least width of a panel whose title, choices and values stand on one line.
const ONE_LINE: f32 = 480.0;

impl Mako {
  pub(super) fn cpu_panel(&self, host: &HostState, snapshot: &Snapshot, width: f32, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let scale = self.width_scale();
    // The columns reach from edge to edge, with a gap between two. Small text leaves the spaces as they are, so a core
    // is never narrower than its least. In a wide panel the bars need more than the least.
    let gap = f32::from(ui::gap::ROW);
    let room = width - 2.0 * f32::from(ui::gap::EDGE - CORE_SIDE) + gap;
    // Empty on a host that reports none for each core.
    let temperatures = snapshot.core_temperatures();
    let least = if temperatures.is_empty() {
      CORE_WIDTH
    } else {
      CORE_WIDTH_WITH_TEMPERATURE
    };
    let columns = (room / (least * scale.max(1.0) + gap)).floor().clamp(1.0, MOST_COLUMNS) as u16;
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
        self.live_chart(Panel::Cpu, vec![self.usage(host, "CPU", values)], cx)
      }
    };
    let warmth = |core: usize| temperatures.get(core).copied().flatten();
    let degrees = |celsius| format::temperature(celsius, self.settings.temperature());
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
        "Graph shows core c{core}{}. Click it again to go back to the total",
        warmth(core).map_or_else(String::new, |celsius| format!(", now at {}", degrees(celsius)))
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
      let celsius = warmth(core);
      let label = format!(
        "Graph core {core}{}",
        celsius.map_or_else(String::new, |celsius| format!(", {}", degrees(celsius)))
      );
      line_toggle(("core", core), label, is_shown, palette)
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
        .when(!temperatures.is_empty(), |cell| {
          let color = if celsius.is_some_and(is_hot) {
            palette.warn
          } else {
            palette.muted
          };
          // Each place is as wide as three digits, also with no reading, so that the bars stay in line.
          cell.child(
            div()
              .id(("core-temperature", core))
              .flex_none()
              .text_color(color)
              .text_right()
              .whitespace_nowrap()
              .child(div().h_0().invisible().child(degrees(100.0)))
              .children(celsius.map(degrees))
              .test_support(),
          )
        })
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
    let temperature = snapshot.cpu_temperature().map(|celsius| {
      let text = degrees(celsius);
      if temperatures.is_empty() {
        return text.into_any_element();
      }
      // The highest reading is that of a core or that of the whole CPU.
      let hottest = temperatures.iter().position(|core| *core == Some(celsius));
      let text = hottest.map_or_else(|| text.clone(), |core| format!("hottest c{core} {text}"));
      div()
        .id("cpu-temperature")
        .aria_label(text.clone())
        .role(Role::Group)
        // In a narrow panel it takes a second line, which fits in the head.
        .line_height(relative(1.2))
        .min_w(px(0.0))
        .text_right()
        .tooltip(ui::tooltip(
          "This host reports a temperature for each core. This is the highest",
          palette,
        ))
        // With room for the longest, so that another core moves nothing.
        .w(palette.text_width(150.0))
        .child(text)
        .test_support()
        .into_any_element()
    });
    let head = self.panel_head(name, temperature, Some(format::percent(snapshot.cpu())));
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
          .child(words.text_hint()),
      )
  }
}

/// Whether a core is as hot as what the ready-made alert warns of, by the whole number that shows in °C.
fn is_hot(celsius: f64) -> bool {
  celsius.round() >= Starter::HOT
}

#[cfg(test)]
mod tests {
  use super::*;

  mod is_hot {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_rounds_before_it_compares() {
      assert_eq!([84.4, 84.5, 85.0].map(is_hot), [false, true, true]);
    }
  }
}
