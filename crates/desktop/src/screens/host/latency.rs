use super::*;

impl Mako {
  pub(super) fn latency_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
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
    let known = || values.iter().filter_map(|(_, value)| *value);
    let range = known().reduce(f64::min).zip(known().reduce(f64::max));
    let head = graph_header()
      .flex_nowrap()
      .children(self.panel_heading(Panel::Latency, snapshot, cx))
      .child(
        div()
          .id("host-latency")
          .aria_label(label)
          .role(Role::Group)
          .flex()
          .flex_1()
          .gap(ui::gap::ROW)
          .items_center()
          .justify_end()
          .min_w(px(0.0))
          // The reason comes and goes. It takes a second line in a narrow panel, which fits in the head.
          .children(reason.filter(|_| range.is_some()).map(|why| {
            div()
              .line_height(relative(1.2))
              .min_w(px(0.0))
              .text_color(palette.muted)
              .text_right()
              .text_size(ui::text::HINT)
              .child(why)
          }))
          .child(self.reading(value).flex_none())
          .test_support(),
      );
    let panel = self.panel_box(Panel::Latency, snapshot, cx).child(head);
    let Some((lowest, highest)) = range else {
      let why = format!("{}.", reason.unwrap_or("Not measured yet"));
      return panel.children(self.no_graph(Panel::Latency, "latency-empty", why));
    };
    let top = format::latency_ceiling(highest);
    let (lowest, highest) = (format::milliseconds(lowest), format::milliseconds(highest));
    let scale = format!("Top of graph: {} ms", format::count(top as usize));
    let series = Series {
      color: palette.gem(host.host().color()),
      dashed: false,
      filled: true,
      name: "Latency",
      text: Box::new(format::milliseconds),
      top,
      values,
    };
    panel
      .child(self.live_chart(Panel::Latency, vec![series], cx).test_support())
      .child(under_graph().child(captions(
        // With room for longer values, so that new ones send the scale to no other line.
        caption(
          "latency-range",
          format!("Lowest {lowest} · highest {highest}"),
          28,
          palette,
        ),
        caption("latency-scale", scale, 0, palette),
      )))
  }
}
