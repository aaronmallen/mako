use super::*;
use crate::{
  chart::{Frame, Line, chart},
  palette::{contrast, mix},
  widget::{panel_header, segment},
};

impl Editor {
  pub(super) fn count(&self) -> String {
    let count = (0..self.fields.len())
      .map(|index| self.failures(index).len())
      .sum::<usize>();
    match count {
      0 => "All colors can be told apart.".into(),
      1 => "1 pair is hard to tell apart.".into(),
      _ => format!("{count} pairs are hard to tell apart."),
    }
  }

  pub(super) fn warning(&self, index: usize, p: &Palette, cx: &Context<Mako>) -> Option<Div> {
    let failures = self.failures(index);
    if failures.is_empty() {
      return None;
    }
    let (need, on) = rule(index);
    let pairs = failures
      .into_iter()
      .map(|(i, ratio)| format!("{} to 1 on {}", below(ratio, need), LABELS[i].0))
      .collect::<Vec<_>>()
      .join(", ");
    let text = format!("{pairs}. Needs {need:.1} to 1.");
    let field = &self.fields[index];
    let fix = (1..=255)
      .flat_map(|step| [0, 0xffffff].map(move |target| mix(rgb(field.color), rgb(target), step as f32 / 255.0)))
      .find(|color| on.iter().all(|i| contrast(*color, rgb(self.fields[*i].color)) >= need))
      .map(hex);
    Some(
      div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .w_full()
        .text_color(p.warn)
        .text_size(p.text_size(18.0))
        .child(
          div()
            .id(SharedString::from(format!("warn-{}", field.key)))
            .aria_label(format!("{}: {text}", LABELS[index].0))
            .role(if self.announce.is_none() {
              Role::Status
            } else {
              Role::Label
            })
            .child(text)
            .test_support(),
        )
        .when_some(fix.filter(|_| !self.saving), |row, color| {
          let label = format!("Use #{color:06x}");
          row.child(
            button(SharedString::from(format!("fix-{}", field.key)), label.clone(), p)
              .on_click(cx.listener(move |this, _, window, cx| {
                this.theme_editor.as_mut().unwrap().fields[index].set(color, window, cx);
                cx.notify();
              }))
              .child(label)
              .test_support(),
          )
        }),
    )
  }

  fn failures(&self, index: usize) -> Vec<(usize, f32)> {
    let (need, on) = rule(index);
    let color = rgb(self.fields[index].color);
    on.iter()
      .filter_map(|&i| {
        let ratio = contrast(color, rgb(self.fields[i].color));
        fails(ratio, need).then_some((i, ratio))
      })
      .collect()
  }

  fn palette(&self, base: &Palette) -> Palette {
    let color = |i: usize| rgb(self.fields[i].color);
    Palette {
      accent: color(11),
      accent_ink: color(9),
      bad: color(14),
      face: base.face,
      gems: std::array::from_fn(|i| color(15 + i)),
      good: color(12),
      grid: color(4),
      ground: color(1),
      is_file: true,
      line: color(3),
      muted: color(8),
      on_accent: color(10),
      panel: color(0),
      shadow: color(5),
      strong: color(7),
      text: color(6),
      warn: color(13),
      wash: color(2),
    }
  }
}

impl Mako {
  pub(crate) fn theme_sample(&self) -> Div {
    let editor = self.theme_editor.as_ref().unwrap();
    let p = &editor.palette(&self.palette);
    let frame = Frame {
      grid: p.grid,
      height: 130.0,
      rows: 4,
      steps: 24.0,
      style: self.settings.graph_style(),
    };
    let lines = p
      .gems
      .iter()
      .enumerate()
      .map(|(i, &color)| {
        let n = i as f64;
        Line::new(
          (0..40).map(|k| (k, Some(90.0 - n * 11.0 + 7.0 * (k as f64 * 0.5 + n * 1.3).sin()))),
          (0, 39),
          104.0,
          1,
          color,
        )
      })
      .collect();
    let graph = panel(p)
      .child(
        panel_header(p)
          .child(div().text_color(p.strong).child("CPU"))
          .child(div().text_color(p.good).child("Live")),
      )
      .child(
        div()
          .p(px(12.0))
          .child(div().h(px(130.0)).child(chart(lines, frame, Default::default())))
          .child(div().text_color(p.muted).child("c0   62%")),
      );
    let table = panel(p)
      .child(div().p(px(8.0)).text_color(p.muted).child("Host"))
      .child(div().p(px(8.0)).child("media-box"))
      .child(div().p(px(8.0)).bg(p.wash).child("nas-01   TrueNAS API"))
      .child(div().p(px(8.0)).text_color(p.accent_ink).child("Open the log"));
    let controls = div()
      .flex()
      .flex_wrap()
      .gap(px(8.0))
      .child(button("example-button", "Button", p).tab_stop(false).child("Button"))
      .child(segment("example-chosen", "Chosen", true, true, p).tab_stop(false))
      .child(div().border_2().border_color(p.line).p(px(8.0)).child("A field"));
    let states = div().flex().flex_wrap().gap(px(12.0)).children(
      [
        (p.good, "+ Connected"),
        (p.warn, "! Update"),
        (p.bad, "− Failed"),
        (p.text, "Text on Page"),
      ]
      .map(|(color, label)| div().text_color(color).child(label)),
    );
    div()
      .flex()
      .flex_col()
      .gap(px(8.0))
      .child(div().text_color(self.palette.muted).child(format!(
        "Sample of {}. The rest of the window keeps the theme in use",
        editor.label
      )))
      .child(
        div()
          .id("theme-sample")
          .role(Role::Image)
          .aria_label("Sample of the theme, with a graph, a table, buttons and notices")
          .flex()
          .flex_col()
          .gap(px(16.0))
          .p(px(16.0))
          .bg(p.ground)
          .text_color(p.text)
          .child(graph)
          .child(table)
          .child(controls)
          .child(
            div()
              .bg(p.panel)
              .border_2()
              .border_color(p.warn)
              .text_color(p.warn)
              .p(px(8.0))
              .child("A notice that needs a look"),
          )
          .child(states)
          .test_support(),
      )
  }
}

fn below(ratio: f32, need: f32) -> String {
  if (ratio * 10.0).round() >= need * 10.0 {
    format!("{:.2}", (ratio * 100.0).floor() / 100.0)
  } else {
    format!("{ratio:.1}")
  }
}

fn fails(ratio: f32, need: f32) -> bool {
  ratio < need
}

fn rule(index: usize) -> (f32, &'static [usize]) {
  match index {
    6..=9 => (4.5, &[0, 1, 2]),
    10 => (4.5, &[11]),
    12..=14 => (4.5, &[0, 1]),
    3 | 11 | 15..=22 => (3.0, &[0, 1]),
    _ => (0.0, &[]),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod below {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_never_rounds_up_to_the_limit() {
      assert_eq!(below(4.4999, 4.5), "4.49");
      assert_eq!(below(2.999, 3.0), "2.99");
    }
  }

  mod rule {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_checks_each_pair_at_the_limit() {
      let mut totals = [0, 0];
      for index in 0..LABELS.len() {
        let (need, on) = rule(index);
        let expected: f32 = if matches!(index, 3 | 11 | 15..=22) { 3.0 } else { 4.5 };
        for _ in on {
          totals[usize::from(expected == 4.5)] += 1;
          assert!(fails(expected.next_down(), need));
          assert!(!fails(expected, need));
          assert!(!fails(expected.next_up(), need));
        }
      }
      assert_eq!(totals, [20, 19]);
    }
  }
}
