//! The bars that show how far something is scrolled.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
  Along, AnyElement, App, Axis, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId,
  InteractiveElement, IntoElement, LayoutId, ParentElement, Pixels, Point, Position, RenderOnce, ScrollEvent,
  ScrollHandle, Size, Stateful, StatefulInteractiveElement, Style, Styled, TestSupportExt, Window,
  base::{
    Scrollbar, ScrollbarHandle, ScrollbarMode, ScrollbarStyles, ScrollbarTheme, Theme, input::EditorScrollbarRenderer,
  },
  div,
  prelude::FluentBuilder,
  px,
};

use crate::{palette::Palette, ui};

/// The space around the block at rest.
const INSET: f32 = 3.0;
/// The space around the block while somebody drags it.
const INSET_HELD: f32 = 1.0;
/// The least length of the block with the space at both of its ends.
const SHORTEST: f32 = 48.0 + 2.0 * INSET;
/// The room that a bar takes.
pub const WIDTH: f32 = 16.0;

/// Something wide with a bar under it while not all of it fits.
#[derive(IntoElement)]
pub struct Across {
  area: Stateful<Div>,
  fill: bool,
  foot: bool,
  handle: Option<ScrollHandle>,
  id: ElementId,
}

impl Across {
  pub fn new(id: impl Into<ElementId>, area: Stateful<Div>) -> Self {
    Self {
      area,
      fill: false,
      foot: false,
      handle: None,
      id: id.into(),
    }
  }

  /// Let the table grow with the other boxes of its row.
  pub fn fill(mut self) -> Self {
    self.fill = true;
    self
  }

  /// Keeps the bar and the cut edge of the table clear of the round corners at the foot of a section.
  pub fn foot(mut self) -> Self {
    self.foot = true;
    self
  }

  /// Scrolls by this handle instead of one of its own.
  pub fn track(mut self, handle: &ScrollHandle) -> Self {
    self.handle = Some(handle.clone());
    self
  }
}

impl RenderOnce for Across {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let handle = self.handle.unwrap_or_else(|| {
      let own = window.use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::new());
      own.read(cx).clone()
    });
    let is_cut = handle.max_offset().x > px(0.0);
    let bar = px(if is_cut { WIDTH } else { 0.0 });
    let room = if self.foot && is_cut { ui::corner::SECTION } else { bar };
    div()
      .flex()
      .flex_col()
      .min_w(px(0.0))
      .when(self.fill, |table| table.flex_1().min_h(px(0.0)))
      .child(
        self
          .area
          .overflow_x_scroll()
          .restrict_scroll_to_axis()
          .track_scroll(&handle)
          .test_support(),
      )
      .child(
        div()
          .flex_none()
          .h(room)
          .when(self.foot, |foot| foot.px(ui::gap::EDGE))
          .child(
            div()
              .h(bar)
              .relative()
              .child(Bar::new(self.id, Axis::Horizontal, handle)),
          ),
      )
  }
}

/// A bar in the room of its parent. It is there only while something does not fit.
struct Bar<H> {
  axis: Axis,
  handle: H,
  id: ElementId,
}

impl<H: ScrollbarHandle + Clone> Bar<H> {
  fn new(id: impl Into<ElementId>, axis: Axis, handle: H) -> Self {
    Self {
      axis,
      handle,
      id: id.into(),
    }
  }
}

impl<H: ScrollbarHandle + Clone> Element for Bar<H> {
  type PrepaintState = Option<AnyElement>;
  type RequestLayoutState = ();

  fn id(&self) -> Option<ElementId> {
    Some(ElementId::from((self.id.clone(), "bar")))
  }

  fn paint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    _: Bounds<Pixels>,
    (): &mut Self::RequestLayoutState,
    bar: &mut Self::PrepaintState,
    window: &mut Window,
    cx: &mut App,
  ) {
    if let Some(bar) = bar {
      bar.paint(window, cx);
    }
  }

  fn prepaint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    (): &mut Self::RequestLayoutState,
    window: &mut Window,
    cx: &mut App,
  ) -> Self::PrepaintState {
    if extent(&self.handle, self.axis) <= px(0.0) {
      // The bar that goes away here would not hear that the button is up. It forgets a drag by itself, but a list does
      // not, and it holds its height until then.
      self.handle.end_drag();
    }
    let is_cut = extent(&self.handle, self.axis) > px(0.0);
    let has_room = bounds.size.along(self.axis.invert()) > px(0.0);
    if is_cut != has_room && self.axis == Axis::Horizontal {
      // The room under a table was laid out for the width that it had before.
      window.request_animation_frame();
    }
    if !is_cut || !has_room {
      return None;
    }
    let is_held = window.use_keyed_state("is held", cx, |_, _| Rc::new(Cell::new(false)));
    let handle = Steady {
      axis: self.axis,
      handle: self.handle.clone(),
      is_held: is_held.read(cx).clone(),
    };
    let bar = Scrollbar::new(&handle).axis(self.axis).viewport_bounds(bounds);
    let mut bar = div()
      .id(self.id.clone())
      .relative()
      .size_full()
      .child(bar)
      .test_support()
      .into_any_element();
    bar.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
    Some(bar)
  }

  fn request_layout(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    window: &mut Window,
    cx: &mut App,
  ) -> (LayoutId, Self::RequestLayoutState) {
    let style = Style {
      position: Position::Absolute,
      size: Size::full(),
      ..Style::default()
    };
    (window.request_layout(style, [], cx), ())
  }

  fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
    None
  }
}

/// A handle that stays where it is when somebody takes hold of the block. The block gets wider then, and the bar counts
/// the change of the space before it as a move, which is many rows in a long list.
#[derive(Clone)]
struct Steady<H> {
  axis: Axis,
  handle: H,
  is_held: Rc<Cell<bool>>,
}

impl<H: ScrollbarHandle> ScrollbarHandle for Steady<H> {
  fn content_size(&self) -> Size<Pixels> {
    self.handle.content_size()
  }

  fn end_drag(&self) {
    self.is_held.set(false);
    self.handle.end_drag();
  }

  fn offset(&self) -> Point<Pixels> {
    self.handle.offset()
  }

  fn set_offset(&self, offset: Point<Pixels>) {
    let extent = extent(&self.handle, self.axis);
    if !self.is_held.get() || offset.along(self.axis) <= -extent {
      self.handle.set_offset(offset);
      return;
    }
    let track = self.viewport_bounds().size.along(self.axis);
    let block = (track * (track / (track + extent))).max(px(SHORTEST));
    let moved = extent * (px(INSET - INSET_HELD) / (track - block).max(px(1.0)));
    self
      .handle
      .set_offset(offset.apply_along(self.axis, |at| (at + moved).min(px(0.0))));
  }

  fn start_drag(&self) {
    self.is_held.set(true);
    self.handle.start_drag();
  }

  fn viewport_bounds(&self) -> Bounds<Pixels> {
    self.handle.viewport_bounds()
  }
}

/// Gives every bar its look, that of the text fields too. The widget kit sets its own look with each change of its
/// theme, so call this after one.
pub fn color(palette: &Palette, cx: &mut App) {
  let (at_rest, pointed) = (palette.ground.into(), palette.wash.into());
  let (block, block_pointed, block_held) = (palette.muted, palette.text, palette.accent_ink);
  let styles = ScrollbarStyles::default()
    .track(|track| track.bg(at_rest).width(px(WIDTH)))
    .track_active(|track| track.bg(at_rest))
    .track_hover(|track| track.bg(pointed))
    .thumb(|thumb| {
      let thumb = thumb.bg(block).inset(px(INSET)).min_length(px(SHORTEST));
      thumb.radius(ui::corner::FULL).width(px(WIDTH - 2.0 * INSET))
    })
    .thumb_active(|thumb| {
      let thumb = thumb.bg(block_held).inset(px(INSET_HELD));
      thumb.width(px(WIDTH - 2.0 * INSET_HELD))
    })
    .thumb_hover(|thumb| thumb.bg(block_pointed));
  Theme::global_mut(cx).scrollbar = ScrollbarTheme::new()
    .with_mode(ScrollbarMode::Always)
    .with_styles(styles);
}

/// The bar of a text field with many lines.
pub fn field() -> EditorScrollbarRenderer {
  Rc::new(|field, _, _| Bar::new("field-bar", Axis::Vertical, field).into_any_element())
}

pub fn horizontal(id: impl Into<ElementId>, handle: &ScrollHandle) -> Div {
  div()
    .flex_none()
    .h(px(WIDTH))
    .relative()
    .child(Bar::new(id, Axis::Horizontal, handle.clone()))
}

/// The bar of a page, in the margin at the edge of the window. The last pixels stay free, since a person takes hold of
/// the window there.
pub fn page<H: ScrollbarHandle + Clone>(handle: &H) -> Div {
  strip()
    .right(px(4.0))
    .child(Bar::new("page-bar", Axis::Vertical, handle.clone()))
}

/// A list inside a page, which scrolls by this handle and keeps room for a bar at all times. The wheel moves the page
/// only once the list is at its end.
pub fn upright(id: impl Into<ElementId>, area: Stateful<Div>, handle: &ScrollHandle) -> Div {
  upright_area(area, handle).child(upright_bar(id, handle))
}

/// A wide table keeps its bar at the edge of the box while the rows move sideways.
pub fn upright_area(area: Stateful<Div>, handle: &ScrollHandle) -> Div {
  let scroll = handle.clone();
  div()
    .flex()
    .flex_col()
    .min_h(px(0.0))
    .on_scroll(move |event: &ScrollEvent, window, cx| {
      // The list has moved already, and maybe past its end.
      let by = event.delta.pixel_delta(window.line_height()).y;
      let before = scroll.offset().y - by;
      if (by < px(0.0) && before > -scroll.max_offset().y) || (by > px(0.0) && before < px(0.0)) {
        cx.stop_propagation();
      }
    })
    .relative()
    .child(
      area
        .min_h(px(0.0))
        .overflow_y_scroll()
        .pr(px(WIDTH))
        .restrict_scroll_to_axis()
        .track_scroll(handle)
        .test_support(),
    )
}

pub fn upright_bar<H: ScrollbarHandle + Clone>(id: impl Into<ElementId>, handle: &H) -> Div {
  strip().right_0().child(Bar::new(id, Axis::Vertical, handle.clone()))
}

/// How much more there is than fits.
fn extent(handle: &impl ScrollbarHandle, axis: Axis) -> Pixels {
  handle.content_size().along(axis) - handle.viewport_bounds().size.along(axis)
}

fn strip() -> Div {
  div().absolute().bottom_0().top_0().w(px(WIDTH))
}
