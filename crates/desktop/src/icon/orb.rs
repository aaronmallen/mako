#[cfg(target_os = "linux")]
pub mod dock;
#[cfg(windows)]
pub mod shortcuts;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

use std::sync::Arc;

use gpui_kit::{IntoElement, RenderImage, Rgba, Styled, Window, img, px, rgb};
use mako_config::Gem;
use resvg::{tiny_skia, usvg};

use crate::palette::{Palette, brightness, hex, mix};

const GREEN: [u32; 6] = [0x0f_6a_34, 0x1f_9a_43, 0x49_cc_41, 0x93_ec_52, 0xd4_ff_9a, 0xe2_ff_b0];
/// How wide the orb in the header is.
const HEADER: u32 = 34;

pub struct Orb {
  color: Option<Gem>,
  #[cfg(target_os = "linux")]
  pub dock: dock::Dock,
  pub failed: bool,
  /// The orb in the header, drawn for the pixels of the screen.
  pub header: Arc<RenderImage>,
  #[cfg(windows)]
  pub shortcuts: shortcuts::Shortcuts,
  #[cfg(windows)]
  windows: windows::Icons,
  #[cfg(target_os = "linux")]
  pub x11: bool,
}

impl Orb {
  pub fn new(color: Option<Gem>, window: &Window) -> Self {
    let mut orb = Self {
      color,
      #[cfg(target_os = "linux")]
      dock: dock::Dock::new(dock::Files::new()),
      failed: false,
      header: Arc::new(RenderImage::new(Vec::new())),
      #[cfg(windows)]
      shortcuts: shortcuts::Shortcuts::new(),
      #[cfg(windows)]
      windows: windows::Icons::default(),
      #[cfg(target_os = "linux")]
      x11: false,
    };
    orb.change(color, window);
    orb
  }

  pub fn change(&mut self, color: Option<Gem>, window: &Window) {
    self.color = color;
    self.header = in_header(color, window);
    #[cfg(target_os = "macos")]
    let failed = match png(color) {
      Ok(data) => !crate::set_dock_icon(&data),
      Err(error) => {
        log::error!("cannot make the Dock image: {error}");
        true
      }
    };
    #[cfg(target_os = "linux")]
    let x11 = x11::id(window);
    #[cfg(target_os = "linux")]
    let failed = x11.is_some_and(|id| {
      x11::set(id, color)
        .inspect_err(|error| log::error!("cannot set the X11 icon: {error}"))
        .is_err()
    });
    #[cfg(windows)]
    let failed = self
      .windows
      .set(window, color)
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

  /// Draws the orb in the header again when the window came to a screen with another scale.
  pub fn fit(&mut self, window: &Window) {
    if self.header.size(0).width.0 != header_edge(window) as i32 {
      self.header = in_header(self.color, window);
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
    img(self.header.clone()).flex_none().size(px(HEADER as f32))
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

/// The orb for an icon of this many pixels.
pub fn picture(color: Option<Gem>, edge: u32) -> image::ImageResult<image::RgbaImage> {
  render(&drawing(color, edge), edge)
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

/// The orb as an SVG, with fewer parts the smaller it shows.
fn drawing(color: Option<Gem>, size: u32) -> String {
  const HEAD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><clipPath id="c"><circle cx="32" cy="32" r="30"/></clipPath>"#;
  let [_, deep, body, edge, bubble, _] = shades(color).map(|shade| format!("#{:06x}", hex(shade)));
  if size < 24 {
    return format!(
      r##"{HEAD}<g clip-path="url(#c)"><path d="M0 0h64v64H0z" fill="#2d625b"/><path d="M-2 33C8 21 18 22 29 30S48 42 66 32V66H-2z" fill="{body}"/></g><circle cx="21" cy="17" r="5.5" fill="#effff9"/></svg>"##
    );
  }
  let (line, bubbles, glass) = if size <= 64 {
    (
      3,
      String::new(),
      r##"<path d="M13.2 20.4A22 22 0 0 1 21 13" fill="none" stroke="#effff9" stroke-width="5.5" stroke-linecap="round"/>"##,
    )
  } else {
    (
      2,
      format!(
        r#"<g fill="{bubble}"><circle cx="21" cy="42" r="2.4"/><circle cx="29" cy="50" r="1.6"/><circle cx="43" cy="47" r="2"/></g>"#
      ),
      r##"<circle cx="32" cy="32" r="29.2" fill="none" stroke="#a9e8d8" stroke-opacity=".38" stroke-width="1.6"/><path d="M12.2 20.6A23 23 0 0 1 21.5 11.6" fill="none" stroke="#effff9" stroke-width="4" stroke-linecap="round"/><circle cx="28.4" cy="9.4" r="2" fill="#effff9"/>"##,
    )
  };
  format!(
    r##"{HEAD}<linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#2d625b"/><stop offset="1" stop-color="#163633"/></linearGradient><linearGradient id="l" x1="0" y1="0" x2="0" y2="1"><stop offset=".45" stop-color="{body}"/><stop offset="1" stop-color="{deep}"/></linearGradient><g clip-path="url(#c)"><path d="M0 0h64v64H0z" fill="url(#g)"/><path d="M-2 36C10 40 20 34 32 29S54 20 66 27V66H-2z" fill="{deep}"/><path d="M-2 31C7 20 17 20 27 28S46 44 66 32V66H-2z" fill="url(#l)"/><path d="M-2 31C7 20 17 20 27 28S46 44 66 32" fill="none" stroke="{edge}" stroke-width="{line}"/>{bubbles}</g>{glass}</svg>"##
  )
}

/// How many pixels of the screen the orb in the header is wide.
fn header_edge(window: &Window) -> u32 {
  (HEADER as f32 * window.scale_factor()).round() as u32
}

fn in_header(color: Option<Gem>, window: &Window) -> Arc<RenderImage> {
  let mut image = render(&drawing(color, HEADER), header_edge(window))
    .inspect_err(|error| log::error!("cannot draw the orb: {error}"))
    .unwrap_or_default();
  // gpui takes blue first.
  for pixel in image.pixels_mut() {
    pixel.0.swap(0, 2);
  }
  Arc::new(RenderImage::new([image::Frame::new(image)]))
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn png(color: Option<Gem>) -> image::ImageResult<Vec<u8>> {
  let mut bytes = std::io::Cursor::new(Vec::new());
  picture(color, 512)?.write_to(&mut bytes, image::ImageFormat::Png)?;
  Ok(bytes.into_inner())
}

/// Draws an SVG on a square of this many pixels.
fn render(svg: &str, edge: u32) -> image::ImageResult<image::RgbaImage> {
  let wrong = |error: String| image::ImageError::IoError(std::io::Error::other(error));
  let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).map_err(|error| wrong(error.to_string()))?;
  let mut pixels = tiny_skia::Pixmap::new(edge, edge).ok_or_else(|| wrong(format!("no picture is {edge} wide")))?;
  let scale = edge as f32 / tree.size().width();
  resvg::render(
    &tree,
    tiny_skia::Transform::from_scale(scale, scale),
    &mut pixels.as_mut(),
  );
  image::RgbaImage::from_raw(edge, edge, pixels.take_demultiplied())
    .ok_or_else(|| wrong("the picture has the wrong size".into()))
}

#[cfg(test)]
mod tests {
  use super::*;

  mod drawing {
    use pretty_assertions::{assert_eq, assert_ne};

    use super::*;

    #[test]
    fn it_has_fewer_parts_at_smaller_sizes() {
      let [flat, simple, full] = [16, 34, 512].map(|size| drawing(None, size));
      assert_eq!([drawing(None, 23), drawing(None, 24)], [flat.clone(), simple.clone()]);
      assert_eq!([drawing(None, 64), drawing(None, 65)], [simple.clone(), full.clone()]);
      assert_ne!(flat, simple);
      assert_ne!(simple, full);
    }
  }

  mod picture {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_colors_only_the_liquid() {
      // On the canvas of 64: the glass, the two lights on it and its rim.
      const GLASS: [(u32, u32); 4] = [(32, 14), (28, 9), (16, 15), (32, 3)];
      let at = |image: &image::RgbaImage, (x, y): (u32, u32)| image.get_pixel(x * 8, y * 8).0;
      let green = picture(None, 512).unwrap();
      for color in Gem::ALL
        .into_iter()
        .map(Some)
        .chain([None, Some(Gem::Custom(0)), Some(Gem::Custom(0xff_ff_ff))])
      {
        let image = picture(color, 512).unwrap();
        let shades = shades(color).map(|shade| (hex(shade) << 8 | 255).to_be_bytes());
        // The back wave, the front one, its edge and a bubble.
        let liquid = [(48, 29), (12, 32), (27, 28), (21, 42)].map(|place| at(&image, place));
        assert_eq!(liquid, [shades[1], shades[2], shades[3], shades[4]]);
        assert_eq!(
          GLASS.map(|place| at(&image, place)),
          GLASS.map(|place| at(&green, place))
        );
      }
    }

    #[test]
    fn it_is_what_the_icon_files_hold() {
      for (edge, file) in [
        (32, &include_bytes!("../../assets/icons/32x32.png")[..]),
        (128, include_bytes!("../../assets/icons/128x128.png")),
        (256, include_bytes!("../../assets/icons/256x256.png")),
        (512, include_bytes!("../../assets/icons/512x512.png")),
      ] {
        let file = image::load_from_memory(file).unwrap().into_rgba8();
        let image = picture(None, edge).unwrap();
        assert_eq!(file.dimensions(), image.dimensions());
        // Another processor may round a pixel the other way, which counts for less the clearer the pixel is.
        for (old, new) in file.pixels().zip(image.pixels()) {
          for (left, right) in old.0.into_iter().zip(new.0) {
            assert!(
              u32::from(left.abs_diff(right)) * u32::from(new[3]) <= 2 * 255,
              "{old:?} {new:?}"
            );
          }
        }
      }
    }

    #[test]
    fn it_has_smooth_edges_at_every_size() {
      for edge in [16, 20, 24, 32, 34, 48, 51, 68, 128, 256, 512] {
        let image = picture(None, edge).unwrap();
        assert_eq!(image.dimensions(), (edge, edge));
        assert_eq!(image.get_pixel(0, 0)[3], 0);
        assert!(image.pixels().any(|pixel| (1..255).contains(&pixel[3])), "{edge}");
      }
    }
  }

  mod png {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_the_pixels_of_the_picture() {
      assert_eq!(
        image::load_from_memory(&png(None).unwrap()).unwrap().into_rgba8(),
        picture(None, 512).unwrap()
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
