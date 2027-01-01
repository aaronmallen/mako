use super::*;

impl Mako {
  pub(super) fn gpu_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let busiest = snapshot.busiest_gpu();
    let value = busiest.map_or_else(|| "n/a".into(), |gpu| format::percent(gpu.usage()));
    let header = self.panel_head(
      div().children(self.panel_heading(Panel::Gpu, snapshot, cx)),
      busiest.and_then(|gpu| gpu.temperature()),
      (!snapshot.gpus_pending()).then_some(value),
    );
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
          .px(ui::gap::EDGE)
          .pb(px(32.0))
          .pt(ui::gap::WORD)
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
        .gap(ui::gap::TIGHT)
        .child(gpu.name().to_owned())
        .children(meters)
    });
    self
      .panel_box(Panel::Gpu, snapshot, cx)
      .child(header)
      .child(self.usage_chart(host, Panel::Gpu, Metric::Gpu, cx).test_support())
      .child(under_graph().children(cards))
  }
}
