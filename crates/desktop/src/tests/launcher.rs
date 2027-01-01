/// A dock finds the launcher of a window by this line. With another name it shows a generic icon.
#[test]
fn it_names_the_window_of_mako() {
  let launcher = include_str!("../../assets/linux/mako.desktop");
  let line = format!("StartupWMClass={}", crate::APP_ID);
  assert!(launcher.lines().any(|other| other == line), "{launcher}");
}
