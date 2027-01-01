//! Whether the system asks for less motion.

use gpui_kit::{App, Window};

/// Takes the setting over from the system, where Mako can read it.
pub fn follow(window: &Window, cx: &mut App) {
  if let Some(is_less) = is_less(window) {
    cx.set_reduce_motion(is_less);
  }
}

#[cfg(target_os = "linux")]
fn is_less(window: &Window) -> Option<bool> {
  use raw_window_handle::{HasWindowHandle, RawWindowHandle};

  // On Wayland only D-Bus gives the setting, and Mako has no library of its own for that.
  let handle = HasWindowHandle::window_handle(window).ok()?.as_raw();
  matches!(handle, RawWindowHandle::Xcb(_) | RawWindowHandle::Xlib(_)).then(x11::is_less)?
}

#[cfg(target_os = "macos")]
fn is_less(_: &Window) -> Option<bool> {
  Some(objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion())
}

#[cfg(windows)]
fn is_less(_: &Window) -> Option<bool> {
  use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};

  let mut has_motion = 1_i32;
  // SAFETY: this action writes one BOOL, which has the size of an i32.
  let is_read = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut has_motion).cast(), 0) };
  (is_read != 0).then_some(has_motion == 0)
}

#[cfg(target_os = "linux")]
mod x11 {
  use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};

  /// What the settings of the desktop say, by the XSETTINGS protocol. A desktop without them says nothing.
  pub(super) fn is_less() -> Option<bool> {
    let (server, screen) = x11rb::connect(None).ok()?;
    let atom = |name: &str| Some(server.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom);
    let selection = atom(&format!("_XSETTINGS_S{screen}"))?;
    let owner = server.get_selection_owner(selection).ok()?.reply().ok()?.owner;
    let settings = server.get_property(
      false,
      owner,
      atom("_XSETTINGS_SETTINGS")?,
      AtomEnum::ANY,
      0,
      u32::MAX / 4,
    );
    Some(number(&settings.ok()?.reply().ok()?.value, b"Gtk/EnableAnimations")? == 0)
  }

  /// The setting with this name, if it is a number.
  fn number(settings: &[u8], name: &[u8]) -> Option<u32> {
    let is_big = *settings.first()? == 1;
    let word = |at: usize| {
      let bytes = settings.get(at..at + 4)?.try_into().ok()?;
      Some(if is_big {
        u32::from_be_bytes(bytes)
      } else {
        u32::from_le_bytes(bytes)
      })
    };
    let mut at = 12;
    for _ in 0..word(8)? {
      let kind = *settings.get(at)?;
      let length = settings.get(at + 2..at + 4)?.try_into().ok()?;
      let length = usize::from(if is_big {
        u16::from_be_bytes(length)
      } else {
        u16::from_le_bytes(length)
      });
      let is_it = settings.get(at + 4..at + 4 + length)? == name;
      // The name fills whole words, and the number of its last change follows.
      let value = at + 4 + length.next_multiple_of(4) + 4;
      if is_it {
        return (kind == 0).then(|| word(value))?;
      }
      at = value
        + match kind {
          0 => 4,
          1 => 4 + (word(value)? as usize).next_multiple_of(4),
          2 => 8,
          _ => return None,
        };
    }
    None
  }

  #[cfg(test)]
  mod tests {
    use super::*;

    mod number {
      use pretty_assertions::assert_eq;

      use super::*;

      /// A text, a color and the number that Mako looks for, as a desktop writes them.
      fn settings(is_big: bool) -> Vec<u8> {
        let word = |value: u32| {
          if is_big {
            value.to_be_bytes()
          } else {
            value.to_le_bytes()
          }
        };
        let head = |kind: u8, name: &str| {
          let length = name.len() as u16;
          let length = if is_big {
            length.to_be_bytes()
          } else {
            length.to_le_bytes()
          };
          let mut head = vec![kind, 0, length[0], length[1]];
          head.extend(name.bytes());
          head.resize(head.len().next_multiple_of(4), 0);
          head.extend(word(7));
          head
        };
        let parts = [
          vec![u8::from(is_big), 0, 0, 0],
          word(1).into(),
          word(3).into(),
          head(1, "Net/ThemeName"),
          word(5).into(),
          b"Plain\0\0\0".to_vec(),
          head(2, "Some/Color"),
          vec![0; 8],
          head(0, "Gtk/EnableAnimations"),
          word(1).into(),
        ];
        parts.concat()
      }

      #[test]
      fn it_finds_the_number_in_both_orders_of_bytes() {
        for is_big in [false, true] {
          assert_eq!(number(&settings(is_big), b"Gtk/EnableAnimations"), Some(1));
          assert_eq!(number(&settings(is_big), b"Net/ThemeName"), None);
          assert_eq!(number(&settings(is_big), b"Gtk/Other"), None);
        }
      }

      #[test]
      fn it_finds_nothing_in_settings_that_end_early() {
        let settings = settings(false);
        for end in 0..settings.len() {
          assert_eq!(number(&settings[..end], b"Gtk/EnableAnimations"), None, "{end}");
        }
      }
    }
  }
}
