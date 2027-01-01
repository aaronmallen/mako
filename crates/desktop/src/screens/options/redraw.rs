use std::time::Duration;

use gpui_kit::{
  ClickEvent, Context, Div, InteractiveElement, MouseButton, ParentElement, Role, SharedString,
  StatefulInteractiveElement, Styled, TestSupportExt, base::A11yDisabledExt, div, prelude::FluentBuilder, px, relative,
};
use mako_config::{File, Redraw};

use crate::{
  app::Mako,
  widget::{button, scaled, segment},
};

const CHOICES: [Redraw; 6] = [
  Redraw::LEAST,
  Redraw::HALF,
  Redraw::ONE,
  Redraw::TWO,
  Redraw::FIVE,
  Redraw::TEN,
];
const HINT: &str = "Below 1s Mako also reads each host that shows as often as it can, so Mako and those hosts work harder. \
  Some hosts give their numbers less often: TrueNAS every 2 seconds, an older agent every second.";

impl Mako {
  pub(super) fn redraw_option(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let now = self.redraw();
    let locked = File::is_set_outside("redraw");
    let wash = palette.wash;
    let side = |id, label: &'static str, sign: &'static str, step| {
      let off = locked || now.shifted(step) == now;
      button(id, label, palette)
        .px(px(0.0))
        .w(scaled(44.0))
        .min_w(px(44.0))
        .text_size(palette.text_size(22.0))
        .when(off, |item| palette.disabled(item.cursor_default(), 0.4))
        .when(!off, |item| {
          item
            .hover(move |style| style.bg(wash))
            .on_mouse_down(
              MouseButton::Left,
              cx.listener(move |this, _, _, cx| this.hold_redraw(step, cx)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
              if matches!(event, ClickEvent::Keyboard(_)) {
                this.set_redraw(this.redraw().shifted(step), cx);
              }
            }))
        })
        .on_mouse_up(
          MouseButton::Left,
          cx.listener(|this, _, _, _| this.options.holding = None),
        )
        .on_mouse_up_out(
          MouseButton::Left,
          cx.listener(|this, _, _, _| this.options.holding = None),
        )
        .child(sign)
        .test_support()
        .track_focus(if step < 0 {
          &self.options.redraw_minus
        } else {
          &self.options.redraw_plus
        })
        .a11y_disabled(off)
    };
    let stepper = div()
      .id("redraw-time")
      .role(Role::Group)
      .aria_label(format!("Redraw interval, {}", now.spoken()))
      .flex()
      .flex_none()
      .items_center()
      .child(side("redraw-minus", "100 milliseconds shorter", "−", -1))
      .child(
        div()
          .min_w(palette.text_width(76.0))
          .text_center()
          .text_color(palette.strong)
          .child(now.to_string()),
      )
      .child(side("redraw-plus", "100 milliseconds longer", "+", 1))
      .test_support();
    let choices = div()
      .flex()
      .flex_wrap()
      .border_2()
      .border_color(palette.line)
      .children(CHOICES.map(|time| {
        let id = SharedString::from(format!("Redraw interval: {time}"));
        segment(id, time.to_string(), time == now, time == Redraw::TEN, palette)
          .when(locked, |item| palette.disabled(item.cursor_default(), 0.4))
          .when(!locked, |item| {
            item.on_click(cx.listener(move |this, _, _, cx| this.set_redraw(time, cx)))
          })
          .when(!locked && time != now, |item| item.hover(move |style| style.bg(wash)))
          .a11y_disabled(locked)
          .test_support()
      }));
    self
      .option_row("Redraw interval", "How often Mako draws, on every page", palette.muted)
      .child(
        div()
          .flex()
          .flex_wrap()
          .gap_x(px(12.0))
          .gap_y(px(8.0))
          .justify_end()
          .child(stepper)
          .child(choices),
      )
      .when(locked, |row| {
        row.child(
          div()
            .flex()
            .flex_wrap()
            .gap(px(12.0))
            .child(
              div()
                .border_2()
                .border_color(palette.line)
                .px(px(8.0))
                .child("MAKO_REDRAW"),
            )
            .child("Unset the variable to change it here."),
        )
      })
      .child(
        div()
          .w_full()
          .text_color(palette.muted)
          .text_size(palette.text_size(18.0))
          .line_height(relative(1.4))
          .child(HINT),
      )
  }

  fn hold_redraw(&mut self, step: i8, cx: &mut Context<Self>) {
    self.set_redraw(self.redraw().shifted(step), cx);
    self.options.holding = Some(cx.spawn(async move |this, cx| {
      let mut wait = Duration::from_millis(400);
      loop {
        cx.background_executor().timer(wait).await;
        let moved = this.update(cx, |this, cx| {
          let now = this.redraw();
          this.set_redraw(now.shifted(step), cx);
          this.redraw() != now
        });
        if !matches!(moved, Ok(true)) {
          return;
        }
        wait = Duration::from_millis(80);
      }
    }));
  }
}
