use gpui_kit::{Anchor, FocusHandle, InteractiveElement, ListAlignment, ListState, Role, Stateful, list};

use super::*;
use crate::{
  scroll,
  ui::{
    self,
    field::{picker, text_input},
    menu::{self, Row, menu},
  },
  widget::{TEXT_FONT, scaled},
};

pub(crate) struct Choices {
  active: Option<usize>,
  button: FocusHandle,
  pub(super) filter: Entity<InputState>,
  matches: Vec<usize>,
  pub(crate) open: bool,
  rows: ListState,
}

impl Choices {
  pub(super) fn new(window: &mut Window, cx: &mut Context<Mako>) -> Self {
    let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Narrow by name"));
    cx.subscribe(&filter, |this, input, event: &InputEvent, cx| {
      if matches!(event, InputEvent::Change) {
        this
          .options
          .font
          .narrow(&this.fonts.families, &input.read(cx).value(), this.text_scale);
        cx.notify();
      }
    })
    .detach();
    Self {
      active: None,
      button: cx.focus_handle().tab_index(0).tab_stop(true),
      filter,
      matches: Vec::new(),
      open: false,
      rows: ListState::new(0, ListAlignment::Top, px(100.0)),
    }
  }

  fn narrow(&mut self, names: &[String], words: &str, scale: f32) {
    let query = words.trim().to_lowercase();
    self.matches = names
      .iter()
      .enumerate()
      .filter(|(_, name)| query.is_empty() || name.to_lowercase().contains(&query))
      .map(|(index, _)| index)
      .collect();
    self.active = None;
    self
      .rows
      .reset_with_uniform_height(self.matches.len(), px(44.0 * scale.max(1.0)));
  }
}

impl Mako {
  pub(crate) fn font_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let choices = &mut self.options.font;
    if key == "escape" {
      choices.open = false;
      window.focus(&choices.button, cx);
    } else if !choices.matches.is_empty()
      && (choices.filter.focus_handle(cx).is_focused(window) || choices.button.is_focused(window))
    {
      let last = choices.matches.len() - 1;
      let index = match key {
        "down" => choices.active.map_or(0, |i| (i + 1).min(last)),
        "up" => choices.active.map_or(last, |i| i.saturating_sub(1)),
        "enter" => {
          let index = choices.matches[choices.active.unwrap_or(0)];
          self.pick_font(index, window, cx);
          return true;
        }
        _ => return false,
      };
      choices.active = Some(index);
      if index == last {
        choices.rows.scroll_to(gpui_kit::ListOffset {
          item_ix: index,
          offset_in_item: px(0.0),
        });
      } else {
        choices.rows.scroll_to_reveal_item(index);
      }
    } else {
      return false;
    }
    cx.notify();
    true
  }

  pub(super) fn font_option(&self, cx: &Context<Self>) -> Div {
    let palette = &self.palette;
    let choices = &self.options.font;
    let name = self.settings.font().as_deref().unwrap_or(TEXT_FONT);
    let outside = File::is_set_outside("font");
    let ready = !self.fonts.families.is_empty();
    let search = self.fonts.families.len() >= 9;
    let open = choices.open && !outside;
    let is_off = outside || !ready;
    let select = picker("font", format!("Font: {name}"), name.to_owned(), open, palette)
      .when(!is_off, |button| {
        button.on_click(cx.listener(move |this, _, window, cx| {
          this.options.themes.open = None;
          this.options.orb.open = false;
          let choices = &mut this.options.font;
          choices.open = !open;
          choices.narrow(&this.fonts.families, "", this.text_scale);
          window.focus(&choices.button, cx);
          choices.filter.update(cx, |input, cx| {
            input.set_value("", window, cx);
            if search && !open {
              input.focus(window, cx);
            }
          });
          cx.notify();
        }))
      })
      .test_support()
      .track_focus(&choices.button)
      .when(is_off, |button| ui::off(button, palette))
      .a11y_disabled(is_off);
    let list = open.then(|| self.font_list(search, cx));
    let close = cx.listener(|this, (), _, cx| {
      this.options.font.open = false;
      cx.notify();
    });
    let select = menu("font-menu", select, &choices.button, Anchor::BottomRight, list, close);
    let row = div().child(
      self
        .option_row(
          "Font",
          "For all text. Mako reads the fonts when it starts",
          palette.muted,
        )
        .child(select)
        .children(outside.then(|| self.outside_tag("font"))),
    );
    let missing = ready && name != TEXT_FONT && !palette.face.custom;
    row.child(
      div()
        .px(px(20.0))
        .pb(px(12.0))
        .child("Mako  CPU 42%  1.5 GiB/s")
        .when(missing, |sample| {
          let message = format!(
            "The font “{name}” is not installed. Mako draws in {TEXT_FONT} until it is, and looks again when it starts."
          );
          sample.child(
            div()
              .id("font-warning")
              .role(Role::Status)
              .aria_label(message.clone())
              .text_color(palette.warn)
              .child(message)
              .test_support(),
          )
        }),
    )
  }

  fn font_list(&self, search: bool, cx: &Context<Self>) -> Stateful<Div> {
    let (choices, palette) = (&self.options.font, &self.palette);
    let spoken = choices
      .active
      .map(|index| self.fonts.families[choices.matches[index]].clone())
      .unwrap_or_default();
    let draw = cx.processor(|this, index: usize, _, cx| {
      let choices = &this.options.font;
      let at = choices.matches[index];
      let name = this.fonts.families[at].clone();
      let state = Row {
        is_active: choices.active == Some(index),
        is_picked: this.settings.font().as_deref().unwrap_or(TEXT_FONT) == name,
        ..Row::default()
      };
      let palette = &this.palette;
      menu::row(SharedString::from(format!("font-{name}")), name.clone(), state, palette)
        .font_family(TEXT_FONT)
        .h(scaled(44.0))
        .tooltip(ui::tooltip(name.clone(), palette))
        .on_click(cx.listener(move |this, _, window, cx| this.pick_font(at, window, cx)))
        .child(div().min_w(px(0.0)).truncate().child(name))
        .test_support()
        .into_any_element()
    });
    let height = choices.matches.len() as f32 * 44.0 * self.text_scale.max(1.0);
    menu::list("font-box", palette)
      .w(palette.text_width(440.0))
      .child(
        div()
          .absolute()
          .size(px(1.0))
          .overflow_hidden()
          .child(gpui_kit::component::live_region::LiveRegion::new("font-speech", spoken)),
      )
      .when(search, |menu| {
        menu.child(text_input(&choices.filter, "Narrow by name", false, palette).flex_none())
      })
      .when(choices.matches.is_empty(), |list| {
        list.child(menu::note("No name matches.", palette))
      })
      .child(
        div()
          .id("font-list")
          .role(Role::ListBox)
          .aria_label("Font")
          .h(px(height))
          .min_h(px(0.0))
          .pr(px(scroll::WIDTH))
          .relative()
          .child(list(choices.rows.clone(), draw).size_full())
          .child(scroll::upright_bar("font-bar", &choices.rows))
          .test_support(),
      )
  }

  fn pick_font(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
    if File::is_set_outside("font") {
      return;
    }
    let name = self.fonts.families[index].clone();
    self.options.font.open = false;
    self.options.reveal.set(Some("Font"));
    window.focus(&self.options.font.button, cx);
    self.change_settings(|settings| settings.with_font(Some(name)), window, cx);
  }
}
