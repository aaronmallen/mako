use gpui_kit::Rgba;
use mako_config::SourceType;

use super::*;
use crate::{
  chart::{Frame, Line},
  fonts::Face,
  palette::{GEM_NAMES, contrast, mix},
  ui::{
    self,
    bar::meter,
    button, choice,
    field::frame,
    graph::{Look, graph},
    layer,
    menu::{self, Row},
    notice::{self, Tone},
    row,
    section::{panel, panel_header, panel_title},
    table, text_link,
  },
};

impl Editor {
  pub(super) fn count(&self) -> String {
    let count = self
      .fields
      .iter()
      .map(|field| self.failures(field).len())
      .sum::<usize>();
    match count {
      0 => "All colors can be told apart.".into(),
      1 => "1 pair is hard to tell apart.".into(),
      _ => format!("{count} pairs are hard to tell apart."),
    }
  }

  pub(super) fn warning(&self, index: usize, p: &Palette, cx: &Context<Mako>) -> Option<Div> {
    let field = &self.fields[index];
    let failures = self.failures(field);
    if failures.is_empty() {
      return None;
    }
    let (need, on) = rule(field.key);
    let pairs = failures
      .into_iter()
      .map(|(key, ratio)| format!("{} to 1 on {}", below(ratio, need), label(key)))
      .collect::<Vec<_>>()
      .join(", ");
    let text = format!("{pairs}. Needs {need:.1} to 1.");
    let fix = (1..=255)
      .flat_map(|step| [0, 0xffffff].map(move |target| mix(rgb(field.color), rgb(target), step as f32 / 255.0)))
      .find(|color| on.iter().all(|key| contrast(*color, self.color(key)) >= need))
      .map(hex);
    Some(
      div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(ui::gap::WORD)
        .w_full()
        .child(
          row::hint(text.clone(), p)
            .text_color(p.warn)
            .id(SharedString::from(format!("warn-{}", field.key)))
            .aria_label(format!("{}: {text}", label(field.key)))
            .role(if self.announce.is_none() {
              Role::Status
            } else {
              Role::Label
            })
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

  /// The color of the field with this key.
  fn color(&self, key: &str) -> Rgba {
    let field = self.fields.iter().find(|field| field.key == key);
    rgb(field.map_or(0, |field| field.color))
  }

  fn failures(&self, field: &Field) -> Vec<(&'static str, f32)> {
    let (need, on) = rule(field.key);
    let color = rgb(field.color);
    on.iter()
      .filter_map(|&key| {
        let ratio = contrast(color, self.color(key));
        fails(ratio, need).then_some((key, ratio))
      })
      .collect()
  }
}

impl Mako {
  pub(crate) fn theme_sample(&self) -> Div {
    let editor = self.theme_editor.as_ref().unwrap();
    let p = &sampled(|key| editor.color(key), self.palette.face);
    let look = Look {
      corners: None,
      frame: Frame {
        grid: p.grid,
        height: 130.0,
        rows: 2,
      },
      pointer: None,
      slide: 0.0,
      values: vec![(1.0, "100%".into()), (0.5, "50%".into())],
    };
    let lines = p
      .gems
      .iter()
      .enumerate()
      .map(|(i, &color)| {
        let n = i as f64;
        let line = Line::new(
          (0..40).map(|k| (k, Some(90.0 - n * 11.0 + 7.0 * (k as f64 * 0.5 + n * 1.3).sin()))),
          (0, 39),
          100.0,
          1,
          color,
          self.settings.graph_smoothing(),
        );
        // The highest host stands out, as in a small graph.
        if i == 0 { line.filled().wide(3.0) } else { line }
      })
      .collect();
    let graph = panel(p)
      .child(
        panel_header(p)
          .justify_between()
          .child(panel_title(Some(&ui::icon::CPU), "CPU", p))
          .child(div().text_color(p.good).child("Live")),
      )
      .child(graph("sample-graph", lines, look, Default::default(), p).h(px(130.0)))
      .child(
        div()
          .px(ui::gap::EDGE)
          .py(ui::gap::ROW)
          .child(meter("c0", 62.0, "62%", p)),
      );
    let cells = |row: Div, host: Div, source: Div| {
      row
        .child(table::cell(0.5, 20.0, 8.0).child(host))
        .child(table::cell(0.5, 8.0, 20.0).child(source))
    };
    let host = |name: &'static str, color| {
      div()
        .flex()
        .gap(ui::gap::WORD)
        .items_center()
        .text_color(p.strong)
        .child(ui::icon::dot(ui::icon::SMALL, color))
        .child(name)
    };
    let source = |source: SourceType| div().flex().child(ui::badge(source.to_string(), p.source(source)));
    let table = panel(p)
      .child(cells(table::head(p), div().child("Host"), div().child("Source")))
      .child(cells(
        table::row(p),
        host("media-box", p.gems[1]),
        source(SourceType::Agent),
      ))
      .child(cells(
        table::last_row(p).bg(p.wash),
        host("nas-01", p.gems[0]),
        source(SourceType::TrueNas),
      ));
    let controls = div()
      .flex()
      .flex_wrap()
      .gap(ui::gap::WORD)
      .items_center()
      .child(button("example-button", "Button", p).tab_stop(false).child("Button"))
      .child(ui::choices(
        [
          choice("example-chosen", "Chosen", true, p).tab_stop(false),
          choice("example-other", "Other", false, p).tab_stop(false),
        ],
        false,
        p,
      ))
      .child(
        frame(&editor.sample_field, p)
          .flex()
          .flex_auto()
          .items_center()
          .px(ui::gap::ROW)
          .w(p.text_width(120.0))
          .child("A field"),
      );
    let state = Row {
      is_picked: true,
      ..Row::default()
    };
    let list = layer::surface(p).p(ui::gap::WORD).children([
      menu::row("example-picked", "A list that opens", state, p)
        .tab_stop(false)
        .child("A list that opens"),
      menu::row("example-row", "Another choice", Row::default(), p)
        .tab_stop(false)
        .child("Another choice"),
    ]);
    let link = text_link("example-link", "Open the log", p).tab_stop(false);
    let notice = notice::notice(
      "example-notice",
      Tone::Warning,
      "A notice that needs a look",
      ["Normal text stands under it."],
      p,
    )
    // Nothing happened, so a screen reader must not read it out.
    .role(Role::Group)
    .child(div().flex().child(link));
    let states = div()
      .flex()
      .flex_wrap()
      .gap(ui::gap::ROW)
      .items_center()
      .children(
        [(p.good, "Connected"), (p.warn, "Update"), (p.bad, "Failed")].map(|(ink, text)| ui::badge(text, (ink, ink))),
      )
      .child("Text on Page");
    div()
      .flex()
      .flex_col()
      .gap(ui::gap::WORD)
      .child(div().text_color(self.palette.muted).child(format!(
        "Sample of {}. The rest of the window keeps the theme in use",
        editor.label
      )))
      .child(
        panel(p)
          .id("theme-sample")
          .role(Role::Image)
          .aria_label("Sample of the theme, with a graph, a table, buttons and notices")
          .bg(p.ground)
          .gap(ui::gap::GROUP)
          .p(ui::gap::GROUP)
          .text_color(p.text)
          .child(graph)
          .child(table)
          .child(controls)
          .child(notice)
          .child(list)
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

/// How far the color with this key must stand out, and from which others.
fn rule(key: &str) -> (f32, &'static [&'static str]) {
  match key {
    "inactive_fg" | "main_fg" | "mako_accent_ink" | "title" => (4.5, &["main_bg", "mako_ground", "selected_bg"]),
    "mako_on_accent" => (4.5, &["hi_fg"]),
    "mako_bad" | "mako_good" | "mako_warn" => (4.5, &["main_bg", "mako_ground"]),
    "cpu_box" | "hi_fg" => (3.0, &["main_bg", "mako_ground"]),
    gem if GEM_NAMES.contains(&gem) => (3.0, &["main_bg", "mako_ground"]),
    _ => (0.0, &[]),
  }
}

/// The palette of the sample, from the color of each key.
fn sampled(color: impl Fn(&'static str) -> Rgba, face: Face) -> Palette {
  Palette {
    accent: color("hi_fg"),
    accent_ink: color("mako_accent_ink"),
    bad: color("mako_bad"),
    face,
    gems: GEM_NAMES.map(&color),
    good: color("mako_good"),
    grid: color("div_line"),
    ground: color("mako_ground"),
    is_file: true,
    line: color("cpu_box"),
    muted: color("inactive_fg"),
    on_accent: color("mako_on_accent"),
    panel: color("main_bg"),
    shadow: color("mako_shadow"),
    strong: color("title"),
    text: color("main_fg"),
    warn: color("mako_warn"),
    wash: color("selected_bg"),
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
      for (key, _) in Palette::dark().colors() {
        let (need, on) = rule(key);
        let is_mark = ["cpu_box", "hi_fg"].contains(&key) || GEM_NAMES.contains(&key);
        let expected: f32 = if is_mark { 3.0 } else { 4.5 };
        for _ in on {
          totals[usize::from(expected == 4.5)] += 1;
          assert!(fails(expected.next_down(), need));
          assert!(!fails(expected, need));
          assert!(!fails(expected.next_up(), need));
        }
      }
      assert_eq!(totals, [20, 19]);
      assert_eq!(rule("mako_on_accent"), (4.5, &["hi_fg"][..]));
    }
  }

  mod sampled {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_each_color_to_the_field_of_its_key() {
      let color = |key: &str| {
        let shade = key
          .bytes()
          .fold(0, |shade, byte| (shade * 31 + u32::from(byte)) % 0xff_ff_ff);
        rgb(shade)
      };
      for (key, shown) in sampled(color, Face::default()).colors() {
        assert_eq!(hex(shown), hex(color(key)), "{key}");
      }
    }
  }
}
