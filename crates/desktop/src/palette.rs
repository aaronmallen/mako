use gpui_kit::Rgba;
use mako_config::{Gem, SourceType};

#[derive(Clone, Copy)]
pub struct Palette {
  pub accent: Rgba,
  pub accent_ink: Rgba,
  pub bad: Rgba,
  /// One color for each gem, in the order of `Gem::ALL`.
  gems: [Rgba; 8],
  pub good: Rgba,
  pub grid: Rgba,
  pub ground: Rgba,
  pub line: Rgba,
  pub muted: Rgba,
  pub on_accent: Rgba,
  pub panel: Rgba,
  pub shadow: Rgba,
  pub strong: Rgba,
  pub text: Rgba,
  pub warn: Rgba,
  pub wash: Rgba,
}

impl Palette {
  pub fn dark() -> Self {
    Self {
      accent: color(0xffc83d),
      accent_ink: color(0xffd970),
      bad: color(0xff6b6b),
      good: color(0x6ee7a8),
      grid: color(0x23393b),
      ground: color(0x0f1a1c),
      gems: [
        0x6cc6ff, 0xffc83d, 0x6ee7a8, 0xff8fb3, 0xff7f50, 0xb8e04a, 0x35d0c5, 0xe8dcc0,
      ]
      .map(color),
      line: color(0x4f7a78),
      muted: color(0xa9bdb9),
      on_accent: color(0x0f1a1c),
      panel: color(0x162628),
      shadow: color(0x060d0e),
      strong: color(0xffffff),
      text: color(0xf0ead6),
      warn: color(0xff9e64),
      wash: color(0x1f3d3c),
    }
  }

  pub fn light() -> Self {
    Self {
      accent: color(0xb4420c),
      accent_ink: color(0x9a3412),
      bad: color(0xc92a2a),
      good: color(0x1f7a4d),
      grid: color(0xd9cfb8),
      ground: color(0xefe6d0),
      gems: [
        0x1d5fb8, 0xa36a00, 0x1f7a4d, 0xc02667, 0xd9480f, 0x5b7a00, 0x007a85, 0x6b6259,
      ]
      .map(color),
      line: color(0x25393a),
      muted: color(0x4f6160),
      on_accent: color(0xffffff),
      panel: color(0xfffaf0),
      shadow: color(0xc4b898),
      strong: color(0x0f1a1c),
      text: color(0x1f2b2c),
      warn: color(0xa14a00),
      wash: color(0xf6dcc6),
    }
  }

  pub fn gem(&self, gem: Gem) -> Rgba {
    match gem {
      Gem::Custom(custom) => self.readable(color(custom)),
      preset => {
        let place = Gem::ALL.iter().position(|gem| *gem == preset);
        self.gems[place.unwrap_or_default()]
      }
    }
  }

  /// The border and text colors of a badge for one kind of source.
  pub fn source(&self, source: SourceType) -> (Rgba, Rgba) {
    match source {
      SourceType::Agent => (self.good, self.good),
      SourceType::Local => (self.text, self.strong),
      SourceType::Ssh => (self.warn, self.warn),
      SourceType::TrueNas => (self.accent, self.accent_ink),
    }
  }

  /// Moves a color toward white or black until it stands out from a panel. It keeps its hue.
  fn readable(&self, color: Rgba) -> Rgba {
    let target = if brightness(self.panel) < 0.5 { 1.0 } else { 0.0 };
    (0..=20)
      .map(|step| {
        let mix = |part: f32| part + (target - part) * step as f32 / 20.0;
        Rgba {
          a: color.a,
          b: mix(color.b),
          g: mix(color.g),
          r: mix(color.r),
        }
      })
      .find(|mixed| contrast(*mixed, self.panel) >= 3.0)
      .unwrap_or(color)
  }
}

/// A color as red, green and blue bytes.
pub fn hex(color: Rgba) -> u32 {
  [color.r, color.g, color.b].into_iter().fold(0, |bytes, part| {
    bytes << 8 | (part.clamp(0.0, 1.0) * 255.0).round() as u32
  })
}

/// How bright a color looks, from 0 for black to 1 for white, as WCAG measures it.
fn brightness(color: Rgba) -> f32 {
  let linear = |part: f32| {
    if part <= 0.040_45 {
      part / 12.92
    } else {
      ((part + 0.055) / 1.055).powf(2.4)
    }
  };
  0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

fn color(hex: u32) -> Rgba {
  gpui_kit::rgb(hex)
}

fn contrast(one: Rgba, other: Rgba) -> f32 {
  let (one, other) = (brightness(one) + 0.05, brightness(other) + 0.05);
  one.max(other) / one.min(other)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod palette {
    use super::*;

    mod gem {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_a_custom_color_that_shows_and_changes_one_that_does_not() {
        let gem = |palette: Palette, color| hex(palette.gem(Gem::Custom(color)));
        assert_eq!(gem(Palette::dark(), 0xc0_ff_ee), 0xc0_ff_ee);
        assert_eq!(gem(Palette::light(), 0x00_00_40), 0x00_00_40);
        for (palette, color) in [(Palette::dark(), 0x00_00_40), (Palette::light(), 0xc0_ff_ee)] {
          assert!(contrast(palette.gem(Gem::Custom(color)), palette.panel) >= 3.0);
        }
      }
    }
  }
}
