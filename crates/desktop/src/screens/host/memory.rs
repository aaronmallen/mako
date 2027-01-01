use super::*;

impl Mako {
  pub(super) fn memory_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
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
}
