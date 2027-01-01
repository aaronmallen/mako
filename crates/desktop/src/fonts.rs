use std::sync::Arc;

use gpui_kit::{App, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, SharedString, font, px};

/// Fonts for code that the systems bring, the best first.
const CODE_FONTS: [&str; 7] = [
  "Menlo",
  "Consolas",
  "DejaVu Sans Mono",
  "Liberation Mono",
  "Noto Sans Mono",
  "Ubuntu Mono",
  "Adwaita Mono",
];

/// The font that Mako brings.
pub const TEXT_FONT: &str = "Figtree";

/// What to draw while the list loads, or when the requested family is missing.
#[derive(Clone, Copy, Default)]
pub struct Face {
  /// The font for code, when the letters of the font for text differ in width and the system has one.
  pub code: Option<&'static str>,
  /// Whether the text is in a font that the user picked, not in Mako's own.
  pub custom: bool,
}

impl Face {
  /// How much wider than in the design a place for text is.
  pub const fn width(self) -> f32 {
    if self.custom { 1.2 } else { 1.08 }
  }
}

#[derive(Default)]
pub struct Fonts {
  pub families: Vec<String>,
  pub name: Option<SharedString>,
}

impl Fonts {
  pub fn resolve(&self, cx: &App) -> Face {
    let has = |name: &str| self.families.iter().any(|item| item == name);
    let code = CODE_FONTS.into_iter().find(|name| has(name));
    let Some(name) = self
      .name
      .as_ref()
      .filter(|name| name.as_ref() != TEXT_FONT && has(name))
    else {
      return Face {
        code,
        custom: false,
      };
    };
    let system = cx.text_system();
    let chosen = font(name.clone());
    let id = system.resolve_font(&chosen);
    let width = |ch| system.advance(id, px(20.0), ch).map(|size| size.width);
    // Keep the faces in use even if the font file goes away.
    for weight in [
      FontWeight::NORMAL,
      FontWeight::MEDIUM,
      FontWeight::SEMIBOLD,
      FontWeight::BOLD,
    ] {
      for style in [FontStyle::Normal, FontStyle::Italic] {
        system.resolve_font(&Font {
          style,
          weight,
          ..self.text_font(true)
        });
      }
    }
    Face {
      code: code.filter(|_| width('i').ok() != width('W').ok()),
      custom: true,
    }
  }

  /// The font for text. Its digits have one width each, so that a new value moves nothing.
  pub fn text_font(&self, custom: bool) -> Font {
    let picked = self.name.clone().filter(|_| custom);
    Font {
      fallbacks: picked
        .is_some()
        .then(|| FontFallbacks::from_fonts(vec![TEXT_FONT.into()])),
      features: FontFeatures(Arc::new(vec![("tnum".into(), 1)])),
      ..font(picked.unwrap_or_else(|| TEXT_FONT.into()))
    }
  }
}

pub fn required() -> impl Iterator<Item = char> {
  ('A'..='Z').chain('a'..='z').chain('0'..='9').chain(['%'])
}
