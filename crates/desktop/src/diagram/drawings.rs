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
  App, AvailableSpace, Bounds, Context, Element, ElementId, FocusHandle, Font, GlobalElementId, InspectorElementId,
  LayoutId, Pixels, Style, TextSystem, Window, WindowTextSystem, point, px, size,
};
use merman::OperationControl;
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
  dark: bool,
  document: Option<Arc<Document>>,
  entries: Vec<Answer>,
  pub focus: Vec<FocusHandle>,
  pub full: Option<super::full::Full>,
  old: HashMap<Arc<str>, Answer>,
  running: Option<OperationControl>,
  pub scales: Vec<Rc<Cell<f32>>>,
  shapes: usize,
  sources: Vec<Arc<str>>,
  turn: u64,
  pub waiting: bool,
}

impl Drawings {
  pub fn get(&self, index: usize) -> Option<&Answer> {
    self
      .entries
      .get(index)
      .or_else(|| self.old.get(self.sources.get(index)?))
  }

  pub fn sync(&mut self, document: Option<Arc<Document>>, palette: Palette, cx: &mut Context<Mako>) {
    let dark = palette.is_dark();
    if self.dark != dark
      || !match (&document, &self.document) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
      }
    {
      let sources = document.as_ref().map(|doc| doc.diagrams()).unwrap_or_default();
      self.document = document;
      if self.dark != dark || sources != self.sources {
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
        if self.dark != dark {
          self.dark = dark;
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
      let _worker = thread::Builder::new().stack_size(STACK).spawn(move || {
        let answer =
          catch_unwind(AssertUnwindSafe(|| draw(&text, dark, system, control))).unwrap_or(Err(Error::Failed));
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

fn draw(source: &str, dark: bool, system: Arc<TextSystem>, control: OperationControl) -> Result<Arc<Drawing>, Error> {
  let (palette, font, size) = style(dark);
  let options = super::Style {
    fill: hex(palette.panel),
    font: font.family.to_string(),
    line: hex(palette.line),
    size,
    text: hex(palette.text),
  };
  let measure_font = font.clone();
  let measure_system = system.clone();
  let measure = move |text: &str| {
    let system = WindowTextSystem::new(measure_system.clone());
    Some(f64::from(f32::from(
      shape(&system, text, measure_font.clone(), size).width,
    )))
  };
  let diagram = super::read(source, &options, measure, control.clone())?;
  if control.is_cancelled() {
    return Err(Error::Cancelled);
  }
  Drawing::build(diagram, palette, font, &WindowTextSystem::new(system)).map(Arc::new)
}

fn style(dark: bool) -> (Palette, Font, f32) {
  (Palette::own(dark), Fonts::default().text_font(false), 20.)
}
