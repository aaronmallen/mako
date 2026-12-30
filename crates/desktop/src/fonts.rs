use gpui_kit::{App, Font, FontFallbacks, FontStyle, FontWeight, SharedString, font, px};

use crate::widget::{PIXEL_FONT, TEXT_FONT};

/// What to draw while the list loads, or when the requested family is missing.
#[derive(Clone, Copy, Default)]
pub struct Face {
  pub custom: bool,
  pub plain_titles: bool,
  pub proportional: bool,
}

#[derive(Default)]
pub struct Fonts {
  pub families: Vec<String>,
  pub name: Option<SharedString>,
  pub plain_titles: bool,
}

impl Fonts {
  pub fn resolve(&self, cx: &App) -> Face {
    let mut face = Face {
      plain_titles: self.plain_titles,
      ..Face::default()
    };
    let Some(name) = self
      .name
      .as_ref()
      .filter(|name| name.as_ref() != TEXT_FONT && self.families.iter().any(|item| item == name.as_ref()))
    else {
      return face;
    };
    let system = cx.text_system();
    let chosen = font(name.clone());
    let id = system.resolve_font(&chosen);
    let width = |ch| system.advance(id, px(20.0), ch).map(|size| size.width);
    // Keep the faces in use even if the font file goes away.
    for weight in [FontWeight::NORMAL, FontWeight::BOLD] {
      for style in [FontStyle::Normal, FontStyle::Italic] {
        system.resolve_font(&Font {
          style,
          weight,
          ..self.text_font(true)
        });
      }
    }
    face.custom = true;
    face.proportional = width('i').ok() != width('W').ok();
    face
  }

  pub fn text_font(&self, custom: bool) -> Font {
    let mut fallbacks = vec![PIXEL_FONT.into()];
    let family = if custom {
      fallbacks.insert(0, TEXT_FONT.into());
      self.name.clone().unwrap_or_else(|| TEXT_FONT.into())
    } else {
      TEXT_FONT.into()
    };
    Font {
      fallbacks: Some(FontFallbacks::from_fonts(fallbacks)),
      ..font(family)
    }
  }
}

pub fn required() -> impl Iterator<Item = char> {
  ('A'..='Z').chain('a'..='z').chain('0'..='9').chain(['%'])
}
