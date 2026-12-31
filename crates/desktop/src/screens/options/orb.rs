use gpui_kit::{
  ScrollHandle,
  component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
};
use mako_config::Gem;

use super::*;
use crate::{icon::orb::shades, palette::hex, scroll};

pub(crate) struct Choices {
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
    let hint = if cfg!(target_os = "macos") {
      "Also in the Dock while Mako runs. Mako green is back when it quits"
    } else if cfg!(windows) {
      "The taskbar may keep the icon of the installed app"
    } else if self.orb.x11 {
      "Also in the taskbar, if your desktop shows it"
    } else {
      "Only here in the window. The taskbar stays green"
    };
    let select = button("orb", format!("Color of the orb: {}", name(chosen)), palette)
      .aria_expanded(open)
      .child(dots(chosen, palette.line))
      .child(name(chosen))
      .child("▾")
      .when(!outside, |button| {
        button.on_click(cx.listener(move |this, _, _, cx| {
          this.options.font.open = false;
          this.options.themes.open = None;
          this.options.orb.open = !open;
          this.options.orb.scroll.set_offset(Default::default());
          cx.notify();
        }))
      })
      .test_support()
      .a11y_disabled(outside);
    let mut row = div().child(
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
    if open {
      let list = div()
        .id("orb-list")
        .max_h(px(280.0))
        .children(std::iter::once(None).chain(Gem::ALL.map(Some)).map(|color| {
          let label = name(color);
          button(SharedString::from(format!("orb-{label}")), label.clone(), palette)
            .w_full()
            .justify_start()
            .when(color == chosen, |row| row.bg(palette.wash))
            .aria_selected(color == chosen)
            .child(dots(color, palette.line))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
              this.options.orb.open = false;
              this.pick_orb(color, window, cx);
            }))
            .test_support()
        }));
      row = row.child(
        div()
          .flex()
          .justify_end()
          .px(px(20.0))
          .child(
            div()
              .w(px(440.0))
              .max_w_full()
              .child(scroll::upright("orb-bar", list, &choices.scroll)),
          ),
      );
    }
    row.when(self.orb.failed, |row| {
      row.child(
        div()
          .id("orb-warning")
          .px(px(20.0))
          .text_color(palette.warn)
          .child("The system did not take the new color. The icon has not changed.")
          .test_support(),
      )
    })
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
