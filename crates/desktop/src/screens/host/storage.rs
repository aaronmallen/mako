use super::*;

/// The top of the disk graph when its scale is fixed, in bytes a second.
const DISK_TOP: f64 = 200e6;

impl Mako {
  pub(super) fn storage_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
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
}
