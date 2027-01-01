use std::{
  ffi::{OsStr, OsString},
  fs::{self, File},
  io::{Error, ErrorKind, Result},
  path::{Path, PathBuf},
  sync::{Arc, Mutex, MutexGuard, PoisonError},
  time::Duration,
};

use gpui_kit::{Context, Task, Window};
use mako_config::Gem;

use crate::{APP_ID, app::Mako, palette::hex};

/// GNOME reads a new launcher about five seconds after the change.
const GNOME_DELAY: Duration = Duration::from_secs(7);
/// The line of each launcher that Mako wrote. It changes and removes no other.
const MARK: &str = "X-Mako-Orb=true";
/// The launcher of an AppImage. A dock takes a launcher with the name of the window before any other.
const NAMED: &str = "dev.aaronmallen.mako.desktop";
const PACKAGED: &str = "mako.desktop";
/// How long a color must stand before it goes to the files, since a drag in the picker gives many.
pub const PAUSE: Duration = Duration::from_millis(300);

/// The icon of Mako in the dock of Linux, which comes from a launcher and not from the window.
pub struct Dock {
  pub failed: bool,
  pub files: Arc<Files>,
  pub home: Home,
  task: Task<()>,
}

impl Dock {
  pub fn new(files: Files) -> Self {
    Self {
      failed: false,
      home: files.home(),
      files: Arc::new(files),
      task: Task::ready(()),
    }
  }
}

impl Drop for Dock {
  /// The last color may still wait for its turn.
  fn drop(&mut self) {
    self.files.finish();
  }
}

/// The colored icon and the launcher in the folders of this user. They take the place of the packaged ones.
#[derive(Default)]
pub struct Files {
  /// The AppImage that runs, if Mako came in one.
  pub appimage: Option<PathBuf>,
  /// The data folder of this user.
  pub data: PathBuf,
  /// The program that runs.
  pub program: PathBuf,
  /// The folders with programs.
  pub programs: Vec<PathBuf>,
  /// The data folders of the system. The first one wins.
  pub system: Vec<PathBuf>,
  wanted: Mutex<Option<Option<Gem>>>,
  work: Mutex<()>,
}

impl Files {
  pub fn new() -> Self {
    Self::with(
      dir_spec::data_home().unwrap_or_default(),
      std::env::current_exe().unwrap_or_default(),
      |name| std::env::var_os(name),
    )
  }

  fn with(data: PathBuf, program: PathBuf, variable: impl Fn(&str) -> Option<OsString>) -> Self {
    // A program that another AppImage starts has its variables too.
    let mount = variable("APPDIR")
      .and_then(|folder| PathBuf::from(folder).canonicalize().ok())
      .filter(|folder| program.starts_with(folder));
    // An AppImage puts its own folders before those of the system, and they go when it quits.
    let is_inside = |path: &Path| match (path.canonicalize(), &mount) {
      (Ok(path), Some(mount)) => path.starts_with(mount),
      _ => false,
    };
    let split = |name| -> Vec<PathBuf> {
      std::env::split_paths(&variable(name).unwrap_or_default())
        .filter(|path| path.is_absolute() && !is_inside(path))
        .collect()
    };
    let mut system = split("XDG_DATA_DIRS");
    if system.is_empty() {
      system = vec!["/usr/local/share".into(), "/usr/share".into()];
    }
    Self {
      appimage: variable("APPIMAGE")
        .map(PathBuf::from)
        .filter(|path| mount.is_some() && path.is_absolute()),
      programs: split("PATH"),
      data,
      program,
      system,
      ..Self::default()
    }
  }

  /// Does what still waits, before Mako quits.
  pub fn finish(&self) {
    if let Some(Err(error)) = self.settle() {
      log::error!("cannot show the color of the orb in the dock: {error}");
    }
  }

  /// What stands for this Mako in the dock.
  pub fn home(&self) -> Home {
    let is_foreign = |path: PathBuf| path.symlink_metadata().is_ok() && !is_ours(&path);
    if self.data.as_os_str().is_empty() {
      Home::Missing
    } else if let Some(image) = &self.appimage {
      if is_foreign(self.launcher(NAMED)) || self.has_other(image) {
        Home::Foreign
      } else {
        Home::AppImage
      }
    } else if self.packaged().is_none() {
      Home::Missing
    } else if is_foreign(self.launcher(PACKAGED)) || self.folders().any(|folder| is_foreign(folder.join(NAMED))) {
      Home::Foreign
    } else {
      Home::Package
    }
  }

  /// Brings the files to the color that came last, and says whether they changed. It gives nothing when none waits.
  pub fn settle(&self) -> Option<Result<bool>> {
    let _work = lock(&self.work);
    let color = lock(&self.wanted).take()?;
    Some(self.apply(color))
  }

  pub fn want(&self, color: Option<Gem>) {
    *lock(&self.wanted) = Some(color);
  }

  fn apply(&self, color: Option<Gem>) -> Result<bool> {
    let folder = self.data.join("mako");
    let (own, other) = if self.appimage.is_some() {
      (self.launcher(NAMED), self.launcher(PACKAGED))
    } else {
      (self.launcher(PACKAGED), self.launcher(NAMED))
    };
    let home = self.home();
    if home == Home::Missing || home == Home::Foreign && self.appimage.is_none() {
      return Ok(false);
    }
    // Once a package is there, its launcher stands for the window of each Mako. The one of the AppImage would take it.
    let is_over = home == Home::Package && is_ours(&other);
    let Some(color) = color.filter(|_| home != Home::Foreign) else {
      let has_icons = !is_ours(&other) || is_over;
      if !is_ours(&own) && !is_over && (!has_icons || icons(&folder)?.is_empty()) {
        return Ok(false);
      }
      let _turn = turn(&folder);
      for launcher in std::iter::once(&own).chain(is_over.then_some(&other)) {
        if is_ours(launcher) {
          remove(launcher)?;
        }
      }
      if has_icons {
        remove_icons(&folder, None)?;
      }
      return Ok(true);
    };
    make_folder(&folder)?;
    let _turn = turn(&folder);
    // Each color has a name of its own, since GNOME keeps the picture that it read under a name.
    let icon = folder.join(format!("orb-{:06x}.png", hex(super::shades(Some(color))[2])));
    let picture = super::png(Some(color)).map_err(Error::other)?;
    let Some(text) = self.text(&icon)? else {
      return Ok(false);
    };
    make_folder(&self.data.join("applications"))?;
    // The icon goes first and the old one last, so that a launcher always names one that is there.
    let changed = write(&icon, &picture)? | write(&own, text.as_bytes())?;
    if is_over {
      remove(&other)?;
    }
    remove_icons(&folder, Some(&icon))?;
    Ok(changed)
  }

  /// The program that a launcher starts, if it is there.
  fn find(&self, name: &str) -> Option<PathBuf> {
    // Joined to a folder, a whole path stays as it is.
    let mut paths = self.programs.iter().map(|folder| folder.join(name));
    paths.find(|path| path.is_file())
  }

  fn folders(&self) -> impl Iterator<Item = PathBuf> {
    std::iter::once(&self.data)
      .chain(&self.system)
      .map(|data| data.join("applications"))
  }

  /// Whether a launcher that this AppImage did not write starts it, or stands for the window of Mako. One whose program
  /// is gone does neither.
  fn has_other(&self, image: &Path) -> bool {
    let entries = self.folders().filter_map(|folder| folder.read_dir().ok());
    entries.flatten().flatten().map(|entry| entry.path()).any(|path| {
      let is_named = path.file_name() == Some(OsStr::new(NAMED));
      if path.extension() != Some(OsStr::new("desktop")) || is_named && is_ours(&path) {
        return false;
      }
      let Ok(text) = fs::read_to_string(&path) else {
        return false;
      };
      let program = value(&text, "Exec").and_then(|command| self.find(&first_word(&command)));
      let is_alive = value(&text, "TryExec").is_none_or(|name| self.find(&name).is_some())
        && value(&text, "Hidden").as_deref() != Some("true");
      is_alive
        && program.is_some_and(|program| {
          is_named || value(&text, "StartupWMClass").as_deref() == Some(APP_ID) || is_same(&program, image)
        })
    })
  }

  fn launcher(&self, name: &str) -> PathBuf {
    self.data.join("applications").join(name)
  }

  /// The launcher of the package this Mako came with, and the program that it starts.
  fn packaged(&self) -> Option<(String, PathBuf)> {
    let mut paths = self.system.iter().map(|data| data.join("applications").join(PACKAGED));
    let text = paths.find_map(|path| fs::read_to_string(path).ok())?;
    let program = self.find(&first_word(&value(&text, "Exec")?))?;
    is_same(&program, &self.program).then_some((text, program))
  }

  /// The text of the launcher with this icon, unless there is no place for one any more.
  fn text(&self, icon: &Path) -> Result<Option<String>> {
    let icon = as_text(icon)?;
    Ok(match (self.home(), &self.appimage) {
      (Home::AppImage, Some(image)) => {
        // The AppImage holds the launcher of the packages.
        let path = self
          .program
          .parent()
          .unwrap_or(&self.program)
          .join("../share/applications")
          .join(PACKAGED);
        let text = at(&path, fs::read_to_string(&path))?;
        let image = as_text(image)?;
        Some(colored(&text, icon, image, Some(&quoted(image))))
      }
      (Home::Package, None) => match self.packaged() {
        Some((text, program)) => Some(colored(&text, icon, as_text(&program)?, None)),
        None => None,
      },
      _ => None,
    })
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Home {
  /// An AppImage, which brings no launcher. A color adds one.
  AppImage,
  /// A launcher that Mako did not write.
  Foreign,
  /// No launcher starts this program.
  Missing,
  /// The launcher of its package.
  Package,
}

impl Mako {
  /// Brings the icon in the dock to this color after a pause.
  pub(crate) fn settle_dock(
    &mut self,
    color: Option<Gem>,
    pause: Duration,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let dock = &mut self.orb.dock;
    dock.files.want(color);
    let files = dock.files.clone();
    dock.task = cx.spawn_in(window, async move |this, cx| {
      cx.background_executor().timer(pause).await;
      let work = files.clone();
      let Some(result) = cx.background_executor().spawn(async move { work.settle() }).await else {
        return;
      };
      let result = result.inspect_err(|error| log::error!("cannot show the color of the orb in the dock: {error}"));
      let home = files.home();
      let _ = this.update(cx, |this, cx| {
        this.orb.dock.failed = result.is_err();
        this.orb.dock.home = home;
        cx.notify();
      });
      // A pick may have stopped the wait below after an earlier one, so it waits also when nothing changed.
      let has_changed = result.is_ok_and(|changed| changed || home != Home::Missing && !pause.is_zero());
      if has_changed && is_gnome(&std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()) {
        // GNOME keeps the old launcher for an open window until the window changes its name. A busy GNOME may miss the
        // first time.
        for _ in 0..2 {
          cx.background_executor().timer(GNOME_DELAY).await;
          let _ = cx.update(|window, _| {
            window.set_app_id(&format!("{APP_ID}.orb"));
            window.set_app_id(APP_ID);
          });
        }
      }
    });
  }
}

fn as_text(path: &Path) -> Result<&str> {
  path
    .to_str()
    .filter(|text| !text.contains(char::is_control))
    .ok_or_else(|| {
      Error::new(
        ErrorKind::InvalidFilename,
        format!("{} is no plain text", path.display()),
      )
    })
}

/// Puts the path into the error.
fn at<T>(path: &Path, result: Result<T>) -> Result<T> {
  result.map_err(|error| Error::new(error.kind(), format!("{}: {error}", path.display())))
}

/// The packaged launcher with this icon, and with this command if it starts another program. `TryExec` hides it from the
/// menus once the program is gone.
fn colored(text: &str, icon: &str, program: &str, command: Option<&str>) -> String {
  let escape = |value: &str| value.replace('\\', r"\\");
  let mut own = vec![
    format!("Icon={}", escape(icon)),
    format!("StartupWMClass={APP_ID}"),
    format!("TryExec={}", escape(program)),
    MARK.to_owned(),
  ];
  own.extend(command.map(|command| format!("Exec={}", escape(command))));
  let keys: Vec<_> = own.iter().map(|line| key(line)).collect();
  let mut lines = Vec::new();
  let mut is_entry = false;
  for line in text.lines() {
    if line.starts_with('[') {
      is_entry = line.trim_end() == "[Desktop Entry]";
      lines.push(line);
      if is_entry {
        lines.extend(own.iter().map(String::as_str));
      }
    } else if !is_entry || !keys.contains(&key(line)) {
      lines.push(line);
    }
  }
  lines.join("\n") + "\n"
}

/// The program in the command of a launcher, without its quotes.
fn first_word(command: &str) -> String {
  let mut chars = command.trim_start().chars();
  let mut word = String::new();
  let mut is_quoted = false;
  while let Some(char) = chars.next() {
    match char {
      '"' => is_quoted = !is_quoted,
      '\\' => word.extend(chars.next()),
      char if char.is_whitespace() && !is_quoted => break,
      char => word.push(char),
    }
  }
  word.replace("%%", "%")
}

fn icons(folder: &Path) -> Result<Vec<PathBuf>> {
  let entries = match folder.read_dir() {
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
    entries => at(folder, entries)?,
  };
  entries
    .map(|entry| Ok(entry?.path()))
    .filter(|path| {
      path.as_ref().map_or(true, |path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("orb-") && name.ends_with(".png")
      })
    })
    .collect()
}

fn is_gnome(desktops: &str) -> bool {
  desktops.split(':').any(|name| name == "GNOME")
}

/// Whether Mako wrote this launcher. It follows no link.
fn is_ours(path: &Path) -> bool {
  path.symlink_metadata().is_ok_and(|data| data.is_file())
    && fs::read_to_string(path).is_ok_and(|text| text.lines().any(|line| line == MARK))
}

fn is_same(left: &Path, right: &Path) -> bool {
  matches!((left.canonicalize(), right.canonicalize()), (Ok(left), Ok(right)) if left == right)
}

fn key(line: &str) -> &str {
  line.split('=').next().unwrap_or_default().trim_end()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn make_folder(path: &Path) -> Result<()> {
  at(path, fs::create_dir_all(path))
}

/// A path as the command of a launcher, where some signs have a meaning.
fn quoted(path: &str) -> String {
  // GNOME looks for the program before it reads `%%` as one sign, and drops a launcher whose program it does not find.
  // shortcut: env takes a path with `=` too for a variable, so use another program if one with both signs turns up.
  let mut command = String::from(if path.contains('%') { "env \"" } else { "\"" });
  for char in path.chars() {
    match char {
      '"' | '$' | '\\' | '`' => command.extend(['\\', char]),
      '%' => command.push_str("%%"),
      char => command.push(char),
    }
  }
  command + "\""
}

fn remove(path: &Path) -> Result<()> {
  match fs::remove_file(path) {
    Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
    result => at(path, result),
  }
}

fn remove_icons(folder: &Path, kept: Option<&Path>) -> Result<()> {
  icons(folder)?
    .iter()
    .filter(|icon| Some(icon.as_path()) != kept)
    .try_for_each(|icon| remove(icon))
}

/// Waits until no other Mako changes these files. Where the system locks no folder it goes on without.
fn turn(folder: &Path) -> Option<File> {
  let file = File::open(folder).and_then(|file| file.lock().map(|()| file));
  file
    .inspect_err(|error| log::warn!("cannot lock {}: {error}", folder.display()))
    .ok()
}

/// What a launcher says under this key.
fn value(text: &str, name: &str) -> Option<String> {
  let entry = text
    .lines()
    .skip_while(|line| line.trim_end() != "[Desktop Entry]")
    .skip(1);
  let line = entry
    .take_while(|line| !line.starts_with('['))
    .find(|line| key(line) == name)?;
  Some(line.split_once('=')?.1.trim().replace(r"\\", "\\"))
}

/// Writes the file unless it holds this already.
fn write(path: &Path, contents: &[u8]) -> Result<bool> {
  let is_same = fs::read(path).is_ok_and(|old| old == contents);
  if !is_same {
    at(path, mako_files::save(path, contents))?;
  }
  Ok(!is_same)
}

#[cfg(test)]
pub mod tests {
  use std::{ops::Deref, os::unix::fs::symlink};

  use super::*;

  /// A system and a user in a folder of their own, where a package put Mako.
  pub struct Place {
    pub files: Files,
    root: tempfile::TempDir,
  }

  impl Place {
    pub fn new() -> Self {
      let root = tempfile::tempdir().unwrap();
      let system = root.path().join("usr/share");
      let programs = root.path().join("usr/bin");
      fs::create_dir_all(system.join("applications")).unwrap();
      fs::create_dir_all(&programs).unwrap();
      let program = programs.join("mako");
      fs::write(&program, "").unwrap();
      fs::write(system.join("applications").join(PACKAGED), PACKAGE).unwrap();
      let files = Files {
        data: root.path().join("home"),
        program,
        programs: vec![programs],
        system: vec![system],
        ..Files::default()
      };
      Self {
        files,
        root,
      }
    }

    /// An AppImage with this name on a system without a package.
    pub fn with_appimage(name: &str) -> Self {
      let mut place = Self::new();
      let mount = place.root.path().join("mount");
      fs::create_dir(&mount).unwrap();
      fs::rename(place.root.path().join("usr"), mount.join("usr")).unwrap();
      let image = place.root.path().join(name);
      fs::write(&image, "").unwrap();
      place.files.appimage = Some(image);
      place.files.program = mount.join("usr/bin/mako");
      place
    }

    /// Puts a launcher with this text where the system or the user has theirs.
    fn add(&self, folder: &Path, name: &str, text: &str) -> PathBuf {
      let path = folder.join("applications").join(name);
      fs::create_dir_all(path.parent().unwrap()).unwrap();
      fs::write(&path, text).unwrap();
      path
    }

    /// Puts the package beside the AppImage.
    fn add_package(&self) {
      fs::create_dir_all(&self.programs[0]).unwrap();
      fs::write(self.programs[0].join("mako"), "").unwrap();
      self.add(
        &self.system[0],
        PACKAGED,
        &format!("{PACKAGE}StartupWMClass={APP_ID}\n"),
      );
    }

    /// The names of what is in the folders of the user.
    pub fn names(&self) -> Vec<String> {
      let mut names: Vec<_> = ["applications", "mako"]
        .iter()
        .filter_map(|folder| self.data.join(folder).read_dir().ok())
        .flatten()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
      names.sort();
      names
    }

    pub fn pick(&self, color: Option<Gem>) -> Result<bool> {
      self.want(color);
      self.settle().unwrap()
    }

    /// The files, and the folder that holds them until it drops.
    pub fn split(self) -> (Files, tempfile::TempDir) {
      (self.files, self.root)
    }

    fn text(&self) -> String {
      fs::read_to_string(self.launcher(PACKAGED)).unwrap()
    }
  }

  impl Deref for Place {
    type Target = Files;

    fn deref(&self) -> &Files {
      &self.files
    }
  }

  const PACKAGE: &str = "[Desktop Action new]\nIcon=new\nName=New\n\n\
    [Desktop Entry]\nExec=mako \nIcon=mako\nName=Mako\nTerminal=false\nType=Application\n";

  mod colored {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_the_other_lines_and_escapes_the_paths() {
      assert_eq!(
        colored(PACKAGE, r"/a\b.png", "/usr/bin/mako", None),
        "[Desktop Action new]\nIcon=new\nName=New\n\n\
          [Desktop Entry]\nIcon=/a\\\\b.png\nStartupWMClass=dev.aaronmallen.mako\nTryExec=/usr/bin/mako\n\
          X-Mako-Orb=true\nExec=mako \nName=Mako\nTerminal=false\nType=Application\n"
      );
    }
  }

  mod files {
    use super::*;

    mod home {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_finds_another_launcher_for_the_appimage_while_its_program_is_there() {
        let place = Place::with_appimage("Mako.AppImage");
        assert_eq!(place.home(), Home::AppImage);
        let image = quoted(place.appimage.as_ref().unwrap().to_str().unwrap());
        let other = format!("[Desktop Entry]\nExec={image} %U\n");
        let path = place.add(&place.data, "appimagekit-mako.desktop", &other);
        assert_eq!(place.home(), Home::Foreign);
        fs::write(&path, other + "TryExec=/gone\n").unwrap();
        assert_eq!(place.home(), Home::AppImage);
        // The colored launcher of a package that is gone.
        let dead = format!("[Desktop Entry]\nExec=mako\nStartupWMClass={APP_ID}\n{MARK}\n");
        place.add(&place.data, PACKAGED, &dead);
        assert_eq!(place.home(), Home::AppImage);
        place.add_package();
        assert_eq!(place.home(), Home::Foreign);
      }

      #[test]
      fn it_finds_the_launcher_that_starts_this_program() {
        let mut place = Place::new();
        assert_eq!(place.home(), Home::Package);
        place.files.program = std::env::current_exe().unwrap();
        assert_eq!(place.home(), Home::Missing);
      }

      #[test]
      fn it_sees_a_launcher_of_someone_else_that_the_dock_takes_first() {
        let place = Place::new();
        for folder in [&place.data, &place.system[0]] {
          let path = folder.join("applications/dev.aaronmallen.mako.desktop");
          fs::create_dir_all(path.parent().unwrap()).unwrap();
          fs::write(&path, PACKAGE).unwrap();
          assert_eq!(place.home(), Home::Foreign);
          fs::remove_file(path).unwrap();
        }
        assert_eq!(place.home(), Home::Package);
      }
    }

    mod settle {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_adds_a_launcher_for_an_appimage_with_hard_signs_in_its_path_and_green_removes_it() {
        let mut place = Place::with_appimage(r#"my "Mako" 100% $HOME \`1`.AppImage"#);
        place.pick(None).unwrap();
        assert!(!place.data.exists());
        place.pick(Some(Gem::Blue)).unwrap();
        assert_eq!(place.names().len(), 2);
        let read = |place: &Place| fs::read_to_string(place.launcher(NAMED)).unwrap();
        let image = place.files.appimage.clone().unwrap();
        let text = read(&place);
        let command = value(&text, "Exec").unwrap();
        assert_eq!(
          first_word(command.strip_prefix("env ").unwrap()),
          image.to_str().unwrap()
        );
        assert_eq!(value(&text, "TryExec").unwrap(), image.to_str().unwrap());
        // The next start after a move corrects the path.
        let moved = image.with_file_name("Mako.AppImage");
        fs::rename(&image, &moved).unwrap();
        place.files.appimage = Some(moved.clone());
        assert!(place.pick(Some(Gem::Blue)).unwrap());
        assert_eq!(value(&read(&place), "TryExec").unwrap(), moved.to_str().unwrap());
        assert!(place.pick(None).unwrap());
        assert_eq!(place.names(), [""; 0]);
      }

      #[test]
      fn it_brings_a_change_of_the_package_to_the_colored_launcher() {
        let place = Place::new();
        place.pick(Some(Gem::Blue)).unwrap();
        assert!(!place.pick(Some(Gem::Blue)).unwrap());
        let newer = PACKAGE.replace("Name=Mako", "Name=Mako 2");
        fs::write(place.system[0].join("applications").join(PACKAGED), newer).unwrap();
        assert!(place.pick(Some(Gem::Blue)).unwrap());
        assert!(place.text().contains("Name=Mako 2\n"));
      }

      #[test]
      fn it_changes_and_removes_no_launcher_of_someone_else() {
        let place = Place::new();
        let path = place.launcher(PACKAGED);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, PACKAGE).unwrap();
        for color in [Some(Gem::Blue), None] {
          assert!(!place.pick(color).unwrap());
          assert_eq!((place.text().as_str(), place.home()), (PACKAGE, Home::Foreign));
        }
        // A link stays too, also one to a launcher with the mark.
        let target = place.root.path().join("target");
        fs::write(&target, MARK).unwrap();
        fs::remove_file(&path).unwrap();
        symlink(&target, &path).unwrap();
        for color in [Some(Gem::Blue), None] {
          assert!(!place.pick(color).unwrap());
          assert!(path.is_symlink());
          assert_eq!(fs::read_to_string(&target).unwrap(), MARK);
        }
        assert_eq!(place.names(), [PACKAGED]);
      }

      #[test]
      fn it_gives_the_window_back_to_a_package_that_comes_beside_the_appimage() {
        for by_package in [false, true] {
          let mut place = Place::with_appimage("Mako.AppImage");
          place.pick(Some(Gem::Blue)).unwrap();
          place.add_package();
          if by_package {
            place.files.appimage = None;
            place.files.program = place.programs[0].join("mako");
          }
          assert!(place.pick(Some(Gem::Blue)).unwrap());
          assert!(!place.launcher(NAMED).exists());
          assert_eq!(place.names().len(), if by_package { 2 } else { 0 });
        }
      }

      #[test]
      fn it_keeps_the_old_files_after_a_failed_write_and_tries_again() {
        let place = Place::new();
        place.pick(Some(Gem::Blue)).unwrap();
        let (names, text) = (place.names(), place.text());
        // A folder in the place of the next icon stops the write, also for root.
        let icon = place.data.join(format!(
          "mako/orb-{:06x}.png",
          hex(super::super::super::super::shades(Some(Gem::Gold))[2])
        ));
        fs::create_dir(&icon).unwrap();
        assert!(place.pick(Some(Gem::Gold)).is_err());
        assert_eq!(place.text(), text);
        assert!(place.names().contains(&names[1]));
        fs::remove_dir(&icon).unwrap();
        place.pick(Some(Gem::Gold)).unwrap();
        assert!(place.text().contains(icon.to_str().unwrap()));
      }

      #[test]
      fn it_leaves_no_launcher_without_its_icon_when_two_makos_disagree() {
        let place = Place::new();
        let other = Files {
          data: place.data.clone(),
          program: place.program.clone(),
          programs: place.programs.clone(),
          system: place.system.clone(),
          ..Files::default()
        };
        std::thread::scope(|scope| {
          scope.spawn(|| {
            for _ in 0..30 {
              place.pick(Some(Gem::Blue)).unwrap();
            }
          });
          scope.spawn(|| {
            for _ in 0..30 {
              other.want(None);
              other.settle().unwrap().unwrap();
            }
          });
        });
        assert!([0, 2].contains(&place.names().len()), "{:?}", place.names());
      }

      #[test]
      fn it_says_when_green_could_not_remove_an_icon() {
        let place = Place::new();
        place.pick(Some(Gem::Blue)).unwrap();
        let stuck = place.data.join("mako/orb-stuck.png");
        fs::create_dir(&stuck).unwrap();
        assert!(place.pick(None).is_err());
        fs::remove_dir(&stuck).unwrap();
        place.pick(None).unwrap();
        assert_eq!(place.names(), [""; 0]);
      }

      #[test]
      fn it_takes_only_the_last_color() {
        let place = Place::new();
        place.want(Some(Gem::Blue));
        place.want(Some(Gem::Gold));
        assert!(place.settle().unwrap().unwrap());
        assert!(place.settle().is_none());
        assert_eq!(place.names().len(), 2);
      }

      #[test]
      fn it_writes_a_color_changes_it_and_goes_back_to_green() {
        let place = Place::new();
        assert!(!place.pick(None).unwrap());
        assert!(!place.data.exists());
        for color in [Gem::Blue, Gem::Gold] {
          assert!(place.pick(Some(color)).unwrap());
          let names = place.names();
          assert_eq!(names.len(), 2);
          let icon = place.data.join("mako").join(&names[1]);
          assert!(place.text().contains(&format!("Icon={}\n", icon.display())));
          let picture = image::load_from_memory(&fs::read(icon).unwrap()).unwrap().into_rgba8();
          assert_eq!(picture, super::super::super::super::picture(Some(color), 512).unwrap());
        }
        assert!(place.pick(None).unwrap());
        assert_eq!(place.names(), [""; 0]);
      }

      #[test]
      fn it_writes_nothing_when_no_package_starts_this_program() {
        let mut place = Place::new();
        place.files.program = std::env::current_exe().unwrap();
        assert!(!place.pick(Some(Gem::Blue)).unwrap());
        assert!(!place.data.exists());
      }
    }

    mod with {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_looks_past_the_folders_that_the_appimage_mounts() {
        let place = Place::with_appimage("Mako.AppImage");
        let mount = place.root.path().join("mount").canonicalize().unwrap();
        let program = mount.join("usr/bin/mako");
        let variable = |name: &str| {
          let mount = mount.display();
          Some(match name {
            "APPDIR" => mount.to_string().into(),
            "APPIMAGE" => place.appimage.clone()?.into(),
            "PATH" => format!("{mount}/usr/bin:/usr/bin").into(),
            "XDG_DATA_DIRS" => format!("{mount}/usr/share:/nowhere").into(),
            _ => return None,
          })
        };
        let files = Files::with(place.data.clone(), program.clone(), variable);
        assert_eq!(files.system, [PathBuf::from("/nowhere")]);
        assert_eq!((files.home(), &files.program), (Home::AppImage, &program));
        // Another AppImage started this one.
        let files = Files::with(place.data.clone(), std::env::current_exe().unwrap(), variable);
        assert_eq!((files.appimage.as_ref(), files.home()), (None, Home::Missing));
      }
    }
  }

  mod first_word {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_reads_back_each_quoted_path() {
      for path in ["/a b", r#"/"a" 'b'"#, r"/a\b", "/$HOME/`c`", "/100%"] {
        let command = format!("{} --config x", quoted(path));
        assert_eq!(first_word(command.trim_start_matches("env ")), path);
      }
      assert!(quoted("/100%").starts_with("env "));
      assert_eq!(first_word("mako --config x"), "mako");
    }
  }

  mod is_gnome {
    use super::*;

    #[test]
    fn it_finds_gnome_among_the_names_of_the_desktop() {
      assert!(is_gnome("ubuntu:GNOME"));
      assert!(!is_gnome("KDE"));
      assert!(!is_gnome(""));
    }
  }
}
