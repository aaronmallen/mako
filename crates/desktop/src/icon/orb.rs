#[cfg(target_os = "linux")]
pub mod dock;
#[cfg(windows)]
pub mod shortcuts;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

use std::rc::Rc;

use gpui_kit::{Bounds, IntoElement, Rgba, Styled, Window, canvas, fill, point, px, rgb, size};
use mako_config::Gem;

use crate::palette::{Palette, brightness, hex, mix};

const GREEN: [u32; 6] = [0x0f_6a_34, 0x1f_9a_43, 0x49_cc_41, 0x93_ec_52, 0xd4_ff_9a, 0xe2_ff_b0];

pub struct Orb {
  #[cfg(target_os = "linux")]
  pub dock: dock::Dock,
  pub failed: bool,
  pixels: Rc<image::RgbaImage>,
  #[cfg(windows)]
  pub shortcuts: shortcuts::Shortcuts,
  #[cfg(windows)]
  windows: windows::Icons,
  #[cfg(target_os = "linux")]
  pub x11: bool,
}

impl Orb {
  pub fn new(color: Option<Gem>, _window: &Window) -> Self {
    let mut orb = Self {
      #[cfg(target_os = "linux")]
      dock: dock::Dock::new(dock::Files::new()),
      failed: false,
      pixels: Rc::default(),
      #[cfg(windows)]
      shortcuts: shortcuts::Shortcuts::new(),
      #[cfg(windows)]
      windows: windows::Icons::default(),
      #[cfg(target_os = "linux")]
      x11: false,
    };
    orb.change(color, _window);
    orb
  }

  pub fn change(&mut self, color: Option<Gem>, _window: &Window) {
    self.pixels = Rc::new(
      picture(color, 32)
        .inspect_err(|error| log::error!("cannot draw the orb: {error}"))
        .unwrap_or_default(),
    );
    #[cfg(target_os = "macos")]
    let failed = match png(color) {
      Ok(data) => !crate::set_dock_icon(&data),
      Err(error) => {
        log::error!("cannot make the Dock image: {error}");
        true
      }
    };
    #[cfg(target_os = "linux")]
    let x11 = x11::id(_window);
    #[cfg(target_os = "linux")]
    let failed = x11.is_some_and(|id| {
      x11::set(id, color)
        .inspect_err(|error| log::error!("cannot set the X11 icon: {error}"))
        .is_err()
    });
    #[cfg(windows)]
    let failed = self
      .windows
      .set(_window, color)
      .inspect_err(|error| log::error!("cannot set the Windows icons: {error}"))
      .is_err();
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let failed = false;
    self.failed = failed;
    #[cfg(target_os = "linux")]
    {
      self.x11 = x11.is_some();
    }
  }

  /// Whether the last change did not reach all places, so that the same color is worth another try.
  pub fn has_failed(&self) -> bool {
    #[cfg(target_os = "linux")]
    let has_failed = self.failed || self.dock.failed;
    #[cfg(windows)]
    let has_failed = self.failed || self.shortcuts.has_failed();
    #[cfg(not(any(target_os = "linux", windows)))]
    let has_failed = self.failed;
    has_failed
  }

  pub fn header(&self) -> impl IntoElement + use<> {
    let pixels = self.pixels.clone();
    canvas(
      |_, _, _| (),
      move |bounds, (), window, _| {
        for (x, y, pixel) in pixels.enumerate_pixels() {
          if pixel[3] != 0 {
            let origin = bounds.origin + point(px(x as f32), px(y as f32));
            window.paint_quad(fill(
              Bounds::new(origin, size(px(1.0), px(1.0))),
              gpui_kit::rgba(u32::from_be_bytes(pixel.0)),
            ));
          }
        }
      },
    )
    .flex_none()
    .size(px(32.0))
  }

  /// What Options says about where the color shows.
  pub fn hint(&self, _color: Option<Gem>) -> &'static str {
    #[cfg(target_os = "linux")]
    let hint = match self.dock.home {
      dock::Home::AppImage if _color.is_none() => {
        "Also in the dock. For that, any color but Mako green adds Mako to your app menu"
      }
      dock::Home::AppImage => {
        "Also in the dock and your app menu, and it stays there when Mako quits. Mako green takes Mako out of the menu"
      }
      dock::Home::Foreign => {
        "Only in Mako's window. The dock keeps its icon, because Mako did not make the launcher there"
      }
      dock::Home::Missing if self.x11 => {
        "Also in the taskbar while Mako runs. It does not stay, because Mako is not installed here"
      }
      dock::Home::Missing => "Only in Mako's window. The dock keeps its icon, because Mako is not installed here",
      dock::Home::Package => "Also in the dock, and it stays there when Mako quits",
    };
    #[cfg(windows)]
    let hint = self.shortcuts.hint();
    #[cfg(not(any(target_os = "linux", windows)))]
    let hint = "Also in the Dock while Mako runs. Mako green is back when it quits";
    hint
  }

  /// What did not get the color, and what to do about it.
  pub fn warning(&self, _color: Option<Gem>) -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    if self.dock.failed {
      return Some(if _color.is_some() {
        "The dock still has the old color: Mako could not write its launcher. The log says why. Pick the color again to \
          try once more."
      } else {
        "The dock may keep the old color: Mako could not remove its launcher. The log says why. Pick Mako green again \
          to try once more."
      });
    }
    #[cfg(windows)]
    if let Some(words) = self.shortcuts.warning(_color) {
      return Some(words);
    }
    self
      .failed
      .then_some("The system did not take the new color. The icon has not changed.")
  }
}

pub fn picture(color: Option<Gem>, edge: u32) -> image::ImageResult<image::RgbaImage> {
  let source: &[u8] = match edge {
    32 => include_bytes!("../../assets/icons/32x32.png"),
    128 => include_bytes!("../../assets/icons/128x128.png"),
    256 => include_bytes!("../../assets/icons/256x256.png"),
    _ => include_bytes!("../../assets/icons/512x512.png"),
  };
  let mut image = image::load_from_memory(source)?.into_rgba8();
  if color.is_some() {
    let colors = shades(color).map(|c| (hex(c) << 8 | 255).to_be_bytes());
    for pixel in image.pixels_mut() {
      if let Some(index) = GREEN
        .iter()
        .position(|&green| green == u32::from_be_bytes(pixel.0) >> 8)
      {
        pixel.0 = colors[index];
      }
    }
  }
  Ok(if edge == image.width() {
    image
  } else {
    image::imageops::resize(&image, edge, edge, image::imageops::FilterType::Nearest)
  })
}

pub fn shades(color: Option<Gem>) -> [Rgba; 6] {
  let base = match color {
    None => return GREEN.map(rgb),
    Some(Gem::Custom(value)) => rgb(value),
    Some(gem) => Palette::dark().gem(gem),
  };
  let (black, white) = (rgb(0), rgb(0xff_ff_ff));
  let level = brightness(base);
  let body = if level < 0.12 {
    mix(base, white, 0.3)
  } else if level > 0.75 {
    mix(base, black, 0.22)
  } else {
    base
  };
  [
    mix(body, black, 0.6),
    mix(body, black, 0.32),
    body,
    mix(body, white, 0.35),
    mix(body, white, 0.65),
    mix(body, white, 0.78),
  ]
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn png(color: Option<Gem>) -> image::ImageResult<Vec<u8>> {
  let mut bytes = std::io::Cursor::new(Vec::new());
  picture(color, 512)?.write_to(&mut bytes, image::ImageFormat::Png)?;
  Ok(bytes.into_inner())
}

#[cfg(test)]
mod tests {
  use super::*;

  mod picture {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_colors_only_the_liquid() {
      let original = image::load_from_memory(include_bytes!("../../assets/icons/32x32.png"))
        .unwrap()
        .into_rgba8();
      assert_eq!(picture(None, 32).unwrap(), original);
      for gem in Gem::ALL
        .into_iter()
        .chain([Gem::Custom(0), Gem::Custom(0xff_ff_ff), Gem::Custom(0x80_80_80)])
      {
        let colors = shades(Some(gem)).map(hex);
        let changed = picture(Some(gem), 32).unwrap();
        for (before, after) in original.pixels().zip(changed.pixels()) {
          let old = u32::from_be_bytes(before.0);
          let expected = GREEN
            .iter()
            .position(|&c| c == old >> 8)
            .map_or(old, |i| colors[i] << 8 | 255);
          assert_eq!(u32::from_be_bytes(after.0), expected);
        }
      }
    }
  }

  mod png {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_the_pixels_of_the_original() {
      let original = image::load_from_memory(include_bytes!("../../assets/icons/512x512.png"))
        .unwrap()
        .into_rgba8();
      assert_eq!(
        image::load_from_memory(&png(None).unwrap()).unwrap().into_rgba8(),
        original
      );
    }
  }

  mod shades {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_moves_the_extremes_toward_gray() {
      for (value, body) in [(0, 0x4d_4d_4d), (0xff_ff_ff, 0xc7_c7_c7), (0x80_80_80, 0x80_80_80)] {
        assert_eq!(hex(shades(Some(Gem::Custom(value)))[2]), body);
      }
    }
  }
}
