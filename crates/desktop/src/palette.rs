use gpui_kit::Rgba;
use mako_config::{Gem, SourceType, Theme};

const BLACK: Rgba = Rgba {
  a: 1.0,
  b: 0.0,
  g: 0.0,
  r: 0.0,
};
/// The names of the host colors in a theme file, in the order of `Gem::ALL`.
pub const GEM_NAMES: [&str; 8] = [
  "mako_gem_blue",
  "mako_gem_gold",
  "mako_gem_green",
  "mako_gem_pink",
  "mako_gem_coral",
  "mako_gem_lime",
  "mako_gem_teal",
  "mako_gem_bone",
];
/// The contrast that an edge, a line or a mark needs.
const MARK_CONTRAST: f32 = 3.0;
/// The contrast that text needs against what is behind it, by WCAG 2.2.
const TEXT_CONTRAST: f32 = 4.5;
/// The least and the most contrast of a marked row to its panel.
const WASH_CONTRAST: (f32, f32) = (1.15, 1.4);
const WHITE: Rgba = Rgba {
  a: 1.0,
  b: 1.0,
  g: 1.0,
  r: 1.0,
};

#[derive(Clone, Copy)]
pub struct Palette {
  pub accent: Rgba,
  pub accent_ink: Rgba,
  pub bad: Rgba,
  pub face: crate::fonts::Face,
  /// One color for each gem, in the order of `Gem::ALL`.
  pub(crate) gems: [Rgba; 8],
  pub good: Rgba,
  pub grid: Rgba,
  pub ground: Rgba,
  pub is_file: bool,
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
      accent: color(0x8fe08d),
      accent_ink: color(0xa5eba3),
      bad: color(0xff9797),
      good: color(0x7be3ac),
      grid: color(0x36535e),
      ground: color(0x14272f),
      face: crate::fonts::Face::default(),
      gems: [
        0x6cc6ff, 0xffc83d, 0x6ee7a8, 0xff8fb3, 0xff7f50, 0xb8e04a, 0x35d0c5, 0xe8dcc0,
      ]
      .map(color),
      is_file: false,
      line: color(0x6b909a),
      muted: color(0xa9c0c4),
      on_accent: color(0x10231a),
      panel: color(0x1d353f),
      shadow: color(0x0b181e),
      strong: color(0xffffff),
      text: color(0xeaf4f3),
      warn: color(0xffb37a),
      wash: color(0x2b4954),
    }
  }

  /// The colors of a theme file. What the file leaves out follows from the rest. In a file with no color that only Mako
  /// knows, each color also moves until it can be read, since btop puts them on other backgrounds. The mode counts only
  /// for a file without a background.
  pub fn from_theme(theme: &Theme, is_dark_mode: bool) -> Self {
    let written = |name: &str| theme.color(name).map(color);
    let (panel, ground) = match written("main_bg") {
      Some(panel) => (panel, ground_of(panel)),
      None => {
        let own = Self::own(is_dark_mode);
        (own.panel, own.ground)
      }
    };
    let ground = written("mako_ground").unwrap_or(ground);
    let is_dark_panel = is_dark(panel);
    let own = Self::own(is_dark_panel);
    // What a color moves toward until it can be read, and the other end.
    let (target, other_end) = if is_dark_panel { (WHITE, BLACK) } else { (BLACK, WHITE) };
    let is_for_mako = theme.is_for_mako();
    let pick = |name, missing, need, behind: &[Rgba]| match written(name) {
      Some(written) if is_for_mako => written,
      written => toward(written.unwrap_or(missing), target, need, behind),
    };
    let wash = match written("selected_bg") {
      Some(wash) if is_for_mako => wash,
      wash => {
        let wash = wash.unwrap_or_else(|| mix(panel, written("hi_fg").unwrap_or(own.accent), 0.2));
        readable_wash(wash, panel, target, other_end)
      }
    };
    let everywhere = [panel, ground, wash];
    let text = pick("main_fg", own.text, TEXT_CONTRAST, &everywhere);
    let muted = pick("inactive_fg", own.muted, TEXT_CONTRAST, &everywhere);
    let accent = pick("hi_fg", own.accent, MARK_CONTRAST, &everywhere);
    // A state takes a color of the graphs only when its hue says the same, or red could mean "good".
    let state = |name, missing, (from, to): (f32, f32), graphs: &[&str]| {
      let fits = |color: &Rgba| {
        let (hue, saturation, _) = hsl(*color);
        let is_between = if from <= to {
          (from..=to).contains(&hue)
        } else {
          hue >= from || hue <= to
        };
        is_between && saturation >= 0.25
      };
      let found = graphs.iter().filter_map(|graph| written(graph)).find(fits);
      pick(name, found.unwrap_or(missing), TEXT_CONTRAST, &everywhere)
    };
    let saturation = median(
      theme
        .gradients()
        .map(color)
        .map(hsl)
        .filter_map(|(_, saturation, lightness)| (0.1..=0.95).contains(&lightness).then_some(saturation)),
    );
    let gems = std::array::from_fn(|place| {
      let gem = own.gems[place];
      let missing = match saturation {
        Some(saturation) if Gem::ALL[place] != Gem::Bone => {
          let (hue, _, lightness) = hsl(gem);
          from_hsl(hue, saturation.clamp(0.4, 0.9), lightness)
        }
        _ => gem,
      };
      pick(GEM_NAMES[place], missing, MARK_CONTRAST, &[panel, ground])
    });
    Self {
      accent,
      accent_ink: pick("mako_accent_ink", accent, TEXT_CONTRAST, &everywhere),
      bad: state(
        "mako_bad",
        own.bad,
        (340.0, 18.0),
        &["cpu_end", "temp_end", "used_end", "used_mid", "process_end", "hi_fg"],
      ),
      face: crate::fonts::Face::default(),
      gems,
      good: state(
        "mako_good",
        own.good,
        (75.0, 170.0),
        &[
          "cpu_start",
          "free_end",
          "proc_misc",
          "process_start",
          "free_mid",
          "temp_start",
        ],
      ),
      grid: written("div_line").unwrap_or_else(|| mix(panel, text, 0.15)),
      ground,
      is_file: true,
      line: pick("cpu_box", muted, MARK_CONTRAST, &[panel, ground]),
      muted,
      on_accent: written("mako_on_accent").unwrap_or(if is_dark(accent) { WHITE } else { BLACK }),
      panel,
      shadow: written("mako_shadow").unwrap_or_else(|| mix(ground, BLACK, if is_dark_panel { 0.5 } else { 0.18 })),
      strong: pick("title", text, TEXT_CONTRAST, &everywhere),
      text,
      warn: state(
        "mako_warn",
        own.warn,
        (18.0, 65.0),
        &["cpu_mid", "available_end", "available_mid", "temp_mid", "process_mid"],
      ),
      wash,
    }
  }

  pub fn light() -> Self {
    Self {
      accent: color(0x1f7a4d),
      accent_ink: color(0x1a6a42),
      bad: color(0xc02a2a),
      good: color(0x1a6a42),
      grid: color(0xc6d6d8),
      ground: color(0xd8e5e6),
      face: crate::fonts::Face::default(),
      gems: [
        0x1d5fb8, 0xa36a00, 0x1f7a4d, 0xc02667, 0xd9480f, 0x5b7a00, 0x007a85, 0x6b6259,
      ]
      .map(color),
      is_file: false,
      line: color(0x66838a),
      muted: color(0x48636b),
      on_accent: color(0xffffff),
      panel: color(0xf3f8f8),
      shadow: color(0xa9bcbf),
      strong: color(0x0a232b),
      text: color(0x12303a),
      warn: color(0xa8430a),
      wash: color(0xdce9e8),
    }
  }

  /// Mako's own colors for the dark or the light mode.
  pub fn own(is_dark: bool) -> Self {
    if is_dark { Self::dark() } else { Self::light() }
  }

  pub fn apply(&self, theme: &mut gpui_kit::component::Theme) {
    theme.accent = self.wash.into();
    theme.accent_foreground = self.strong.into();
    theme.background = self.ground.into();
    theme.blue = self.gems[0].into();
    theme.blue_light = self.gems[0].into();
    theme.border = self.line.into();
    theme.button = self.panel.into();
    theme.button_active = self.wash.into();
    theme.button_danger = self.bad.into();
    theme.button_danger_foreground = self.panel.into();
    theme.button_foreground = self.strong.into();
    theme.button_hover = self.wash.into();
    theme.button_secondary = self.ground.into();
    theme.button_secondary_active = self.wash.into();
    theme.button_secondary_foreground = self.strong.into();
    theme.button_secondary_hover = self.wash.into();
    theme.caret = self.accent.into();
    theme.cyan = self.gems[6].into();
    theme.cyan_light = self.gems[6].into();
    theme.danger = self.bad.into();
    theme.danger_foreground = self.panel.into();
    theme.foreground = self.text.into();
    theme.green = self.good.into();
    theme.green_light = self.good.into();
    theme.input = self.line.into();
    theme.link = self.accent_ink.into();
    theme.colors.list = self.panel.into();
    theme.list_active = self.wash.into();
    theme.list_even = self.ground.into();
    theme.list_highlight_foreground = self.accent_ink.into();
    theme.list_hover = self.wash.into();
    theme.magenta = self.gems[3].into();
    theme.magenta_light = self.gems[3].into();
    theme.muted = self.wash.into();
    theme.muted_foreground = self.muted.into();
    theme.popover = self.panel.into();
    theme.popover_foreground = self.text.into();
    theme.primary = self.accent.into();
    theme.primary_foreground = self.on_accent.into();
    theme.red = self.bad.into();
    theme.red_light = self.bad.into();
    theme.ring = self.accent_ink.into();
    theme.scrollbar = self.grid.into();
    theme.scrollbar_thumb = self.muted.into();
    theme.scrollbar_thumb_hover = self.text.into();
    theme.secondary = self.wash.into();
    theme.secondary_active = self.wash.into();
    theme.secondary_foreground = self.strong.into();
    theme.secondary_hover = self.wash.into();
    theme.selection = self.line.into();
    theme.slider_bar = self.accent.into();
    theme.slider_thumb = self.accent_ink.into();
    theme.tab_active_foreground = self.accent_ink.into();
    theme.tab_bar_segmented = self.ground.into();
    theme.tab_foreground = self.muted.into();
    theme.window_border = self.line.into();
    theme.yellow = self.warn.into();
    theme.yellow_light = self.warn.into();
  }

  pub fn close_ink(&self) -> Rgba {
    if contrast(self.text, self.bad) >= 2.0 {
      self.text
    } else {
      self.panel
    }
  }

  /// The colors of a palette by their names in a theme file.
  pub fn colors(&self) -> Vec<(&'static str, Rgba)> {
    let named = [
      ("main_bg", self.panel),
      ("mako_ground", self.ground),
      ("selected_bg", self.wash),
      ("cpu_box", self.line),
      ("div_line", self.grid),
      ("mako_shadow", self.shadow),
      ("main_fg", self.text),
      ("title", self.strong),
      ("inactive_fg", self.muted),
      ("mako_accent_ink", self.accent_ink),
      ("mako_on_accent", self.on_accent),
      ("hi_fg", self.accent),
      ("mako_good", self.good),
      ("mako_warn", self.warn),
      ("mako_bad", self.bad),
    ];
    let gems = GEM_NAMES.into_iter().zip(self.gems);
    named.into_iter().chain(gems).collect()
  }

  pub fn disabled<T: gpui_kit::Styled>(&self, item: T, opacity: f32) -> T {
    if self.is_file {
      item
        .bg(self.ground)
        .border_2()
        .border_color(self.line)
        .border_dashed()
        .text_color(self.muted)
    } else {
      item.opacity(opacity)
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

  pub fn is_dark(&self) -> bool {
    is_dark(self.panel)
  }

  pub fn old<T: gpui_kit::Styled>(&self, item: T) -> T {
    if self.is_file {
      item.border_l_4().border_color(self.line).border_dashed()
    } else {
      item.opacity(0.6)
    }
  }

  /// What fills a button: the color of text, thin enough to let the color behind it through.
  #[cfg_attr(
    not(test),
    expect(dead_code, reason = "the parts that use it come with the next changes")
  )]
  pub fn soft(&self) -> Rgba {
    Rgba {
      a: 0.1,
      ..self.text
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

  /// The size of text. The numbers are those of an older font, and this one is larger at the same size. A new part takes
  /// a size from `ui::text` instead.
  pub fn text_size(&self, pixels: f32) -> gpui_kit::Rems {
    crate::widget::scaled(pixels * 0.8)
  }

  /// A width that holds text.
  pub fn text_width(&self, pixels: f32) -> gpui_kit::Rems {
    crate::widget::scaled(pixels * self.face.width())
  }

  /// Moves a color toward white or black until it stands out from a panel. It keeps its hue.
  fn readable(&self, color: Rgba) -> Rgba {
    let target = if is_dark(self.panel) { WHITE } else { BLACK };
    toward(color, target, MARK_CONTRAST, &[self.panel])
  }
}

/// How bright a color looks, from 0 for black to 1 for white, as WCAG measures it.
pub fn brightness(color: Rgba) -> f32 {
  let linear = |part: f32| {
    if part <= 0.040_45 {
      part / 12.92
    } else {
      ((part + 0.055) / 1.055).powf(2.4)
    }
  };
  0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

pub fn contrast(one: Rgba, other: Rgba) -> f32 {
  let (one, other) = (brightness(one) + 0.05, brightness(other) + 0.05);
  one.max(other) / one.min(other)
}

/// A color as red, green and blue bytes.
pub fn hex(color: Rgba) -> u32 {
  [color.r, color.g, color.b].into_iter().fold(0, |bytes, part| {
    bytes << 8 | (part.clamp(0.0, 1.0) * 255.0).round() as u32
  })
}

/// Moves a color toward another by a share, to a color that a file can hold.
pub fn mix(from: Rgba, to: Rgba, share: f32) -> Rgba {
  let part = |from: f32, to: f32| ((from + (to - from) * share) * 255.0).round() / 255.0;
  Rgba {
    a: from.a,
    b: part(from.b, to.b),
    g: part(from.g, to.g),
    r: part(from.r, to.r),
  }
}

fn color(hex: u32) -> Rgba {
  gpui_kit::rgb(hex)
}

fn from_hsl(hue: f32, saturation: f32, lightness: f32) -> Rgba {
  let reach = saturation * lightness.min(1.0 - lightness);
  let part = |offset: f32| {
    let place = (offset + hue / 30.0) % 12.0;
    let part = lightness - reach * (place - 3.0).min(9.0 - place).clamp(-1.0, 1.0);
    (part * 255.0).round() / 255.0
  };
  Rgba {
    a: 1.0,
    b: part(4.0),
    g: part(8.0),
    r: part(0.0),
  }
}

/// The page behind a panel of this color.
fn ground_of(panel: Rgba) -> Rgba {
  if is_dark(panel) {
    return mix(panel, BLACK, 0.3);
  }
  let ground = mix(panel, BLACK, 0.07);
  if contrast(BLACK, ground) < TEXT_CONTRAST {
    mix(panel, WHITE, 0.07)
  } else {
    ground
  }
}

/// The hue of a color in degrees, and its saturation and lightness from 0 to 1.
fn hsl(color: Rgba) -> (f32, f32, f32) {
  let Rgba {
    b,
    g,
    r,
    ..
  } = color;
  let (most, least) = (r.max(g).max(b), r.min(g).min(b));
  let (lightness, spread) = ((most + least) / 2.0, most - least);
  if spread == 0.0 {
    return (0.0, 0.0, lightness);
  }
  let hue = if most == r {
    (g - b) / spread
  } else if most == g {
    (b - r) / spread + 2.0
  } else {
    (r - g) / spread + 4.0
  };
  let saturation = spread / (1.0 - (2.0 * lightness - 1.0).abs());
  ((hue * 60.0).rem_euclid(360.0), saturation, lightness)
}

/// Whether white stands out from this color more than black does.
fn is_dark(color: Rgba) -> bool {
  contrast(WHITE, color) > contrast(BLACK, color)
}

fn median(values: impl Iterator<Item = f32>) -> Option<f32> {
  let mut values: Vec<_> = values.collect();
  values.sort_by(f32::total_cmp);
  let middle = values.len() / 2;
  let upper = *values.get(middle)?;
  Some(if values.len() % 2 == 0 {
    (values[middle - 1] + upper) / 2.0
  } else {
    upper
  })
}

/// Moves the color of a marked row until it can be told from its panel, and text can be read on both.
fn readable_wash(wash: Rgba, panel: Rgba, target: Rgba, other_end: Rgba) -> Rgba {
  let (least, most) = WASH_CONTRAST;
  let steps = |from, to, count: u8| (0..=count).map(move |step| mix(from, to, f32::from(step) / f32::from(count)));
  let wash = steps(wash, panel, 20)
    .find(|wash| contrast(*wash, panel) <= most)
    .unwrap_or(panel);
  let wash = steps(wash, target, 20)
    .find(|wash| contrast(*wash, panel) >= least)
    .unwrap_or(wash);
  if contrast(target, wash) >= TEXT_CONTRAST {
    return wash;
  }
  // The panel is a middle gray, where a row nearer to the text would leave it no room.
  steps(panel, other_end, 50)
    .find(|wash| contrast(*wash, panel) >= least)
    .unwrap_or(wash)
}

/// Moves a color toward white or black until it has the contrast that it needs to all of these. When it never has, the
/// one that comes nearest counts.
fn toward(color: Rgba, target: Rgba, need: f32, behind: &[Rgba]) -> Rgba {
  let least = |color: Rgba| {
    let contrasts = behind.iter().map(|behind| contrast(color, *behind));
    contrasts.fold(f32::INFINITY, f32::min)
  };
  let steps = || (0..=20_u8).map(|step| mix(color, target, f32::from(step) / 20.0));
  steps()
    .find(|color| least(*color) >= need)
    .or_else(|| steps().max_by(|one, other| least(*one).total_cmp(&least(*other))))
    .unwrap_or(color)
}

#[cfg(test)]
mod tests {
  use std::path::{Path, PathBuf};

  use super::*;

  fn numbers(palette: &Palette) -> Vec<u32> {
    palette.colors().into_iter().map(|(_, color)| hex(color)).collect()
  }

  /// The palette of a theme with these lines, in the dark mode.
  fn palette(lines: &[(&str, &str)]) -> Palette {
    Palette::from_theme(&theme(lines), true)
  }

  fn theme(lines: &[(&str, &str)]) -> Theme {
    let source: String = lines
      .iter()
      .map(|(name, value)| format!("theme[{name}]=\"{value}\"\n"))
      .collect();
    Theme::parse(source.as_bytes()).unwrap()
  }

  /// The pairs that nobody can read, each with its contrast.
  fn unreadable(palette: &Palette) -> Vec<String> {
    let behind = [
      ("panel", palette.panel),
      ("ground", palette.ground),
      ("wash", palette.wash),
    ];
    let mut pairs = vec![("on accent", palette.on_accent, "accent", palette.accent, TEXT_CONTRAST)];
    for (name, color, need, count) in [
      ("text", palette.text, TEXT_CONTRAST, 3),
      ("strong", palette.strong, TEXT_CONTRAST, 3),
      ("muted", palette.muted, TEXT_CONTRAST, 3),
      ("accent ink", palette.accent_ink, TEXT_CONTRAST, 3),
      ("good", palette.good, TEXT_CONTRAST, 3),
      ("warn", palette.warn, TEXT_CONTRAST, 3),
      ("bad", palette.bad, TEXT_CONTRAST, 3),
      ("accent", palette.accent, MARK_CONTRAST, 3),
      ("line", palette.line, MARK_CONTRAST, 2),
    ]
    .into_iter()
    .chain(palette.gems.map(|gem| ("gem", gem, MARK_CONTRAST, 2)))
    {
      pairs.extend(
        behind[..count]
          .iter()
          .map(|(other, back)| (name, color, *other, *back, need)),
      );
    }
    let mut unreadable: Vec<_> = pairs
      .into_iter()
      .filter(|(_, color, _, back, need)| contrast(*color, *back) < *need)
      .map(|(name, color, other, back, _)| format!("{name} on {other}: {}", contrast(color, back)))
      .collect();
    let wash = contrast(palette.wash, palette.panel);
    if wash < WASH_CONTRAST.0 {
      unreadable.push(format!("wash on panel: {wash}"));
    }
    unreadable
  }

  mod from_theme {
    use pretty_assertions::assert_eq;

    use super::*;

    const DARK: (&str, &str) = ("main_bg", "#101820");
    const LIGHT: (&str, &str) = ("main_bg", "#f0f4f8");

    /// The themes of btop, by their names.
    fn btop() -> Vec<(String, Theme)> {
      let files = btop_files().into_iter();
      files
        .map(|(path, theme)| (path.file_stem().unwrap().to_str().unwrap().to_owned(), theme))
        .collect()
    }

    fn btop_files() -> Vec<(PathBuf, Theme)> {
      let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../config/tests-data/btop");
      let paths = folder.read_dir().unwrap().map(|entry| entry.unwrap().path());
      let themes: Vec<_> = paths
        .filter(|path| path.extension().is_some_and(|extension| extension == "theme"))
        .map(|path| {
          let theme = Theme::read(&path).unwrap();
          (path, theme)
        })
        .collect();
      assert_eq!(themes.len(), 49);
      themes
    }

    #[test]
    fn it_gives_a_state_only_a_color_whose_hue_says_the_same() {
      // A color to try, and whether it says good, warning and bad.
      for (value, fits) in [
        ("#40e060", [true, false, false]),
        ("#e0a040", [false, true, false]),
        ("#ff8090", [false, false, true]),
        ("#60a0ff", [false; 3]),
        // Too gray to say a thing.
        ("#a0b0a4", [false; 3]),
      ] {
        for (graph, place) in [
          ("cpu_start", 0),
          ("free_end", 0),
          ("proc_misc", 0),
          ("process_start", 0),
          ("free_mid", 0),
          ("temp_start", 0),
          ("cpu_mid", 1),
          ("available_end", 1),
          ("available_mid", 1),
          ("temp_mid", 1),
          ("process_mid", 1),
          ("cpu_end", 2),
          ("temp_end", 2),
          ("used_end", 2),
          ("used_mid", 2),
          ("process_end", 2),
          ("hi_fg", 2),
        ] {
          let palette = palette(&[DARK, (graph, value)]);
          let own = Palette::dark();
          let expected = if fits[place] {
            u32::from_str_radix(&value[1..], 16).unwrap()
          } else {
            hex([own.good, own.warn, own.bad][place])
          };
          let state = [palette.good, palette.warn, palette.bad][place];
          assert_eq!(hex(state), expected, "{graph} {value}");
        }
      }
    }

    #[test]
    fn it_gives_the_host_colors_the_saturation_of_the_graphs() {
      let saturation = |color: Rgba| (hsl(color).1 * 10.0).round() / 10.0;
      // The black and the white tell nothing.
      let graphs = [("cpu_start", "#408080"), ("cpu_mid", "#000000"), ("cpu_end", "#ffffff")];
      for (graph, expected) in [("#408080", 0.4), ("#339999", 0.5), ("#00ffff", 0.9)] {
        let graphs = [("temp_start", graph), ("temp_end", graph)];
        let palette = palette(&[&[DARK], &graphs[..]].concat());
        for (gem, own) in palette.gems.into_iter().zip(Palette::dark().gems).take(7) {
          let (gem, own) = (hsl(gem), hsl(own));
          assert!(
            (gem.0 - own.0).abs() < 3.0 && (gem.2 - own.2).abs() < 0.01,
            "{gem:?} {own:?}"
          );
          assert!((gem.1 - expected).abs() < 0.03, "{gem:?} {expected}");
        }
        assert_eq!(hex(palette.gems[7]), hex(Palette::dark().gems[7]));
      }
      assert_eq!(saturation(palette(&[&[DARK], &graphs[..]].concat()).gems[0]), 0.4);
      let none = palette(&[DARK]).gems.map(hex);
      assert_eq!(none, Palette::dark().gems.map(hex));
    }

    #[test]
    fn it_keeps_the_written_colors_of_a_file_for_mako() {
      let names: Vec<_> = Palette::dark().colors().into_iter().map(|(name, _)| name).collect();
      // All are nearly the same, so nobody can read a thing.
      let values: Vec<_> = (0..names.len())
        .map(|place| format!("#1010{:02x}", place + 16))
        .collect();
      let lines: Vec<_> = names.iter().copied().zip(values.iter().map(String::as_str)).collect();
      let expected: Vec<_> = (0..names.len() as u32).map(|place| 0x10_10_10 + place).collect();
      assert_eq!(numbers(&palette(&lines)), expected);
      // One name of Mako is enough, and what is missing can be read all the same.
      let palette = palette(&[DARK, ("main_fg", "#111921"), ("mako_shadow", "#ff0000")]);
      assert_eq!((hex(palette.text), hex(palette.shadow)), (0x11_19_21, 0xff_00_00));
      assert!(contrast(palette.muted, palette.panel) >= TEXT_CONTRAST);
      assert!(contrast(palette.strong, palette.panel) >= TEXT_CONTRAST);
    }

    #[test]
    fn it_makes_each_theme_of_btop_readable() {
      for (name, theme) in btop() {
        for is_dark_mode in [true, false] {
          let palette = Palette::from_theme(&theme, is_dark_mode);
          assert_eq!(unreadable(&palette), [""; 0], "{name}");
          let mut gems = palette.gems.map(hex);
          gems.sort_unstable();
          assert!(gems.windows(2).all(|pair| pair[0] != pair[1]), "{name}: {gems:x?}");
          let [good, warn, bad] = [palette.good, palette.warn, palette.bad].map(hex);
          assert!(good != warn && warn != bad && bad != good, "{name}");
        }
      }
    }

    #[test]
    fn it_makes_text_readable_on_every_gray() {
      for gray in 0..=255 {
        let panel = format!("#{gray:02x}");
        for wash in ["", "#000000", "#ffffff", "#808080", "#bb0040", "#ffe000"] {
          let palette = palette(&[("main_bg", &panel), ("selected_bg", wash), ("main_fg", "#80")]);
          assert_eq!(unreadable(&palette), [""; 0], "{panel} {wash}");
          assert_eq!(hex(palette.panel), gray * 0x01_01_01);
        }
      }
    }

    #[test]
    fn it_stays_the_same_after_a_save() {
      let saved = |palette: &Palette, text: Vec<u8>| {
        let read = Palette::from_theme(&Theme::parse(&text).unwrap(), true);
        assert_eq!(numbers(&read), numbers(palette));
      };
      let by_name = |palette: &Palette| {
        palette
          .colors()
          .into_iter()
          .map(|(name, color)| (name, hex(color)))
          .collect()
      };
      for own in [Palette::dark(), Palette::light()] {
        saved(&own, mako_config::new_theme(&by_name(&own)).into_bytes());
      }
      for (path, theme) in btop_files() {
        let palette = Palette::from_theme(&theme, true);
        let source = std::fs::read(path).unwrap();
        saved(&palette, mako_config::recolor(&source, &by_name(&palette)).unwrap());
      }
    }

    #[test]
    fn it_takes_the_colors_that_btop_shares() {
      let palette = palette(&[
        DARK,
        ("main_fg", "#f0f0f0"),
        ("title", "#fafafa"),
        ("inactive_fg", "#c0c0c0"),
        ("hi_fg", "#ffd000"),
        ("selected_bg", "#203040"),
        ("cpu_box", "#a0a0b0"),
        ("div_line", "#1a2430"),
      ]);
      let shown = [
        palette.panel,
        palette.text,
        palette.strong,
        palette.muted,
        palette.accent,
        palette.wash,
        palette.line,
        palette.grid,
      ];
      assert_eq!(
        shown.map(hex),
        [
          0x10_18_20, 0xf0_f0_f0, 0xfa_fa_fa, 0xc0_c0_c0, 0xff_d0_00, 0x20_30_40, 0xa0_a0_b0, 0x1a_24_30
        ]
      );
    }

    #[test]
    fn it_works_out_what_is_missing() {
      let bare = |lines: &[(&str, &str)], is_dark_mode| Palette::from_theme(&theme(lines), is_dark_mode);
      // Without a background the mode decides.
      for (is_dark_mode, own) in [(true, Palette::dark()), (false, Palette::light())] {
        let palette = bare(&[("cpu_start", "#80")], is_dark_mode);
        assert_eq!(
          [palette.panel, palette.ground].map(hex),
          [own.panel, own.ground].map(hex)
        );
      }
      // With one, the background does.
      for (panel, own, ground, shadow) in [
        (DARK, Palette::dark(), 0x0b1116, 0x06090b),
        (LIGHT, Palette::light(), 0xdfe3e7, 0xb7babd),
      ] {
        for is_dark_mode in [true, false] {
          let palette = bare(&[panel], is_dark_mode);
          assert_eq!([palette.ground, palette.shadow].map(hex), [ground, shadow]);
          // Each of these also moves until it can be read.
          let (target, other_end) = if is_dark(palette.panel) {
            (WHITE, BLACK)
          } else {
            (BLACK, WHITE)
          };
          let wash = readable_wash(mix(palette.panel, own.accent, 0.2), palette.panel, target, other_end);
          let behind = [palette.panel, palette.ground, wash];
          let moved = |color, need| hex(toward(color, target, need, &behind));
          assert_eq!(hex(palette.wash), hex(wash));
          assert_eq!(hex(palette.text), moved(own.text, TEXT_CONTRAST));
          assert_eq!(hex(palette.muted), moved(own.muted, TEXT_CONTRAST));
          assert_eq!(hex(palette.accent), moved(own.accent, MARK_CONTRAST));
          assert_eq!(hex(palette.strong), hex(palette.text));
          assert_eq!(hex(palette.accent_ink), moved(palette.accent, TEXT_CONTRAST));
          assert_eq!(hex(palette.line), hex(palette.muted));
          assert_eq!(hex(palette.grid), hex(mix(palette.panel, palette.text, 0.15)));
        }
      }
      // Black has no room on a page that is darker than this one.
      assert_eq!(hex(palette(&[("main_bg", "#7a")]).ground), 0x83_83_83);
      for (accent, ink) in [("#ffd000", 0x00_00_00), ("#8a5a80", 0xff_ff_ff)] {
        let palette = palette(&[DARK, ("hi_fg", accent)]);
        assert_eq!(hex(palette.on_accent), ink);
      }
    }
  }

  mod palette {
    use super::*;

    mod apply {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_colors_the_parts_of_the_kit() {
        for palette in [Palette::dark(), Palette::light(), palette(&[("main_bg", "#2e3440")])] {
          let mut theme = gpui_kit::component::Theme::default();
          palette.apply(&mut theme);
          assert_eq!(hex(theme.accent.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.accent_foreground.to_rgb()), hex(palette.strong));
          assert_eq!(hex(theme.background.to_rgb()), hex(palette.ground));
          assert_eq!(hex(theme.blue.to_rgb()), hex(palette.gems[0]));
          assert_eq!(hex(theme.blue_light.to_rgb()), hex(palette.gems[0]));
          assert_eq!(hex(theme.border.to_rgb()), hex(palette.line));
          assert_eq!(hex(theme.button.to_rgb()), hex(palette.panel));
          assert_eq!(hex(theme.button_active.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.button_danger.to_rgb()), hex(palette.bad));
          assert_eq!(hex(theme.button_danger_foreground.to_rgb()), hex(palette.panel));
          assert_eq!(hex(theme.button_foreground.to_rgb()), hex(palette.strong));
          assert_eq!(hex(theme.button_hover.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.button_secondary.to_rgb()), hex(palette.ground));
          assert_eq!(hex(theme.button_secondary_active.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.button_secondary_foreground.to_rgb()), hex(palette.strong));
          assert_eq!(hex(theme.button_secondary_hover.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.caret.to_rgb()), hex(palette.accent));
          assert_eq!(hex(theme.cyan.to_rgb()), hex(palette.gems[6]));
          assert_eq!(hex(theme.cyan_light.to_rgb()), hex(palette.gems[6]));
          assert_eq!(hex(theme.danger.to_rgb()), hex(palette.bad));
          assert_eq!(hex(theme.danger_foreground.to_rgb()), hex(palette.panel));
          assert_eq!(hex(theme.foreground.to_rgb()), hex(palette.text));
          assert_eq!(hex(theme.green.to_rgb()), hex(palette.good));
          assert_eq!(hex(theme.green_light.to_rgb()), hex(palette.good));
          assert_eq!(hex(theme.input.to_rgb()), hex(palette.line));
          assert_eq!(hex(theme.link.to_rgb()), hex(palette.accent_ink));
          assert_eq!(hex(theme.colors.list.to_rgb()), hex(palette.panel));
          assert_eq!(hex(theme.list_active.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.list_even.to_rgb()), hex(palette.ground));
          assert_eq!(hex(theme.list_highlight_foreground.to_rgb()), hex(palette.accent_ink));
          assert_eq!(hex(theme.list_hover.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.magenta.to_rgb()), hex(palette.gems[3]));
          assert_eq!(hex(theme.magenta_light.to_rgb()), hex(palette.gems[3]));
          assert_eq!(hex(theme.muted.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.muted_foreground.to_rgb()), hex(palette.muted));
          assert_eq!(hex(theme.popover.to_rgb()), hex(palette.panel));
          assert_eq!(hex(theme.popover_foreground.to_rgb()), hex(palette.text));
          assert_eq!(hex(theme.primary.to_rgb()), hex(palette.accent));
          assert_eq!(hex(theme.primary_foreground.to_rgb()), hex(palette.on_accent));
          assert_eq!(hex(theme.red.to_rgb()), hex(palette.bad));
          assert_eq!(hex(theme.red_light.to_rgb()), hex(palette.bad));
          assert_eq!(hex(theme.ring.to_rgb()), hex(palette.accent_ink));
          assert_eq!(hex(theme.scrollbar.to_rgb()), hex(palette.grid));
          assert_eq!(hex(theme.scrollbar_thumb.to_rgb()), hex(palette.muted));
          assert_eq!(hex(theme.scrollbar_thumb_hover.to_rgb()), hex(palette.text));
          assert_eq!(hex(theme.secondary.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.secondary_active.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.secondary_foreground.to_rgb()), hex(palette.strong));
          assert_eq!(hex(theme.secondary_hover.to_rgb()), hex(palette.wash));
          assert_eq!(hex(theme.selection.to_rgb()), hex(palette.line));
          assert_eq!(hex(theme.slider_bar.to_rgb()), hex(palette.accent));
          assert_eq!(hex(theme.slider_thumb.to_rgb()), hex(palette.accent_ink));
          assert_eq!(hex(theme.tab_active_foreground.to_rgb()), hex(palette.accent_ink));
          assert_eq!(hex(theme.tab_bar_segmented.to_rgb()), hex(palette.ground));
          assert_eq!(hex(theme.tab_foreground.to_rgb()), hex(palette.muted));
          assert_eq!(hex(theme.window_border.to_rgb()), hex(palette.line));
          assert_eq!(hex(theme.yellow.to_rgb()), hex(palette.warn));
          assert_eq!(hex(theme.yellow_light.to_rgb()), hex(palette.warn));
        }
      }
    }

    mod close_ink {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_changes_the_sign_only_when_it_would_be_hard_to_read() {
        assert_eq!(Palette::light().close_ink(), Palette::light().text);
        // The bad color of the dark palette is too light for its text.
        assert_eq!(Palette::dark().close_ink(), Palette::dark().panel);
        for mut palette in [Palette::dark(), Palette::light()] {
          palette.bad = palette.ground;
          assert_eq!(palette.close_ink(), palette.text);
          palette.bad = palette.text;
          assert_eq!(palette.close_ink(), palette.panel);
        }
      }
    }

    mod dark {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_its_colors() {
        assert_eq!(
          numbers(&Palette::dark()),
          [
            0x1d353f, 0x14272f, 0x2b4954, 0x6b909a, 0x36535e, 0x0b181e, 0xeaf4f3, 0xffffff, 0xa9c0c4, 0xa5eba3,
            0x10231a, 0x8fe08d, 0x7be3ac, 0xffb37a, 0xff9797, 0x6cc6ff, 0xffc83d, 0x6ee7a8, 0xff8fb3, 0xff7f50,
            0xb8e04a, 0x35d0c5, 0xe8dcc0
          ]
        );
      }
    }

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

      #[test]
      fn it_shows_a_custom_color_on_every_gray() {
        for gray in 0..=255 {
          let panel = color(gray * 0x01_01_01);
          let palette = Palette {
            panel,
            ..Palette::dark()
          };
          for custom in [0x00_00_00, 0x80_80_80, 0xa0_a0_a0, 0xff_ff_ff, 0x00_00_ff, 0xff_e0_00] {
            let shown = contrast(palette.gem(Gem::Custom(custom)), panel);
            assert!(shown >= MARK_CONTRAST, "{custom:x} on {gray:x}: {shown}");
          }
        }
      }
    }

    mod light {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_its_colors() {
        assert_eq!(
          numbers(&Palette::light()),
          [
            0xf3f8f8, 0xd8e5e6, 0xdce9e8, 0x66838a, 0xc6d6d8, 0xa9bcbf, 0x12303a, 0x0a232b, 0x48636b, 0x1a6a42,
            0xffffff, 0x1f7a4d, 0x1a6a42, 0xa8430a, 0xc02a2a, 0x1d5fb8, 0xa36a00, 0x1f7a4d, 0xc02667, 0xd9480f,
            0x5b7a00, 0x007a85, 0x6b6259
          ]
        );
      }
    }

    mod own {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_can_be_read() {
        for is_dark in [true, false] {
          assert_eq!(unreadable(&Palette::own(is_dark)), [""; 0]);
        }
      }
    }

    mod soft {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_is_a_tenth_of_the_text_and_no_name_in_a_file() {
        for palette in [
          Palette::dark(),
          Palette::light(),
          palette(&[("main_bg", "#2e3440"), ("main_fg", "#eceff4")]),
        ] {
          assert_eq!((hex(palette.soft()), palette.soft().a), (hex(palette.text), 0.1));
          assert_eq!(palette.colors().len(), 23);
        }
      }
    }
  }
}
