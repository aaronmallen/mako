pub mod drawings;
pub mod full;
pub mod paint;

use std::{
  panic::{AssertUnwindSafe, catch_unwind},
  time::Duration,
};

use merman::{
  CancelReason, DrawListRequest, MermaidConfig, OperationControl, RenderError, Renderer,
  draw_list::{DrawBox, DrawGroup},
  svg::{RenderResourcePolicy, ResourceLimitId, TextStyle},
};

const BYTES: usize = 50_000;
const DEADLINE: Duration = Duration::from_secs(if cfg!(test) { 120 } else { 2 });
const DEPTH: usize = 32;
/// Beyond this point f32 coordinates lose steps of 1/64 pixel.
pub const EXTENT: f32 = 262_144.;
const ITEMS: usize = 2_000;
const SHAPES: usize = 5_000;
pub const STACK: usize = 8 << 20;
const WORK: usize = 125_000;

#[derive(Debug)]
pub struct Diagram {
  pub bounds: DrawBox,
  pub description: Option<String>,
  pub groups: Vec<DrawGroup>,
  pub kind: Kind,
  pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
  Cancelled,
  Empty,
  Failed,
  Part,
  Source(Option<usize>),
  TooLarge,
  TooLong,
  TooMany,
  Unknown(String),
  Unsupported(String),
}

impl Error {
  pub fn reason(&self) -> String {
    let name = |word: &str| {
      let mut chars = word
        .chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'));
      let mut short = chars.by_ref().take(24).collect::<String>();
      if chars.next().is_some() {
        short.push('…');
      }
      short
    };
    match self {
      Self::Cancelled | Self::Failed => "Mako failed to draw this diagram.".into(),
      Self::Empty => "This diagram is empty.".into(),
      Self::Part => "This diagram has a part that Mako does not draw, such as an icon or HTML in a label.".into(),
      Self::Source(None) => "Mako cannot read this diagram.".into(),
      Self::Source(Some(line)) => format!("Mako cannot read this diagram. Look at line {line}."),
      Self::TooLarge => "This diagram is too large for Mako to draw.".into(),
      Self::TooLong => "This diagram took more than 2 seconds, so Mako stopped drawing it.".into(),
      Self::TooMany => "This note has more diagrams than Mako can draw.".into(),
      Self::Unknown(word) => format!("Mako does not know the diagram type “{}”.", name(word)),
      Self::Unsupported(word) => format!(
        "Mako does not draw {} diagrams. It draws flowchart, sequence, state, class and ER.",
        name(word)
      ),
    }
  }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
  Class,
  Er,
  Flowchart,
  Sequence,
  State,
}

impl Kind {
  pub fn label(self) -> &'static str {
    match self {
      Self::Class => "Class diagram",
      Self::Er => "ER diagram",
      Self::Flowchart => "Flowchart",
      Self::Sequence => "Sequence diagram",
      Self::State => "State diagram",
    }
  }
}

pub struct Style {
  pub fill: u32,
  pub font: String,
  pub line: u32,
  pub size: f32,
  pub text: u32,
}

pub fn read(
  source: &str,
  style: &Style,
  measure: impl Fn(&str, &TextStyle) -> Option<f64> + Send + Sync + 'static,
  control: OperationControl,
) -> Result<Diagram, Error> {
  if source.len() > BYTES {
    return Err(Error::TooLarge);
  }
  control.set_deadline(DEADLINE);
  catch_unwind(AssertUnwindSafe(|| {
    let (body, title) = clean(source)?;
    let word = body
      .trim_start()
      .split([' ', '\n', '\t', ';'])
      .next()
      .unwrap_or_default();
    let kind = match word {
      "" => return Err(Error::Empty),
      "flowchart" | "graph" => Kind::Flowchart,
      "classDiagram" | "classDiagram-v2" => Kind::Class,
      "erDiagram" => Kind::Er,
      "sequenceDiagram" => Kind::Sequence,
      "stateDiagram" | "stateDiagram-v2" => Kind::State,
      _ if other(word) => return Err(Error::Unsupported(word.to_owned())),
      _ => return Err(Error::Unknown(word.into())),
    };
    let mut config = serde_json::json!({
      "look": "classic", "theme": "default", "htmlLabels": false,
      "fontFamily": style.font,
      "themeVariables": {
        "fontFamily": style.font, "fontSize": format!("{}px", style.size),
        "primaryColor": format!("#{:06x}", style.fill),
        "primaryTextColor": format!("#{:06x}", style.text),
        "primaryBorderColor": format!("#{:06x}", style.line),
        // Colors that `paint` swaps for those of the theme, by what they are for.
        "activationBkgColor": "#ececff", "activationBorderColor": "#9370db",
        "compositeBackground": "#ffffde", "compositeTitleBackground": "#ffffde",
        "noteBkgColor": "#ececff", "noteBorderColor": "#9370db",
        "rowEven": "#ffffde", "rowOdd": "#ececff"
      }
    });
    if kind == Kind::Sequence {
      // The label of a frame has one width for every word, and Mermaid does not measure it.
      let words = ["alt", "break", "critical", "loop", "opt", "par", "par_over"];
      let words = words
        .into_iter()
        .filter(|word| body.lines().any(|line| line.trim_start().starts_with(word)));
      let label = TextStyle {
        font_family: Some(style.font.clone()),
        font_size: style.size.into(),
        ..TextStyle::default()
      };
      let widest = words.filter_map(|word| measure(word, &label)).fold(0., f64::max);
      config["sequence"] = serde_json::json!({ "labelBoxHeight": 24, "labelBoxWidth": (widest + 20.).max(50.) });
    } else {
      config["layout"] = "shoal".into();
    }
    let renderer = Renderer::builder()
      .with_site_config(MermaidConfig::from_value(config))
      .build()
      .map_err(|_| Error::Failed)?;
    let mut request = DrawListRequest::default().with_expand_markers(true);
    request.environment = request
      .environment
      .with_resource_policy(limits()?)
      .with_line_width_measurer(measure);
    let list = renderer
      .render_draw_list_with(&body, request, control)
      .map_err(|error| {
        // Diagnostics can quote private notes. Only the stable code belongs in the log.
        if let RenderError::Parse(problem) = &error {
          log::debug!("Mermaid: {}", problem.terminal_diagnostic_details().code);
        }
        match error {
          RenderError::Cancelled(stop) => stopped(stop.reason),
          RenderError::ResourceLimitExceeded(_) => Error::TooLarge,
          RenderError::Parse(problem) if problem.is_resource_limit() => Error::TooLarge,
          RenderError::Parse(problem) => Error::Source(
            problem
              .terminal_diagnostic_details()
              .span
              .map(|span| 1 + body.as_bytes().iter().take(span.start).filter(|&&b| b == b'\n').count()),
          ),
          RenderError::Svg(_) | RenderError::UnsupportedTarget(_) => Error::Part,
          _ => Error::Failed,
        }
      })?;
    let bounds = list.viewport().view_box;
    if !(bounds.width > 0. && bounds.height > 0.) {
      return Err(Error::Failed);
    }
    check_shapes(list.groups().iter().map(|group| group.items.len()).sum())?;
    // DrawList checks finite geometry on projection. Keep no interaction metadata.
    let mut groups = list.groups().to_vec();
    for group in &mut groups {
      group.interaction = None;
    }
    Ok(Diagram {
      bounds,
      description: list.metadata().description.clone(),
      groups,
      kind,
      title: list.metadata().title.clone().or(title),
    })
  }))
  .unwrap_or(Err(Error::Failed))
}

fn check_shapes(count: usize) -> Result<(), Error> {
  if count > SHAPES { Err(Error::TooLarge) } else { Ok(()) }
}

fn clean(source: &str) -> Result<(String, Option<String>), Error> {
  let mut title = None;
  let mut body = String::new();
  let mut lines = source.lines().peekable();
  while lines.next_if(|line| line.trim().is_empty()).is_some() {
    body.push('\n');
  }
  if lines.next_if(|line| line.trim() == "---").is_some() {
    body.push('\n');
    loop {
      let line = lines.next().ok_or(Error::Source(Some(1)))?;
      body.push('\n');
      if line.trim() == "---" {
        break;
      }
      if let Some(value) = line.strip_prefix("title:") {
        title = Some(value.trim().trim_matches(['"', '\'']).to_owned());
      }
    }
  }
  let mut directive = false;
  for line in lines {
    let start = line.trim_start();
    if directive || start.starts_with("%%{") {
      directive = !start.ends_with("}%%");
      body.push('\n');
      continue;
    }
    if start.starts_with("%%") || start.starts_with("click ") {
      body.push('\n');
      continue;
    }
    let lower = line.to_ascii_lowercase();
    if [
      "%%{",
      "img:",
      "href=",
      "url(",
      "@import",
      "fa:",
      "font-",
      "fontfamily",
      "fontsize",
      "themecss",
    ]
    .iter()
    .any(|key| lower.contains(key))
    {
      return Err(Error::Part);
    }
    body.push_str(line);
    if body.len() < BYTES {
      body.push('\n');
    }
  }
  if directive {
    return Err(Error::Source(None));
  }
  Ok((body, title))
}

fn limits() -> Result<RenderResourcePolicy, Error> {
  let mut policy = RenderResourcePolicy::constrained();
  for (id, limit) in [
    (ResourceLimitId::MaxSourceBytes, BYTES),
    (ResourceLimitId::MaxModelItems, ITEMS),
    (ResourceLimitId::MaxModelNestingDepth, DEPTH),
    (ResourceLimitId::MaxLayoutWorkUnits, WORK),
  ] {
    policy.apply_limit(id, limit).map_err(|_| Error::Failed)?;
  }
  Ok(policy)
}

fn other(word: &str) -> bool {
  matches!(word, "block" | "sankey-beta")
    || merman::model::family::diagram_family_identities()
      .any(|(_, variant)| variant.headers.iter().any(|header| header.label == word))
}

fn stopped(reason: CancelReason) -> Error {
  match reason {
    CancelReason::DeadlineExceeded => Error::TooLong,
    CancelReason::Requested => Error::Cancelled,
  }
}

#[cfg(test)]
mod tests {
  use std::{
    sync::{
      Arc,
      atomic::{AtomicBool, Ordering},
    },
    time::Instant,
  };

  use super::*;

  const FLOW: &str = "flowchart LR\nA[router] --> B[server]";

  fn draw(source: &str) -> Result<Diagram, Error> {
    read(source, &style(), width, OperationControl::new())
  }

  /// Draws while this happens in the middle of a measurement, and then draws in full on the same thread.
  fn interrupt(control: OperationControl, event: impl Fn() + Send + Sync + 'static) -> Error {
    let worker = std::thread::Builder::new().stack_size(STACK).spawn(move || {
      let measure = move |text: &str, style: &TextStyle| {
        event();
        width(text, style)
      };
      let result = read(FLOW, &style(), measure, control);
      draw(FLOW).unwrap();
      result.unwrap_err()
    });
    worker.unwrap().join().unwrap()
  }

  fn style() -> Style {
    Style {
      fill: 0x123456,
      font: "Figtree".into(),
      line: 0xabcdef,
      size: 16.,
      text: 0xffffff,
    }
  }

  fn width(text: &str, _: &TextStyle) -> Option<f64> {
    Some(text.chars().count() as f64 * 8.)
  }

  mod error {
    use super::*;

    mod reason {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_explains_each_failure_without_quoting_library_errors() {
        for (error, words) in [
          (Error::Empty, "This diagram is empty."),
          (Error::Failed, "Mako failed to draw this diagram."),
          (
            Error::Part,
            "This diagram has a part that Mako does not draw, such as an icon or HTML in a label.",
          ),
          (Error::Source(None), "Mako cannot read this diagram."),
          (Error::Source(Some(4)), "Mako cannot read this diagram. Look at line 4."),
          (Error::TooLarge, "This diagram is too large for Mako to draw."),
          (
            Error::TooLong,
            "This diagram took more than 2 seconds, so Mako stopped drawing it.",
          ),
          (Error::TooMany, "This note has more diagrams than Mako can draw."),
          (
            Error::Unknown("abc\u{0001}defghijklmnopqrstuvwxyz".into()),
            "Mako does not know the diagram type “abcdefghijklmnopqrstuvwx…”.",
          ),
          (
            Error::Unsupported("gantt".into()),
            "Mako does not draw gantt diagrams. It draws flowchart, sequence, state, class and ER.",
          ),
        ] {
          assert_eq!(error.reason(), words);
        }
      }
    }
  }

  mod read {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_cancels_during_measurement() {
      let control = OperationControl::new();
      let stop = control.clone();
      assert_eq!(interrupt(control, move || stop.cancel()), Error::Cancelled);
    }

    #[test]
    fn it_catches_a_panic_and_draws_again() {
      assert_eq!(
        read(FLOW, &style(), |_, _| panic!("no font"), OperationControl::new()).unwrap_err(),
        Error::Failed
      );
      draw(FLOW).unwrap();
    }

    #[test]
    fn it_draws_the_five_families() {
      for (kind, source) in [
        (Kind::Class, "classDiagram\nrouter --> server"),
        (Kind::Er, "erDiagram\nrouter ||--o{ server : owns"),
        (Kind::Flowchart, "flowchart LR\nA[router<br/>box] --> B[server]"),
        (Kind::Sequence, "sequenceDiagram\nrouter->>server: ping"),
        (Kind::State, "stateDiagram-v2\nrouter --> server"),
      ] {
        let diagram = draw(source).unwrap_or_else(|error| panic!("{source}: {error:?}"));
        assert_eq!(diagram.kind, kind);
        assert!(diagram.bounds.width > 0. && diagram.bounds.height > 0.);
        let words = format!("{:?}", diagram.groups);
        assert!(words.contains("router") && words.contains("server"));
      }
    }

    #[test]
    fn it_expires_during_measurement() {
      let (begun, is_late) = (Instant::now(), Arc::new(AtomicBool::new(false)));
      let late = is_late.clone();
      let clock = move || {
        begun
          + if late.load(Ordering::SeqCst) {
            DEADLINE
          } else {
            Duration::ZERO
          }
      };
      let control = OperationControl::with_test_clock(Arc::new(clock));
      let pass = move || is_late.store(true, Ordering::SeqCst);
      assert_eq!(interrupt(control, pass), Error::TooLong);
    }

    #[test]
    fn it_handles_hostile_notes() {
      std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(|| {
          let nodes = (0..10000).map(|i| format!("n{i}\n")).collect::<String>();
          for source in [
            format!("flowchart LR\n{}", &nodes[..BYTES - 13]),
            format!("flowchart LR\n{}", "A-->B\n".repeat(5000)),
            format!(
              "flowchart LR\n{}A\n{}",
              "subgraph g\n".repeat(1000),
              "end\n".repeat(1000)
            ),
            format!("flowchart LR\nA[{}]", "a".repeat(40000)),
            format!("sequenceDiagram\n{}", "A->>B: x\n".repeat(10000)),
            "stateDiagram-v2\nstate A {\nstate A\n}".into(),
            format!("classDiagram\nclass A {{\n{}}}", "+x\n".repeat(5000)),
            "flowchart LR\nA-->B\nstyle A stroke-width:1e300px,font-size:-10px\nstyle B stroke-width:NaN".into(),
            "flowchart LR\nA[a\u{1}b\u{202e}cz\u{2069}]".into(),
          ] {
            assert!(!matches!(draw(&source), Err(Error::Failed)));
          }
          for cut in [1, 5, 14, 17, 23, 26, 29] {
            assert!(!matches!(draw(&FLOW[..cut]), Err(Error::Failed)));
          }
        })
        .unwrap()
        .join()
        .unwrap();
    }

    #[test]
    fn it_keeps_accessible_words_and_drops_links() {
      let diagram =
        draw("flowchart LR\naccTitle: Home\naccDescr: The lab\nA-->B\nclick A \"https://example.org\"").unwrap();
      assert_eq!(diagram.title.as_deref(), Some("Home"));
      assert_eq!(diagram.description.as_deref(), Some("The lab"));
      assert!(diagram.groups.iter().all(|group| group.interaction.is_none()));
    }

    #[test]
    fn it_keeps_the_hosts_settings() {
      let baseline = draw(FLOW).unwrap();
      let settings = "theme: dark\n  fontFamily: Other\n  fontSize: 1000\n  layout: elk\n  maxEdges: 1";
      let diagram = draw(&format!("---\ntitle: Home\nconfig:\n  {settings}\n---\n{FLOW}")).unwrap();
      assert_eq!(diagram.title.as_deref(), Some("Home"));
      assert_eq!(diagram.groups, baseline.groups);
      let init = r#"%%{init: {"theme":"dark","fontFamily":"Other","fontSize":1000,"layout":"elk","maxEdges":1}}%%"#;
      assert_eq!(draw(&format!("{init}\n{FLOW}")).unwrap().groups, baseline.groups);
      assert_eq!(
        draw(&format!("{FLOW}\nclassDef default font-family:Other,font-size:99px")).unwrap_err(),
        Error::Part
      );
    }

    #[test]
    fn it_never_loads_a_reference() {
      let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
      listener.set_nonblocking(true).unwrap();
      let file = tempfile::NamedTempFile::new().unwrap();
      std::fs::write(file.path(), "secret content").unwrap();
      for target in [
        format!("http://{}", listener.local_addr().unwrap()),
        format!("file://{}", file.path().display()),
        file.path().display().to_string(),
      ] {
        for line in [
          format!("A@{{ img: \"{target}\" }}"),
          format!("style A fill:url({target})"),
          format!("classDef default font-family:url({target})"),
        ] {
          assert_eq!(draw(&format!("{FLOW}\n{line}")).unwrap_err(), Error::Part);
        }
        let diagram = draw(&format!("{FLOW}\nclick A \"{target}\"")).unwrap();
        assert!(!format!("{diagram:?}").contains("secret content"));
      }
      assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn it_observes_the_size_and_depth_limits() {
      assert_eq!(check_shapes(SHAPES + 1), Err(Error::TooLarge));
      assert!(limits().unwrap().check_layout_work_units(WORK + 1).is_err());
      assert_eq!(draw(&" ".repeat(BYTES + 1)).unwrap_err(), Error::TooLarge);
      let nested = |depth: usize| {
        format!(
          "flowchart LR\n{}A\n{}",
          (0..depth).map(|i| format!("subgraph g{i}\n")).collect::<String>(),
          "end\n".repeat(depth)
        )
      };
      std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
          draw(&nested(DEPTH)).unwrap();
          assert_eq!(draw(&nested(DEPTH + 1)).unwrap_err(), Error::TooLarge);
        })
        .unwrap()
        .join()
        .unwrap();
      let nodes = (0..=ITEMS).map(|i| format!("n{i}\n")).collect::<String>();
      assert_eq!(draw(&format!("flowchart LR\n{nodes}")).unwrap_err(), Error::TooLarge);
    }

    #[test]
    fn it_tells_unsupported_from_unknown_and_empty() {
      assert_eq!(draw("  ").unwrap_err(), Error::Empty);
      assert_eq!(draw("what").unwrap_err(), Error::Unknown("what".into()));
      assert_eq!(draw("pie\n\"used\": 50").unwrap_err(), Error::Unsupported("pie".into()));
      assert!(matches!(draw("flowchart LR\nA["), Err(Error::Source(_))));
    }
  }
}
