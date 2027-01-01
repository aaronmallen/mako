use gpui_kit::{
  Anchor, FocusHandle, Role, ScrollHandle, Stateful,
  component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
};
use mako_config::Gem;

use super::*;
use crate::{
  icon::orb::shades,
  palette::hex,
  scroll,
  ui::{
    self,
    field::picker,
    menu::{self, Row, menu},
  },
};

pub(crate) struct Choices {
  button: FocusHandle,
  custom: Entity<ColorPickerState>,
  pub(crate) open: bool,
  scroll: ScrollHandle,
}

impl Choices {
  pub(super) fn new(settings: &Settings, window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let start = match settings.orb() {
      Some(Gem::Custom(value)) => value,
      _ => 0x49_cc_41,
    };
    let custom = cx.new(|cx| ColorPickerState::new(window, cx).default_value(gpui_kit::rgb(start)));
    cx.subscribe_in(&custom, window, |this, _, event: &ColorPickerEvent, window, cx| {
      if let ColorPickerEvent::Change(Some(color)) = event {
        this.pick_orb(Some(Gem::Custom(hex(color.to_rgb()))), window, cx);
      }
    })
    .detach();
    Self {
      button: cx.focus_handle().tab_index(0).tab_stop(true),
      custom,
      open: false,
      scroll: ScrollHandle::new(),
    }
  }
}

impl Mako {
  pub(super) fn orb_option(&self, cx: &Context<Self>) -> Div {
    let choices = &self.options.orb;
    let palette = &self.palette;
    let chosen = self.settings.orb();
    let outside = File::is_set_outside("orb");
    let open = choices.open && !outside;
    let hint = if outside {
      "Unset the variable to change it here"
    } else {
      self.orb.hint(chosen)
    };
    let picked = div()
      .flex()
      .gap(ui::gap::WORD)
      .items_center()
      .child(dots(chosen, palette.line))
      .child(name(chosen));
    let label = format!("Color of the orb: {}", name(chosen));
    let select = picker("orb", label, picked, open, palette)
      .when(!outside, |button| {
        button.on_click(cx.listener(move |this, _, window, cx| {
          this.options.font.open = false;
          this.options.themes.open = None;
          this.options.orb.open = !open;
          this.options.orb.scroll.set_offset(Default::default());
          window.focus(&this.options.orb.button, cx);
          cx.notify();
        }))
      })
      .test_support()
      .track_focus(&choices.button)
      .when(outside, |button| ui::off(button, palette))
      .a11y_disabled(outside);
    let list = open.then(|| self.orb_list(chosen, cx));
    let close = cx.listener(|this, (), _, cx| {
      this.options.orb.open = false;
      cx.notify();
    });
    let select = menu("orb-menu", select, &choices.button, Anchor::BottomRight, list, close);
    let row = div().child(
      self
        .option_row("Color of the orb", hint, palette.muted)
        .child(
          div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .items_center()
            .child(select)
            .when(!outside, |controls| {
              controls.child(
                div()
                  .flex()
                  .items_center()
                  .gap(px(8.0))
                  .child("Custom")
                  .child(ColorPicker::new(&choices.custom).accessibility_label("Custom orb color")),
              )
            }),
        )
        .children(outside.then(|| self.outside_tag("orb"))),
    );
    row.when_some(self.orb.warning(chosen), |row, warning| {
      row.child(
        div()
          .id("orb-warning")
          .role(Role::Status)
          .aria_label(warning)
          .px(px(20.0))
          .pb(px(12.0))
          .text_color(palette.warn)
          .child(warning)
          .test_support(),
      )
    })
  }

  fn orb_list(&self, chosen: Option<Gem>, cx: &Context<Self>) -> Stateful<Div> {
    let palette = &self.palette;
    let rows = std::iter::once(None).chain(Gem::ALL.map(Some)).map(|color| {
      let label = name(color);
      let state = Row {
        is_picked: color == chosen,
        ..Row::default()
      };
      menu::row(
        SharedString::from(format!("orb-{label}")),
        label.clone(),
        state,
        palette,
      )
      .child(dots(color, palette.line))
      .child(label)
      .on_click(cx.listener(move |this, _, window, cx| {
        this.options.orb.open = false;
        window.focus(&this.options.orb.button, cx);
        this.pick_orb(color, window, cx);
      }))
      .test_support()
    });
    let rows = div()
      .id("orb-list")
      .aria_label("Color of the orb")
      .role(Role::ListBox)
      .children(rows);
    menu::list("orb-box", palette)
      .w(palette.text_width(440.0))
      .child(scroll::upright("orb-bar", rows, &self.options.orb.scroll))
  }

  fn pick_orb(&mut self, color: Option<Gem>, window: &mut Window, cx: &mut Context<Self>) {
    if !File::is_set_outside("orb") {
      self.change_settings(|settings| settings.with_orb(color), window, cx);
    }
  }
}

fn dots(color: Option<Gem>, line: Rgba) -> Div {
  div().flex().children(
    shades(color)
      .into_iter()
      .take(4)
      .map(|shade| div().w(px(12.0)).h(px(18.0)).border_1().border_color(line).bg(shade)),
  )
}

fn name(color: Option<Gem>) -> String {
  color.map_or_else(|| "Mako green".into(), |color| color.to_string())
}
