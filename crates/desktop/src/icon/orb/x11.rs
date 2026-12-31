use gpui_kit::Window;
use mako_config::Gem;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::{
  protocol::xproto::{AtomEnum, ConnectionExt, PropMode},
  wrapper::ConnectionExt as _,
};

pub(super) fn id(window: &Window) -> Option<u32> {
  match HasWindowHandle::window_handle(window).ok()?.as_raw() {
    RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
    RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
    _ => None,
  }
}

pub(super) fn set(id: u32, color: Option<Gem>) -> Result<(), Box<dyn std::error::Error>> {
  let (server, _) = x11rb::connect(None)?;
  let property = server.intern_atom(false, b"_NET_WM_ICON")?.reply()?.atom;
  let mut words = Vec::new();
  for edge in [32, 128] {
    let image = super::picture(color, edge)?;
    words.extend([edge, edge]);
    words.extend(image.pixels().map(|pixel| u32::from_be_bytes(pixel.0).rotate_right(8)));
  }
  server
    .change_property32(PropMode::REPLACE, id, property, AtomEnum::CARDINAL, &words)?
    .check()?;
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  mod set {
    use pretty_assertions::assert_eq;
    use x11rb::{
      COPY_DEPTH_FROM_PARENT,
      connection::Connection,
      protocol::xproto::{CreateWindowAux, WindowClass},
    };

    use super::*;

    #[test]
    fn it_replaces_both_sizes_and_reports_a_closed_window() {
      if std::env::var_os("DISPLAY").is_none() {
        return;
      }
      let (server, screen) = x11rb::connect(None).unwrap();
      let id = server.generate_id().unwrap();
      server
        .create_window(
          COPY_DEPTH_FROM_PARENT,
          id,
          server.setup().roots[screen].root,
          0,
          0,
          100,
          100,
          0,
          WindowClass::INPUT_OUTPUT,
          0,
          &CreateWindowAux::new(),
        )
        .unwrap()
        .check()
        .unwrap();
      let property = server
        .intern_atom(false, b"_NET_WM_ICON")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
      for color in [Some(Gem::Blue), Some(Gem::Gold), None] {
        set(id, color).unwrap();
        let reply = server
          .get_property(false, id, property, AtomEnum::CARDINAL, 0, u32::MAX)
          .unwrap()
          .reply()
          .unwrap();
        let mut words = reply.value32().unwrap();
        for edge in [32, 128] {
          assert_eq!([words.next(), words.next()], [Some(edge); 2]);
          for pixel in crate::icon::orb::picture(color, edge).unwrap().pixels() {
            let [r, g, b, a] = pixel.0;
            assert_eq!(words.next(), Some(u32::from_be_bytes([a, r, g, b])));
          }
        }
        assert_eq!(words.next(), None);
      }
      server.destroy_window(id).unwrap().check().unwrap();
      assert!(set(id, None).is_err());
    }
  }
}
