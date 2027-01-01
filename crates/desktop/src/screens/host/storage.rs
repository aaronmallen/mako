use super::*;

/// The top of the disk graph when its scale is fixed, in bytes a second.
const DISK_TOP: f64 = 200e6;

impl Mako {
  pub(super) fn storage_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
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
        filled: false,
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
        line("Read", palette.gem(host.host().color()), Sample::disk_read).filled(),
        line("Write", palette.muted, Sample::disk_write).dashed(),
      ];
      let words = parts(
        [
          ("Solid is read, dashed is write.".into(), 0),
          ("Top of graph:".into(), 0),
          (format::rate(top), 12),
          (format!("({scale})"), 0),
        ],
        palette.muted,
      );
      (
        [
          self.rate("read", format::rate(read)),
          self.rate("write", format::rate(write)),
        ],
        self.live_chart(Some(Panel::Storage), lines, cx).test_support(),
        words.text_size(ui::text::HINT),
      )
    });
    let volumes = snapshot.volumes().iter().map(|volume| {
      let percent = volume.percent();
      let text = format!("{percent:.0}% of {}", self.size(volume.total()));
      meter(volume.name().clone(), percent, text, palette)
    });
    let volumes = div().flex().flex_col().gap(ui::gap::TIGHT).children(volumes);
    let head = graph_header().children(self.panel_heading(Panel::Storage, snapshot, cx));
    let panel = self.panel_box(Panel::Storage, snapshot, cx);
    match rates {
      Some((rates, chart, words)) => panel
        .child(head.children(rates))
        .child(chart)
        .child(under_graph().child(words).child(volumes)),
      None => panel.child(head).child(under_graph().child(volumes)).child(
        div()
          .flex_1()
          .relative()
          .child(self.host_screen.give(Panel::Storage, 0.0)),
      ),
    }
  }
}
