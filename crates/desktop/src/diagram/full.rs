use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui_kit::{
  ClipboardItem, Context, Div, FocusHandle, InteractiveElement, KeyDownEvent, ParentElement, Pixels, Rgba, Role,
  ScrollHandle, Size, StatefulInteractiveElement, Styled, TestSupportExt, Window, base::FocusTrapElement, canvas, div,
  point, px, rgba,
};

use super::paint::Drawing;
use crate::{
  app::Mako,
  scroll,
  ui::{self, button},
};

pub struct Full {
  container: FocusHandle,
  pub drawing: Arc<Drawing>,
  focus: [FocusHandle; 3],
  index: usize,
  last: Rc<Cell<Option<Sizes>>>,
  pub(crate) scroll: ScrollHandle,
  pub source: Arc<str>,
}

impl Mako {
  pub(crate) fn diagram_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let Some(full) = &self.docs.notes.drawings.full else {
      return false;
    };
    let key = event.keystroke.key.as_str();
    let modifiers = event.keystroke.modifiers;
    if modifiers.control || modifiers.platform {
      if matches!(key, "q" | "w") {
        return true;
      }
      cx.stop_propagation();
      return true;
    }
    let active = full.focus.iter().position(|f| f.is_focused(window)).unwrap_or(0);
    if active != 0 && matches!(key, "enter" | "space") {
      return true;
    }
    cx.stop_propagation();
    window.prevent_default();
    let scroll = &full.scroll;
    let mut offset = scroll.offset();
    let limit = scroll.max_offset();
    let step = px(60.);
    let page = (scroll.bounds().size.height - step).max(px(1.));
    match key {
      "escape" => {
        self.close_diagram(window, cx);
        return true;
      }
      "left" => offset.x += step,
      "right" => offset.x -= step,
      "up" => offset.y += step,
      "down" => offset.y -= step,
      "pageup" => offset.y += page,
      "pagedown" => offset.y -= page,
      "home" => offset = Default::default(),
      "end" => offset = point(-limit.x, -limit.y),
      _ => return true,
    }
    scroll.set_offset(point(
      offset.x.clamp(-limit.x, px(0.)),
      offset.y.clamp(-limit.y, px(0.)),
    ));
    cx.notify();
    true
  }

  pub(crate) fn diagram_view(&self, window: &Window, cx: &Context<Self>) -> Option<impl gpui_kit::IntoElement + use<>> {
    let full = self.docs.notes.drawings.full.as_ref()?;
    let palette = self.palette;
    let drawing = full.drawing.clone();
    let title = drawing.title.clone().unwrap_or_else(|| drawing.kind.label().into());
    let source = full.source.clone();
    let copied = self.docs.notes.copied.as_deref() == Some(&source);
    let scroll = full.scroll.clone();
    let last = full.last.clone();
    let natural = drawing.size;
    let header = div()
      .flex()
      .flex_none()
      .items_center()
      .gap(ui::gap::ROW)
      .px(ui::gap::EDGE)
      .py(ui::gap::ROW)
      .border_b_1()
      .border_color(palette.grid)
      .child(
        div()
          .flex_1()
          .min_w(px(0.))
          .truncate()
          .font_weight(gpui_kit::FontWeight::BOLD)
          .text_color(palette.strong)
          .text_size(ui::text::TITLE)
          .child(title.clone()),
      )
      .child(
        button("diagram-copy", "Copy the source of this diagram", &palette)
          .track_focus(&full.focus[1])
          .on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(source.to_string()));
            this.docs.notes.copied = Some(source.to_string());
            cx.notify();
          }))
          .child(if copied { "Copied" } else { "Copy" })
          .test_support(),
      )
      .child(
        button("diagram-close", "Close", &palette)
          .track_focus(&full.focus[2])
          .on_click(cx.listener(|this, _, window, cx| this.close_diagram(window, cx)))
          .child("Close")
          .test_support(),
      );
    let area = div()
      .id("diagram-scroll")
      .role(Role::Region)
      .aria_label("The diagram. The arrow keys move it")
      .track_focus(&full.focus[0])
      .tab_index(0)
      .overflow_scroll()
      .track_scroll(&full.scroll)
      .size_full()
      .bg(drawing.ground)
      .child(
        canvas(
          move |_, window, _| {
            let view = scroll.bounds().size;
            if let Some((before, old)) = last.replace(Some((view, natural)))
              && (before != view || old != natural)
            {
              let offset = scroll.offset();
              let center = |at: Pixels, was: Pixels, now: Pixels, a: Pixels, b: Pixels| {
                let fraction = if was >= a + px(32.) {
                  0.5
                } else {
                  (was / 2. - at - px(16.)) / a
                };
                (now / 2. - px(16.) - b * fraction).clamp((now - b - px(32.)).min(px(0.)), px(0.))
              };
              scroll.set_offset(point(
                center(offset.x, before.width, view.width, old.width, natural.width),
                center(offset.y, before.height, view.height, old.height, natural.height),
              ));
              window.refresh();
            }
          },
          move |bounds, _, window, _| {
            let at = bounds.origin
              + point(
                (bounds.size.width - natural.width) / 2.,
                (bounds.size.height - natural.height) / 2.,
              );
            drawing.paint(at, 1., window);
          },
        )
        .min_w_full()
        .min_h_full()
        .w(natural.width + px(32.))
        .h(natural.height + px(32.))
        .flex_none(),
      )
      .test_support();
    let panel = ui::layer::surface(&palette)
      .id("diagram-view")
      .role(Role::Dialog)
      .aria_label(format!("{title}, at full size"))
      .track_focus(&full.container)
      .tab_stop(false)
      .size_full()
      .on_click(|_, _, cx| cx.stop_propagation())
      .child(header)
      .child(
        // The bars stay clear of the round corners.
        div()
          .flex()
          .flex_1()
          .flex_col()
          .min_h(px(0.))
          .pb(ui::gap::WORD)
          .px(ui::gap::WORD)
          .child(
            div()
              .flex_1()
              .min_h(px(0.))
              .relative()
              .pr(px(scroll::WIDTH))
              .child(area)
              .child(scroll::upright_bar("diagram-y", &full.scroll)),
          )
          .child(scroll::horizontal("diagram-x", &full.scroll)),
      )
      .test_support()
      .focus_trap("diagram-view", &full.container);
    Some(
      div()
        .id("diagram-shade")
        .absolute()
        .inset_0()
        .occlude()
        .bg(rgba(0x00000099))
        .p((window.viewport_size().width * 0.03).min(px(24.)))
        .on_click(cx.listener(|this, _, window, cx| this.close_diagram(window, cx)))
        .child(panel)
        .test_support(),
    )
  }

  pub(crate) fn open_diagram(
    &mut self,
    index: usize,
    source: Arc<str>,
    drawing: Arc<Drawing>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let focus = std::array::from_fn(|_| cx.focus_handle().tab_index(0).tab_stop(true));
    window.focus(&focus[0], cx);
    self.docs.notes.drawings.full = Some(Full {
      container: cx.focus_handle(),
      drawing,
      focus,
      index,
      last: Default::default(),
      scroll: ScrollHandle::new(),
      source,
    });
    cx.notify();
  }

  fn close_diagram(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let drawings = &mut self.docs.notes.drawings;
    if let Some(full) = drawings.full.take() {
      let focus = drawings.focus.get(full.index).filter(|_| {
        drawings
          .get(full.index)
          .is_some_and(|answer| answer.as_ref().is_ok_and(|picture| Arc::ptr_eq(picture, &full.drawing)))
      });
      window.focus(focus.unwrap_or(&self.focus), cx);
      cx.notify();
    }
  }
}

type Sizes = (Size<Pixels>, Size<Pixels>);

pub fn corners(color: Rgba) -> Div {
  let mark = || div().size(px(7.)).border_color(color);
  div()
    .flex()
    .flex_col()
    .gap(px(4.))
    .flex_none()
    .child(
      div()
        .flex()
        .gap(px(4.))
        .child(mark().border_l_2().border_t_2())
        .child(mark().border_r_2().border_t_2()),
    )
    .child(
      div()
        .flex()
        .gap(px(4.))
        .child(mark().border_l_2().border_b_2())
        .child(mark().border_r_2().border_b_2()),
    )
}
