use std::io::{Cursor, Error};

use gpui_kit::Window;
use mako_config::Gem;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
  Foundation::HWND,
  UI::{
    HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
    WindowsAndMessaging::{
      CreateIconFromResourceEx, DestroyIcon, HICON, ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, SendMessageW,
      WM_GETICON, WM_SETICON,
    },
  },
};

const KINDS: [u32; 2] = [ICON_BIG, ICON_SMALL];

struct Icon(HICON);

impl Icon {
  fn new(color: Gem, edge: i32) -> Result<Self, Box<dyn std::error::Error>> {
    if edge <= 0 {
      return Err(Error::last_os_error().into());
    }
    let mut bytes = Cursor::new(Vec::new());
    super::picture(Some(color), edge as u32)?.write_to(&mut bytes, image::ImageFormat::Png)?;
    let png = bytes.into_inner();
    // SAFETY: the PNG stays alive for the call. No LR_SHARED flag, so we own the handle.
    let icon = unsafe { CreateIconFromResourceEx(png.as_ptr(), png.len().try_into()?, 1, 0x0003_0000, edge, edge, 0) };
    if icon.is_null() {
      return Err(Error::last_os_error().into());
    }
    Ok(Self(icon))
  }
}

impl Drop for Icon {
  fn drop(&mut self) {
    // SAFETY: each successful creation gives one private handle.
    unsafe {
      DestroyIcon(self.0);
    }
  }
}

#[derive(Default)]
pub(super) struct Icons {
  current: Option<[Icon; 2]>,
  original: [HICON; 2],
  window: HWND,
}

impl Icons {
  pub(super) fn set(&mut self, window: &Window, color: Option<Gem>) -> Result<(), Box<dyn std::error::Error>> {
    if color.is_none() && self.current.is_none() {
      return Ok(());
    }
    let handle =
      HasWindowHandle::window_handle(window).map_err(|error| format!("cannot read the window handle: {error}"))?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
      return Err("no Windows handle".into());
    };
    self.replace(handle.hwnd.get() as HWND, color)
  }

  fn replace(&mut self, window: HWND, color: Option<Gem>) -> Result<(), Box<dyn std::error::Error>> {
    // SAFETY: this is the window on the calling thread. A closed window gives zero.
    let dpi = unsafe { GetDpiForWindow(window) };
    if dpi == 0 {
      return Err(Error::last_os_error().into());
    }
    let next = if let Some(color) = color {
      // SAFETY: both are icon size indices and the window supplied the DPI.
      let size = |index| unsafe { GetSystemMetricsForDpi(index, dpi) };
      Some([Icon::new(color, size(SM_CXICON))?, Icon::new(color, size(SM_CXSMICON))?])
    } else {
      None
    };
    let before = handles(window);
    if self.current.is_none() {
      self.original = before;
    }
    let wanted = next.as_ref().map_or(self.original, |icons| [icons[0].0, icons[1].0]);
    install(window, wanted);
    if handles(window) != wanted {
      install(window, before);
      return Err("Windows did not keep both icons".into());
    }
    self.window = window;
    self.current = next;
    Ok(())
  }
}

impl Drop for Icons {
  fn drop(&mut self) {
    if let Some(current) = &self.current
      && handles(self.window) == [current[0].0, current[1].0]
    {
      install(self.window, self.original);
    }
  }
}

fn handles(window: HWND) -> [HICON; 2] {
  // SAFETY: WM_GETICON takes a size and no pointer. It lends the handle.
  KINDS.map(|kind| unsafe { SendMessageW(window, WM_GETICON, kind as usize, 0) as HICON })
}

fn install(window: HWND, icons: [HICON; 2]) {
  for (kind, icon) in KINDS.into_iter().zip(icons) {
    // SAFETY: each handle belongs to the app or stays in Icons until replaced. Null restores the class icon.
    unsafe {
      SendMessageW(window, WM_SETICON, kind as usize, icon as isize);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod icons {
    use super::*;

    mod replace {
      use pretty_assertions::assert_eq;
      use windows_sys::Win32::{
        System::Threading::{GR_USEROBJECTS, GetCurrentProcess, GetGuiResources},
        UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW},
      };

      use super::*;

      #[test]
      fn it_replaces_both_icons_without_keeping_the_old_pairs() {
        // SAFETY: STATIC is a system class. The window stays hidden on this thread.
        let window = unsafe {
          CreateWindowExW(
            0,
            windows_sys::core::w!("STATIC"),
            std::ptr::null(),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            100,
            100,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
          )
        };
        assert!(!window.is_null());
        let original = handles(window);
        let mut icons = Icons::default();
        // SAFETY: the pseudo handle always names this process.
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS) };
        icons.replace(window, Some(Gem::Blue)).unwrap();
        let first = count();
        assert!(first > 0);
        for i in 0..50 {
          let previous = handles(window);
          icons.replace(window, Some(Gem::ALL[i % Gem::ALL.len()])).unwrap();
          for (old, new) in previous.into_iter().zip(handles(window)) {
            assert!(!new.is_null() && new != old);
          }
        }
        assert!(count() <= first);
        let last = handles(window);
        assert!(icons.replace(std::ptr::null_mut(), Some(Gem::Bone)).is_err());
        assert_eq!(handles(window), last);
        icons.replace(window, None).unwrap();
        assert_eq!(handles(window), original);
        // SAFETY: this thread owns the window and closes it once.
        unsafe {
          DestroyWindow(window);
        }
      }
    }
  }
}
