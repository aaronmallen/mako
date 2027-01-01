use super::*;

impl Mako {
  pub(super) fn load_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let load = snapshot.load();
    let head = self.panel_head(
      div().children(self.panel_heading(Panel::Load, snapshot, cx)),
      None,
      Some(load.map_or_else(|| "n/a".into(), |[one, ..]| format!("{one:.2}"))),
    );
    let panel = self.panel_box(Panel::Load, snapshot, cx).child(head);
    let Some([one, five, fifteen]) = load else {
      let words = "This host reports no load. Windows has none.";
      return panel.children(self.no_graph(Panel::Load, "load-empty", words.into()));
    };
    let values: Vec<_> = host
      .live()
      .iter()
      .filter(|reading| reading.at() >= self.captured_at - LIVE_WINDOW_MS)
      .map(|reading| (reading.at(), reading.load()))
      .collect();
    let top = format::load_ceiling(values.iter().filter_map(|(_, load)| *load).fold(one, f64::max));
    let series = Series {
      color: palette.gem(host.host().color()),
      dashed: false,
      filled: true,
      name: "Load",
      text: Box::new(|load| format!("{load:.2}")),
      top,
      values,
    };
    let averages = format!("1m {one:.2} · 5m {five:.2} · 15m {fifteen:.2}");
    let busy = match snapshot.core_count() {
      0 => String::new(),
      cores => format!(" At {cores} every core is busy."),
    };
    panel
      .child(self.live_chart(Panel::Load, vec![series], cx).test_support())
      .child(under_graph().child(captions(
        caption("load-averages", averages, 27, palette),
        caption("load-scale", format!("Top of graph: {top}.{busy}"), 0, palette),
      )))
  }
}
