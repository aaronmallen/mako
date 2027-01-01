use super::*;

/// Bytes a second in one megabit a second.
const MEGABIT: f64 = 125_000.0;

impl Mako {
  pub(super) fn network_panel(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let interfaces = snapshot.interfaces();
    let has_title = self.settings.graph_titles();
    let heading = self.panel_heading(Panel::Network, snapshot, cx);
    let Some(interface) = self.interface(host, interfaces) else {
      return self
        .panel_box(Panel::Network, snapshot, cx)
        .map(|body| {
          let text = div()
            .text_color(palette.muted)
            .child("This host reports no network traffic.");
          let words = div().px(px(20.0)).py(px(32.0));
          match heading {
            Some(title) if has_title => body
              .child(panel_header(palette).py(px(8.0)).child(title))
              .child(words.child(text)),
            title => body.child(
              words
                .flex()
                .gap(px(32.0))
                .items_center()
                .children(title)
                .child(text.min_w(px(0.0))),
            ),
          }
        })
        .when(host.is_up(), |body| body.child(self.latency(host, snapshot, cx)));
    };
    let step = |id: &'static str, label: &'static str, arrow: &'static str, by: isize| {
      round_button(id, label, palette)
        .on_click(cx.listener(move |this, _, _, cx| {
          this.step_interface(by);
          cx.notify();
        }))
        .child(arrows(arrow, palette.text))
        .test_support()
    };
    let rates = |pick: fn(&Interface) -> f64| {
      host.samples().iter().map(move |sample| {
        let mut interfaces = sample.interfaces().iter();
        let interface = interfaces.find(|other| other.name() == interface.name());
        (sample.at(), interface.map(pick))
      })
    };
    let units = self.settings.network_units();
    let fitting = |pick: fn(&Interface) -> f64| {
      let highest = rates(pick).filter_map(|(_, rate)| rate).fold(0.0, f64::max);
      format::traffic_ceiling(highest, 1e5, units)
    };
    let down_top = self
      .host_screen
      .download
      .fit(self.captured_at, fitting(Interface::download));
    let up_top = self
      .host_screen
      .upload
      .fit(self.captured_at, fitting(Interface::upload));
    let (down_top, up_top, scale) = match self.settings.network_scale() {
      NetworkScale::Auto => (down_top, up_top, "auto, each direction"),
      NetworkScale::Fixed => {
        let top = f64::from(self.settings.network_maximum()) * MEGABIT;
        (top, top, "fixed")
      }
      NetworkScale::Shared => (down_top.max(up_top), down_top.max(up_top), "auto, shared"),
    };
    let words = ("Solid is down, dashed is up.".to_owned(), 0);
    let (label, scale) = (("Top of graph:".to_owned(), 0), (format!("({scale})"), 0));
    let scale = if self.settings.network_scale() == NetworkScale::Auto {
      let down = (format!("↓ {}", self.traffic(down_top)), 14);
      let up = (format!("↑ {}", self.traffic(up_top)), 14);
      parts([words, label, down, up, scale], palette.muted)
    } else {
      let top = (self.traffic(down_top), 12);
      parts([words, label, top, scale], palette.muted)
    };
    let line = |name, color, top, pick: fn(&Interface) -> f64| Series {
      color,
      dashed: false,
      name,
      text: Box::new(move |rate| format::traffic(rate, units)),
      top,
      values: rates(pick).collect(),
    };
    let color = palette.gem(host.host().color());
    let lines = vec![
      line("Down", color, down_top, Interface::download),
      line("Up", palette.muted, up_top, Interface::upload).dashed(),
    ];
    let name = host.host().name().clone();
    let (mut down, mut up) = host.totals().get(interface.name()).copied().unwrap_or_default();
    let baseline = self.host_screen.baselines.get(&name);
    let since = baseline.map_or_else(
      || "This session".to_owned(),
      |baseline| {
        let before = baseline.totals.get(interface.name()).copied().unwrap_or_default();
        // The totals of an edited host start at zero again, below what they were at the reset.
        if down >= before.0 && up >= before.1 {
          (down, up) = (down - before.0, up - before.1);
        }
        format!("Since {}", format::clock(baseline.at, self.settings.clock()))
      },
    );
    let units = self.settings.units();
    let down = (format!("↓ {}", format::size(down, units)), 12);
    let up = (format!("↑ {}", format::size(up, units)), 12);
    let totals = parts([(since, 0), down, up], palette.text);
    let rate = |label: &'static str, bytes: f64| {
      div()
        .flex()
        .gap(px(8.0))
        .items_baseline()
        .child(arrows(label, palette.muted))
        .child(
          div()
            .text_color(palette.strong)
            .text_size(palette.text_size(26.0))
            .min_w(palette.text_width(94.0))
            .text_right()
            .child(self.traffic(bytes)),
        )
    };
    let choice = div()
      .flex()
      .gap(px(8.0))
      .items_center()
      .ml_auto()
      .max_w_full()
      .child(step("previous-interface", "Previous interface", "◀", -1))
      .child(
        div()
          .min_w(px(0.0))
          .whitespace_normal()
          .text_center()
          .text_color(palette.strong)
          .child(interface.name().clone()),
      )
      .child(step("next-interface", "Next interface", "▶", 1));
    let (header, beside) = if has_title {
      (Some((heading, choice)), None)
    } else {
      (None, Some((heading, choice)))
    };
    let (title, choice) = beside.map_or((None, None), |(title, choice)| (title, Some(choice)));
    self
      .panel_box(Panel::Network, snapshot, cx)
      .children(header.map(|(title, choice)| panel_header(palette).py(px(8.0)).children(title).child(choice)))
      .child(
        div()
          .flex()
          .flex_auto()
          .flex_col()
          .gap(px(16.0))
          .px(px(20.0))
          .py(px(16.0))
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap_x(px(32.0))
              .gap_y(px(8.0))
              .when(!has_title, |line| line.items_center())
              .children(title)
              .child(rate("↓ down", interface.download()))
              .child(rate("↑ up", interface.upload()))
              .children(choice),
          )
          .child(self.live_chart(Some(Panel::Network), lines, cx).test_support())
          .child(scale)
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap_x(px(16.0))
              .gap_y(px(8.0))
              .items_center()
              .child(totals)
              .child(
                button("reset-totals", "Reset totals", palette)
                  .ml_auto()
                  .on_click(cx.listener(move |this, _, _, cx| {
                    let host = this.hosts.iter().find(|host| *host.host().name() == name);
                    let baseline = host.map(|host| Baseline {
                      at: mako_model::now(),
                      totals: host.totals().clone(),
                    });
                    if let Some(baseline) = baseline {
                      this.host_screen.baselines.insert(name.clone(), baseline);
                    }
                    cx.notify();
                  }))
                  .text_size(palette.text_size(18.0))
                  .child("Reset totals")
                  .test_support(),
              ),
          ),
      )
      .when(host.is_up(), |body| body.child(self.latency(host, snapshot, cx)))
  }

  pub(super) fn step_interface(&mut self, by: isize) {
    self.host_screen.download = Scale::default();
    self.host_screen.upload = Scale::default();
    let Screen::Host(name) = &self.screen else {
      return;
    };
    let Some(host) = self.hosts.iter().find(|host| host.host().name() == name) else {
      return;
    };
    let Some(interfaces) = host.snapshot().as_ref().map(Snapshot::interfaces) else {
      return;
    };
    let Some(shown) = self.interface(host, interfaces) else {
      return;
    };
    let at = interfaces.iter().position(|interface| interface.name() == shown.name());
    let next = (at.unwrap_or_default() as isize + by).rem_euclid(interfaces.len() as isize);
    let next = interfaces[next as usize].name().clone();
    if let Err(error) = self.monitor.set_interface(name, next.clone()) {
      log::warn!("cannot remember the interface of {name}: {error}");
    }
    self.host_screen.interfaces.insert(name.clone(), next);
  }

  /// The interface a host view shows: the one the user chose, or the first.
  fn interface<'a>(&self, host: &HostState, interfaces: &'a [Interface]) -> Option<&'a Interface> {
    let chosen = self.host_screen.interfaces.get(host.host().name());
    let chosen = chosen.or(host.host().interface().as_ref());
    interfaces
      .iter()
      .find(|interface| Some(interface.name()) == chosen)
      .or(interfaces.first())
  }

  fn latency(&self, host: &HostState, snapshot: &Snapshot, cx: &Context<Self>) -> Div {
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
    let highest = values.iter().filter_map(|(_, value)| *value).reduce(f64::max);
    div()
      .border_t_2()
      .border_color(palette.grid)
      .pt(px(14.0))
      .mx(px(20.0))
      .mb(px(16.0))
      .flex()
      .flex_col()
      .gap(px(10.0))
      .child(
        div()
          .id("host-latency")
          .role(Role::Group)
          .aria_label(label)
          .flex()
          .flex_wrap()
          .items_baseline()
          .gap_x(px(14.0))
          .gap_y(px(2.0))
          .child(div().text_color(palette.muted).child("Latency to this host"))
          .child(
            div()
              .text_color(palette.strong)
              .text_size(palette.text_size(26.0))
              .child(value),
          )
          .children(reason)
          .test_support(),
      )
      .when_some(highest, |body, highest| {
        let top = format::latency_ceiling(highest);
        let series = Series {
          color: palette.gem(host.host().color()),
          dashed: false,
          name: "Latency",
          text: Box::new(format::milliseconds),
          top,
          values,
        };
        let scale = format!(
          "Top of graph: {} ms. The interface above does not change it.",
          format::count(top as usize)
        );
        body
          .child(self.live_chart(None, vec![series], cx).test_support())
          .child(
            div()
              .id("latency-scale")
              .aria_label(scale.clone())
              .text_color(palette.muted)
              .child(scale)
              .test_support(),
          )
      })
  }
}
