use std::{
  cell::Cell,
  collections::HashMap,
  panic::{AssertUnwindSafe, catch_unwind},
  rc::Rc,
  sync::Arc,
  thread,
  time::Duration,
};

use gpui_kit::{
  App, AvailableSpace, Bounds, Context, Element, ElementId, FocusHandle, Font, FontStyle, FontWeight, GlobalElementId,
  InspectorElementId, LayoutId, Pixels, Style, TextSystem, Window, WindowTextSystem, point, px, size,
};
use merman::{OperationControl, svg::TextStyle};
use tokio::sync::oneshot;

use super::{
  Error, STACK,
  paint::{Drawing, shape},
};
use crate::{
  app::Mako,
  fonts::Fonts,
  markdown::Document,
  palette::{Palette, hex},
};

const COUNT: usize = 100;
const SHAPES: usize = 20_000;

type Answer = Result<Arc<Drawing>, Error>;

#[derive(Default)]
pub struct Drawings {
  cache: HashMap<Arc<str>, Answer>,
  document: Option<Arc<Document>>,
  entries: Vec<Answer>,
  pub focus: Vec<FocusHandle>,
  pub full: Option<super::full::Full>,
  old: HashMap<Arc<str>, Answer>,
  running: Option<OperationControl>,
  pub scales: Vec<Rc<Cell<f32>>>,
  shapes: usize,
  sources: Vec<Arc<str>>,
  style: Option<(gpui_kit::SharedString, f32, [gpui_kit::Rgba; 9])>,
  turn: u64,
  pub waiting: bool,
}

impl Drawings {
  pub fn get(&self, index: usize) -> Option<&Answer> {
    if index >= COUNT {
      return Some(&Err(Error::TooMany));
    }
    self
      .entries
      .get(index)
      .or_else(|| self.old.get(self.sources.get(index)?))
  }

  pub fn sync(
    &mut self,
    document: Option<Arc<Document>>,
    palette: Palette,
    fonts: &Fonts,
    scale: f32,
    cx: &mut Context<Mako>,
  ) {
    if document.is_none() && self.document.is_none() && self.full.is_none() && self.sources.is_empty() {
      return;
    }
    let p = palette;
    let family =
      if p.face.custom { fonts.name.clone() } else { None }.unwrap_or_else(|| crate::widget::TEXT_FONT.into());
    let style = (
      family,
      scale,
      [
        p.accent, p.grid, p.ground, p.line, p.muted, p.panel, p.strong, p.text, p.wash,
      ],
    );
    let changed = self.style.as_ref() != Some(&style);
    if changed
      || !match (&document, &self.document) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
      }
    {
      let mut sources = document.as_ref().map(|doc| doc.diagrams()).unwrap_or_default();
      // An open diagram outlives its file and still follows the theme.
      if let Some(full) = &self.full
        && !sources.contains(&full.source)
      {
        sources.push(full.source.clone());
      }
      self.document = document;
      if changed || sources != self.sources {
        if let Some(control) = self.running.take() {
          control.cancel();
        }
        self.turn += 1;
        self.waiting = false;
        self.shapes = 0;
        self.entries.clear();
        self.sources = sources;
        let count = self.sources.len().min(COUNT);
        self
          .focus
          .resize_with(count, || cx.focus_handle().tab_index(0).tab_stop(true));
        self.scales.resize_with(count, || Rc::new(Cell::new(1.)));
        self
          .cache
          .retain(|source, _| self.sources.iter().take(COUNT).any(|s| s == source));
        self
          .old
          .retain(|source, _| self.sources.iter().take(COUNT).any(|s| s == source));
        if changed {
          self.style = Some(style);
          self.old.extend(self.cache.drain().filter(|(_, answer)| answer.is_ok()));
        }
      }
    }
    if self.running.is_some() {
      return;
    }
    while let Some(source) = self.sources.get(self.entries.len()).cloned() {
      if self.entries.len() >= COUNT || self.shapes >= SHAPES {
        self.entries.push(Err(Error::TooMany));
        continue;
      }
      if let Some(answer) = self.cache.get(&source) {
        if let (Some(full), Ok(drawing)) = (&mut self.full, answer)
          && source == full.source
        {
          full.drawing = drawing.clone();
        }
        if let Ok(drawing) = answer {
          self.shapes += drawing.count;
        }
        self.entries.push(if self.shapes > SHAPES {
          Err(Error::TooMany)
        } else {
          answer.clone()
        });
        continue;
      }
      let system = cx.text_system().clone();
      let control = OperationControl::new();
      self.running = Some(control.clone());
      let (send, receive) = oneshot::channel();
      let text = source.clone();
      let font = fonts.text_font(p.face.custom);
      let _worker = thread::Builder::new().stack_size(STACK).spawn(move || {
        let answer = catch_unwind(AssertUnwindSafe(|| draw(&text, palette, font, scale, system, control)))
          .unwrap_or(Err(Error::Failed));
        let _ = send.send(answer);
      });
      let turn = self.turn;
      if !self.waiting {
        let timer = cx.background_executor().timer(Duration::from_millis(300));
        cx.spawn(async move |this, cx| {
          timer.await;
          let _ = this.update(cx, |this, cx| {
            let drawings = &mut this.docs.notes.drawings;
            if drawings.turn == turn && drawings.running.is_some() {
              drawings.waiting = true;
              cx.notify();
            }
          });
        })
        .detach();
      }
      cx.spawn(async move |this, cx| {
        let answer = receive.await.unwrap_or(Err(Error::Failed));
        let _ = this.update(cx, |this, cx| {
          let drawings = &mut this.docs.notes.drawings;
          if drawings.turn == turn {
            drawings.running = None;
            drawings.old.remove(&source);
            drawings.cache.insert(source, answer);
            cx.notify();
          }
        });
      })
      .detach();
      return;
    }
    self.old.clear();
  }
}

impl Drop for Drawings {
  fn drop(&mut self) {
    if let Some(control) = self.running.take() {
      control.cancel();
    }
  }
}

pub struct Picture(pub Arc<Drawing>, pub Rc<Cell<f32>>);

impl Element for Picture {
  type PrepaintState = ();
  type RequestLayoutState = ();

  fn id(&self) -> Option<ElementId> {
    None
  }

  fn paint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    _: &mut (),
    _: &mut (),
    window: &mut Window,
    _: &mut App,
  ) {
    let scale = self.0.fit(bounds.size);
    if self.1.replace(scale) != scale {
      window.refresh();
    }
    let offset = (bounds.size.width - self.0.size.width * scale) / 2.;
    self.0.paint(bounds.origin + point(offset, px(0.)), scale, window);
  }

  fn prepaint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    _: Bounds<Pixels>,
    _: &mut (),
    _: &mut Window,
    _: &mut App,
  ) {
  }

  fn request_layout(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    window: &mut Window,
    _: &mut App,
  ) -> (LayoutId, ()) {
    let drawing = self.0.clone();
    let layout = window.request_measured_layout(Style::default(), move |known, space, _, _| {
      let width = known.width.unwrap_or(match space.width {
        AvailableSpace::Definite(w) => w,
        AvailableSpace::MinContent => px(0.),
        AvailableSpace::MaxContent => drawing.size.width,
      });
      let scale = drawing.fit(size(width, px(608.)));
      size(width, drawing.size.height * scale)
    });
    (layout, ())
  }

  fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
    None
  }
}

fn draw(
  source: &str,
  palette: Palette,
  font: Font,
  scale: f32,
  system: Arc<TextSystem>,
  control: OperationControl,
) -> Result<Arc<Drawing>, Error> {
  // Scale the whole layout together, including families with fixed label sizes.
  let size = 16.;
  let options = super::Style {
    fill: hex(palette.panel),
    font: font.family.to_string(),
    line: hex(palette.line),
    size,
    text: hex(palette.text),
  };
  let measure_font = font.clone();
  let measure_system = system.clone();
  let measure = move |text: &str, style: &TextStyle| {
    let system = WindowTextSystem::new(measure_system.clone());
    let mut font = measure_font.clone();
    font.weight = weight(style.font_weight.as_deref());
    if matches!(style.font_style.as_deref(), Some("italic" | "oblique")) {
      font.style = FontStyle::Italic;
    }
    Some(f64::from(f32::from(
      shape(&system, text, font, style.font_size as f32).width,
    )))
  };
  let diagram = super::read(source, &options, measure, control.clone())?;
  if control.is_cancelled() {
    return Err(Error::Cancelled);
  }
  Drawing::build(diagram, palette, font, scale, &WindowTextSystem::new(system)).map(Arc::new)
}

/// The weight that a label asks for, in the words of CSS.
fn weight(asked: Option<&str>) -> FontWeight {
  match asked {
    Some("bold" | "bolder") => FontWeight::BOLD,
    asked => asked
      .and_then(|weight| weight.parse().ok())
      .map_or(FontWeight::NORMAL, FontWeight),
  }
}

#[cfg(test)]
impl Drawings {
  /// Whether this many diagrams have their answer in the look that shows now.
  pub fn is_done(&self, count: usize) -> bool {
    self.running.is_none() && self.entries.len() == count
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod weight {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_reads_words_and_numbers() {
      assert_eq!(weight(None), FontWeight::NORMAL);
      assert_eq!(weight(Some("normal")), FontWeight::NORMAL);
      assert_eq!(weight(Some("bolder")), FontWeight::BOLD);
      assert_eq!(weight(Some("600")), FontWeight::SEMIBOLD);
    }
  }
}
