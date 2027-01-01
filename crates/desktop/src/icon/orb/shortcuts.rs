//! The color of the orb on Mako's own shortcuts on Windows. A button that the user pinned to the taskbar is one too.

use std::{
  ffi::OsString,
  fs,
  io::Cursor,
  os::windows::ffi::{OsStrExt, OsStringExt},
  path::{Path, PathBuf},
  sync::{Arc, Mutex, PoisonError},
  time::Duration,
};

use gpui_kit::{Context, Task};
use image::{
  ExtendedColorType,
  codecs::ico::{IcoEncoder, IcoFrame},
};
use mako_config::Gem;
use windows::{
  Win32::{
    Storage::EnhancedStorage::PKEY_AppUserModel_ID,
    System::Com::{
      CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
      IPersistFile, STGM_READ,
    },
    UI::Shell::{
      FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_UserPinned, IShellLinkW, KF_FLAG_DEFAULT,
      PropertiesSystem::IPropertyStore, SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify, SHGetKnownFolderPath,
      SLGP_RAWPATH, ShellLink,
    },
  },
  core::{BSTR, GUID, Interface, PCWSTR},
};

use crate::{APP_ID, app::Mako, palette::hex};

/// How many folders deep Mako looks for a shortcut. The user can choose a folder in the Start menu at the install.
const DEPTH: usize = 2;
/// The sizes that Windows takes from an icon file.
const EDGES: [u32; 4] = [16, 32, 48, 256];
/// How long a color must stand before it goes to the shortcuts, since a drag in the picker gives many.
pub const PAUSE: Duration = Duration::from_millis(300);

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// COM on this thread, for as long as this lives.
struct Com {
  /// Whether the thread had none of another kind before.
  is_own: bool,
}

impl Com {
  fn start() -> Self {
    // SAFETY: the drop below ends each start that worked, on the same thread.
    let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    Self {
      is_own: started.is_ok(),
    }
  }
}

impl Drop for Com {
  fn drop(&mut self) {
    if self.is_own {
      // SAFETY: this matches the start.
      unsafe { CoUninitialize() };
    }
  }
}

#[derive(Default)]
pub struct Files {
  /// The data folder of this user.
  data: PathBuf,
  /// The folders with shortcuts, and what Options says when one there did not change.
  folders: Vec<(PathBuf, &'static str)>,
  /// The program that runs.
  program: PathBuf,
  wanted: Mutex<Option<Option<Gem>>>,
  work: Mutex<()>,
}

impl Files {
  fn new() -> Self {
    let folders = [
      (
        FOLDERID_UserPinned,
        "The button you pinned still has the old color: Mako could not change it. The log says why. Mako tries again \
         when it opens.",
      ),
      (
        FOLDERID_Programs,
        "The shortcut in the Start menu still has the old color: Mako could not change it. The log says why. Mako \
         tries again when it opens.",
      ),
      (
        FOLDERID_Desktop,
        "The shortcut on the desktop still has the old color: Mako could not change it. The log says why. Mako tries \
         again when it opens.",
      ),
    ];
    Self {
      data: dir_spec::data_home().unwrap_or_default(),
      folders: folders
        .into_iter()
        .filter_map(|(id, words)| Some((known_folder(&id)?, words)))
        .collect(),
      program: std::env::current_exe().unwrap_or_default(),
      ..Self::default()
    }
  }

  /// Brings the shortcuts to the color that came last. It gives nothing when none waits.
  pub fn settle(&self) -> Option<Found> {
    let _work = self.work.lock().unwrap_or_else(PoisonError::into_inner);
    let color = self.wanted.lock().unwrap_or_else(PoisonError::into_inner).take()?;
    Some(self.apply(color))
  }

  fn apply(&self, color: Option<Gem>) -> Found {
    let _com = Com::start();
    let folder = self.data.join("mako");
    // Each color has a name of its own, since Windows keeps the picture that it read under a name.
    let icon = color.map(|color| folder.join(format!("orb-{:06x}.ico", hex(super::shades(Some(color))[2]))));
    let mut found = Found::default();
    for (place, words) in &self.folders {
      for path in shortcuts(place, DEPTH) {
        match self.change(&path, &folder, icon.as_deref(), color) {
          Ok(None) => {}
          Ok(Some(is_changed)) => {
            found.count += 1;
            found.has_own_icon |= !is_changed;
          }
          Err(error) => {
            log::error!("cannot show the color of the orb on {}: {error}", path.display());
            found.count += 1;
            found.failed.push(words);
          }
        }
      }
    }
    // A program with no shortcuts, such as a build from source, leaves the icons of the installed Mako alone.
    if found.count > 0 && found.failed.is_empty() {
      remove_icons(&folder, icon.as_deref());
    }
    found
  }

  /// Gives a shortcut of this Mako its icon. It says whether the shortcut has it now, or an icon of the user's choice.
  /// It gives nothing for the shortcut of something else.
  fn change(&self, path: &Path, folder: &Path, icon: Option<&Path>, color: Option<Gem>) -> Result<Option<bool>> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let link = match Link::open(path) {
      // Nobody can say what it starts, and it is most likely not Mako.
      Err(_) if !name.contains("mako") => return Ok(None),
      link => link?,
    };
    if !link.is_for(&self.program) {
      return Ok(None);
    }
    let now = link.icon()?;
    let is_ours = |path: &Path| {
      is_orb(path)
        && path
          .parent()
          .is_some_and(|parent| parent == folder || is_same(parent, folder))
    };
    if !now.as_os_str().is_empty() && !is_same(&now, &self.program) && !is_ours(&now) {
      return Ok(Some(false));
    }
    let wanted = icon.unwrap_or(&self.program);
    if is_same(&now, wanted) || icon.is_none() && now.as_os_str().is_empty() {
      return Ok(Some(true));
    }
    if let Some(icon) = icon
      && !icon.exists()
    {
      fs::create_dir_all(folder)?;
      mako_files::save(icon, &ico(color)?)?;
    }
    link.save(path, wanted)?;
    Ok(Some(true))
  }
}

/// What came of a color.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Found {
  /// How many shortcuts start this Mako.
  count: usize,
  /// What Options says about each that did not change.
  failed: Vec<&'static str>,
  has_own_icon: bool,
}

/// A shortcut.
struct Link(IShellLinkW);

impl Link {
  fn open(path: &Path) -> Result<Self> {
    // SAFETY: the name ends with a zero and outlives the call.
    unsafe {
      let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
      link
        .cast::<IPersistFile>()?
        .Load(PCWSTR(wide(path).as_ptr()), STGM_READ)?;
      Ok(Self(link))
    }
  }

  /// The file with its icon, or nothing when it takes that of its program. An icon other than the first in its file
  /// counts as another file.
  fn icon(&self) -> Result<PathBuf> {
    let (mut text, mut index) = ([0; 1024], 0);
    // SAFETY: both places outlive the call.
    unsafe { self.0.GetIconLocation(&mut text, &mut index)? };
    let path = path_of(&text);
    Ok(if index == 0 { path } else { path.join(index.to_string()) })
  }

  /// Whether an installer of Mako made it for this program.
  fn is_for(&self, program: &Path) -> bool {
    let mut text = [0; 1024];
    // SAFETY: each place outlives its call.
    let id = unsafe {
      if self
        .0
        .GetPath(&mut text, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
        .is_err()
      {
        return false;
      }
      let store = self.0.cast::<IPropertyStore>();
      store.and_then(|store| store.GetValue(&PKEY_AppUserModel_ID))
    };
    let is_mako = id.is_ok_and(|id| BSTR::try_from(&id).is_ok_and(|id| id == APP_ID));
    is_mako && is_same(&path_of(&text), program)
  }

  fn save(&self, path: &Path, icon: &Path) -> Result<()> {
    let (path, icon) = (wide(path), wide(icon));
    // SAFETY: both names end with a zero and outlive the calls.
    unsafe {
      self.0.SetIconLocation(PCWSTR(icon.as_ptr()), 0)?;
      self.0.cast::<IPersistFile>()?.Save(PCWSTR(path.as_ptr()), true)?;
      SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(path.as_ptr().cast()), None);
    }
    Ok(())
  }
}

pub struct Shortcuts {
  pub files: Arc<Files>,
  /// Nothing until Mako looked.
  found: Option<Found>,
  task: Task<()>,
}

impl Shortcuts {
  pub fn new() -> Self {
    Self {
      files: Arc::new(Files::new()),
      found: None,
      task: Task::ready(()),
    }
  }

  pub fn has_failed(&self) -> bool {
    self.found.as_ref().is_some_and(|found| !found.failed.is_empty())
  }

  pub fn hint(&self) -> &'static str {
    match &self.found {
      Some(found) if found.count == 0 => {
        "Also in the taskbar while Mako runs. It does not stay, because Mako is not installed here"
      }
      Some(found) if found.has_own_icon => {
        "Also in the taskbar and on Mako's shortcuts, and it stays there when Mako quits. A shortcut with an icon you \
         chose keeps it"
      }
      _ => {
        "Also in the taskbar and on Mako's shortcuts, and it stays there when Mako quits. A button you pinned changes \
         the next time you sign in to Windows"
      }
    }
  }

  pub fn warning(&self, color: Option<Gem>) -> Option<&'static str> {
    let found = self.found.as_ref()?;
    match (found.failed.as_slice(), color) {
      ([], _) => None,
      (_, None) => Some(
        "The taskbar and the shortcuts may keep the old color: Mako could not change them back. The log says why. Pick \
         Mako green again to try once more.",
      ),
      ([words], _) if found.count > 1 => Some(words),
      _ => Some(
        "The taskbar and the shortcuts still have the old color: Mako could not change them. The log says why. Pick \
         the color again to try once more.",
      ),
    }
  }
}

impl Mako {
  /// Brings the shortcuts to this color after a pause.
  pub(crate) fn settle_shortcuts(&mut self, color: Option<Gem>, pause: Duration, cx: &Context<Self>) {
    let shortcuts = &mut self.orb.shortcuts;
    let files = shortcuts.files.clone();
    *files.wanted.lock().unwrap_or_else(PoisonError::into_inner) = Some(color);
    shortcuts.task = cx.spawn(async move |this, cx| {
      cx.background_executor().timer(pause).await;
      if let Some(found) = cx.background_executor().spawn(async move { files.settle() }).await {
        let _ = this.update(cx, |this, cx| {
          this.orb.shortcuts.found = Some(found);
          cx.notify();
        });
      }
    });
  }
}

fn ico(color: Option<Gem>) -> Result<Vec<u8>> {
  let frames = EDGES.map(|edge| {
    let picture = super::picture(color, edge)?;
    IcoFrame::as_png(&picture, edge, edge, ExtendedColorType::Rgba8)
  });
  let frames = frames.into_iter().collect::<image::ImageResult<Vec<_>>>()?;
  let mut bytes = Cursor::new(Vec::new());
  IcoEncoder::new(&mut bytes).encode_images(&frames)?;
  Ok(bytes.into_inner())
}

/// Whether it has the name of an icon that Mako wrote.
fn is_orb(path: &Path) -> bool {
  let name = path.file_name().unwrap_or_default().to_string_lossy();
  name.starts_with("orb-") && name.ends_with(".ico")
}

/// Whether both name one file that is there. Windows does not tell upper from lower case in a name.
fn is_same(left: &Path, right: &Path) -> bool {
  matches!((left.canonicalize(), right.canonicalize()), (Ok(left), Ok(right)) if left == right)
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
  // SAFETY: the shell gives a text that ends with a zero, and it is ours to free.
  unsafe {
    let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
    let path = PathBuf::from(OsString::from_wide(text.as_wide()));
    CoTaskMemFree(Some(text.0.cast()));
    Some(path)
  }
}

/// The path in a text of Windows, up to its zero.
fn path_of(text: &[u16]) -> PathBuf {
  OsString::from_wide(text.split(|&unit| unit == 0).next().unwrap_or_default()).into()
}

/// Removes each icon that Mako wrote but this one. One that stays does no harm.
fn remove_icons(folder: &Path, kept: Option<&Path>) {
  let entries = folder.read_dir().into_iter().flatten().flatten();
  for path in entries.map(|entry| entry.path()).filter(|path| is_orb(path)) {
    if Some(path.as_path()) != kept
      && let Err(error) = fs::remove_file(&path)
    {
      log::warn!("cannot remove {}: {error}", path.display());
    }
  }
}

/// The shortcuts in this folder and in the ones below, as deep as this. It follows no link.
fn shortcuts(folder: &Path, depth: usize) -> Vec<PathBuf> {
  let mut found = Vec::new();
  for entry in folder.read_dir().into_iter().flatten().flatten() {
    let path = entry.path();
    if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
      if depth > 0 {
        found.extend(shortcuts(&path, depth - 1));
      }
    } else if path
      .extension()
      .is_some_and(|ending| ending.eq_ignore_ascii_case("lnk"))
    {
      found.push(path);
    }
  }
  found
}

fn wide(path: &Path) -> Vec<u16> {
  path.as_os_str().encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
  use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};

  use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

  use super::*;

  /// The folders of a user who installed Mako.
  struct Place {
    files: Files,
    root: tempfile::TempDir,
  }

  impl Place {
    fn new() -> Self {
      let root = tempfile::tempdir().unwrap();
      let program = root.path().join("mako.exe");
      fs::write(&program, "").unwrap();
      fs::write(root.path().join("other.exe"), "").unwrap();
      let folders = ["pins", "menu", "desktop"].map(|name| {
        let folder = root.path().join(name);
        fs::create_dir(&folder).unwrap();
        (folder, name)
      });
      let files = Files {
        data: root.path().join("data"),
        folders: folders.into(),
        program,
        ..Files::default()
      };
      Self {
        files,
        root,
      }
    }

    /// The name of the file with the icon of a shortcut.
    fn icon(&self, shortcut: &str) -> String {
      let _com = Com::start();
      let icon = Link::open(&self.root.path().join(shortcut)).unwrap().icon().unwrap();
      icon.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    fn icons(&self) -> Vec<String> {
      let entries = self.files.data.join("mako").read_dir().into_iter().flatten();
      entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
    }

    /// Makes a shortcut as an installer does, and with these arguments.
    fn link(&self, shortcut: &str, target: &str, app_id: Option<&str>, icon: &str) {
      let path = self.root.path().join(shortcut);
      fs::create_dir_all(path.parent().unwrap()).unwrap();
      let (path, target, icon) = (
        wide(&path),
        wide(&self.root.path().join(target)),
        wide(&self.root.path().join(icon)),
      );
      let _com = Com::start();
      // SAFETY: each text ends with a zero and outlives the calls.
      unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        link.SetPath(PCWSTR(target.as_ptr())).unwrap();
        link.SetArguments(windows::core::w!("--squid")).unwrap();
        if icon.len() > wide(self.root.path()).len() + 1 {
          link.SetIconLocation(PCWSTR(icon.as_ptr()), 0).unwrap();
        }
        if let Some(id) = app_id {
          let store = link.cast::<IPropertyStore>().unwrap();
          store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(id)).unwrap();
          store.Commit().unwrap();
        }
        let file = link.cast::<IPersistFile>().unwrap();
        file.Save(PCWSTR(path.as_ptr()), true).unwrap();
      }
    }

    /// Makes the three shortcuts of an installed Mako that is pinned.
    fn link_all(&self) {
      for shortcut in ["pins/TaskBar/Mako.lnk", "menu/Tools/Mako.lnk", "desktop/Mako.lnk"] {
        self.link(shortcut, "mako.exe", Some(APP_ID), "");
      }
    }
  }

  const BLUE: &str = "orb-6cc6ff.ico";
  const GOLD: &str = "orb-ffcc00.ico";

  const fn gem(value: u32) -> Option<Gem> {
    Some(Gem::Custom(value))
  }

  mod files {
    use super::*;

    mod apply {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_changes_every_shortcut_and_goes_back_to_green() {
        let place = Place::new();
        place.link_all();
        for (color, icon) in [(gem(0x6c_c6_ff), BLUE), (gem(0xff_cc_00), GOLD), (None, "mako.exe")] {
          let found = place.files.apply(color);
          assert_eq!((found.count, found.failed, found.has_own_icon), (3, vec![], false));
          for shortcut in ["pins/TaskBar/Mako.lnk", "menu/Tools/Mako.lnk", "desktop/Mako.lnk"] {
            assert_eq!(place.icon(shortcut), icon);
            // It still starts the same Mako.
            let _com = Com::start();
            let link = Link::open(&place.root.path().join(shortcut)).unwrap();
            assert!(link.is_for(&place.files.program));
            let mut arguments = [0; 64];
            // SAFETY: the place outlives the call.
            unsafe { link.0.GetArguments(&mut arguments) }.unwrap();
            assert_eq!(path_of(&arguments), Path::new("--squid"));
          }
          let left: &[&str] = if color.is_some() { &[icon] } else { &[] };
          assert_eq!(place.icons(), left);
        }
      }

      #[test]
      fn it_leaves_what_is_not_its_own() {
        let place = Place::new();
        place.link("desktop/Mako.lnk", "mako.exe", Some(APP_ID), "other.exe");
        place.link("desktop/By hand.lnk", "mako.exe", None, "");
        place.link("menu/Other.lnk", "other.exe", Some(APP_ID), "");
        fs::write(place.root.path().join("menu/Broken.lnk"), "no shortcut").unwrap();
        let found = place.files.apply(gem(0x6c_c6_ff));
        assert_eq!((found.count, found.failed, found.has_own_icon), (1, vec![], true));
        assert_eq!(place.icon("desktop/Mako.lnk"), "other.exe");
        for shortcut in ["desktop/By hand.lnk", "menu/Other.lnk"] {
          assert_eq!(place.icon(shortcut), "");
        }
        assert!(place.icons().is_empty());
      }

      #[test]
      fn it_goes_on_past_a_locked_shortcut_and_puts_it_right_later() {
        let place = Place::new();
        place.link_all();
        let lock = || {
          // Others may read it, and not write.
          let mut options = OpenOptions::new();
          options.read(true).share_mode(1);
          options.open(place.root.path().join("desktop/Mako.lnk")).unwrap()
        };
        let locked = lock();
        assert_eq!(place.files.apply(gem(0x6c_c6_ff)).failed, ["desktop"]);
        assert_eq!(
          (
            place.icon("menu/Tools/Mako.lnk").as_str(),
            place.icon("desktop/Mako.lnk").as_str()
          ),
          (BLUE, "")
        );
        drop(locked);
        assert!(place.files.apply(gem(0x6c_c6_ff)).failed.is_empty());
        assert_eq!(place.icon("desktop/Mako.lnk"), BLUE);
        let locked = lock();
        assert_eq!(place.files.apply(None).failed, ["desktop"]);
        // The locked one still names the icon.
        assert_eq!(place.icon("desktop/Mako.lnk"), BLUE);
        assert_eq!(place.icons(), [BLUE]);
        drop(locked);
        assert!(place.files.apply(None).failed.is_empty());
        assert!(place.icons().is_empty());
      }

      #[test]
      fn it_writes_nothing_for_a_build_from_source() {
        let place = Place::new();
        fs::create_dir_all(place.files.data.join("mako")).unwrap();
        fs::write(place.files.data.join("mako").join(BLUE), "of the installed Mako").unwrap();
        for color in [gem(0xff_cc_00), None] {
          assert_eq!(place.files.apply(color), Found::default());
          assert_eq!(place.icons(), [BLUE]);
        }
      }
    }
  }

  mod ico {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_holds_each_size() {
      let bytes = ico(gem(0x6c_c6_ff)).unwrap();
      // Each entry of 16 bytes starts with the width, where 256 is 0.
      let widths: Vec<_> = bytes[6..].chunks(16).take(4).map(|entry| entry[0]).collect();
      assert_eq!((bytes[4], widths), (4, vec![16, 32, 48, 0]));
    }
  }
}
