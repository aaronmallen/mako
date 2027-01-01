use std::{
  ffi::OsStr,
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
    let system = std::env::var_os("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty());
    Self {
      data: dir_spec::data_home().unwrap_or_default(),
      program: std::env::current_exe().unwrap_or_default(),
      programs: split(&std::env::var_os("PATH").unwrap_or_default()),
      system: split(system.as_deref().unwrap_or(OsStr::new("/usr/local/share:/usr/share"))),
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
    let own = self.launcher();
    let named = format!("{APP_ID}.desktop");
    let is_foreign = |path: PathBuf| path.symlink_metadata().is_ok() && !is_ours(&path);
    if self.data.as_os_str().is_empty() || self.packaged().is_none() {
      Home::Missing
    } else if is_foreign(own)
      || std::iter::once(&self.data)
        .chain(&self.system)
        // A dock takes a launcher with the name of the window before any other.
        .any(|data| is_foreign(data.join("applications").join(&named)))
    {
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
    if self.home() != Home::Package {
      return Ok(false);
    }
    let folder = self.data.join("mako");
    let launcher = self.launcher();
    let Some(color) = color else {
      if launcher.symlink_metadata().is_err() && icons(&folder)?.is_empty() {
        return Ok(false);
      }
      let _turn = turn(&folder);
      if is_ours(&launcher) {
        remove(&launcher)?;
      }
      remove_icons(&folder, None)?;
      return Ok(true);
    };
    make_folder(&folder)?;
    let _turn = turn(&folder);
    let Some((text, program)) = self.packaged().filter(|_| self.home() == Home::Package) else {
      return Ok(false);
    };
    // Each color has a name of its own, since GNOME keeps the picture that it read under a name.
    let icon = folder.join(format!("orb-{:06x}.png", hex(super::shades(Some(color))[2])));
    let picture = super::png(Some(color)).map_err(Error::other)?;
    let text = colored(&text, as_text(&icon)?, as_text(&program)?);
    make_folder(&self.data.join("applications"))?;
    // The icon goes first and the old one last, so that a launcher always names one that is there.
    let changed = write(&icon, &picture)? | write(&launcher, text.as_bytes())?;
    remove_icons(&folder, Some(&icon))?;
    Ok(changed)
  }

  fn launcher(&self) -> PathBuf {
    self.data.join("applications").join(PACKAGED)
  }

  /// The launcher of the package this Mako came with, and the program that it starts.
  fn packaged(&self) -> Option<(String, PathBuf)> {
    let text = self
      .system
      .iter()
      .find_map(|data| fs::read_to_string(data.join("applications").join(PACKAGED)).ok())?;
    let command = text.lines().find_map(|line| line.strip_prefix("Exec="))?;
    let name = command.split_whitespace().next()?.trim_matches('"');
    // Joined to a folder, a whole path stays as it is.
    let program = self
      .programs
      .iter()
      .map(|folder| folder.join(name))
      .find(|path| path.is_file())?;
    (program.canonicalize().ok()? == self.program.canonicalize().ok()?).then_some((text, program))
  }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Home {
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
      let has_changed = result.is_ok_and(|changed| changed || home == Home::Package && !pause.is_zero());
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

/// The packaged launcher with this icon. `TryExec` hides it from the menus once the program is gone.
fn colored(text: &str, icon: &str, program: &str) -> String {
  let escape = |value: &str| value.replace('\\', r"\\");
  let own = [
    format!("Icon={}", escape(icon)),
    format!("StartupWMClass={APP_ID}"),
    format!("TryExec={}", escape(program)),
    MARK.to_owned(),
  ];
  let key = |line: &str| line.split('=').next().unwrap_or_default().trim_end().to_owned();
  let keys = own.each_ref().map(|line| key(line));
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn make_folder(path: &Path) -> Result<()> {
  at(path, fs::create_dir_all(path))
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

fn split(paths: &OsStr) -> Vec<PathBuf> {
  std::env::split_paths(paths).filter(|path| path.is_absolute()).collect()
}

/// Waits until no other Mako changes these files. Where the system locks no folder it goes on without.
fn turn(folder: &Path) -> Option<File> {
  let file = File::open(folder).and_then(|file| file.lock().map(|()| file));
  file
    .inspect_err(|error| log::warn!("cannot lock {}: {error}", folder.display()))
    .ok()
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
      fs::read_to_string(self.launcher()).unwrap()
    }
  }

  impl Deref for Place {
    type Target = Files;

    fn deref(&self) -> &Files {
      &self.files
    }
  }

  const PACKAGE: &str = "[Desktop Entry]\nExec=mako \nIcon=mako\nName=Mako\nTerminal=false\nType=Application\n\n\
    [Desktop Action new]\nIcon=new\nName=New\n";

  mod colored {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_keeps_the_other_lines_and_escapes_the_paths() {
      assert_eq!(
        colored(PACKAGE, r"/a\b.png", "/usr/bin/mako"),
        "[Desktop Entry]\nIcon=/a\\\\b.png\nStartupWMClass=dev.aaronmallen.mako\nTryExec=/usr/bin/mako\n\
          X-Mako-Orb=true\nExec=mako \nName=Mako\nTerminal=false\nType=Application\n\n\
          [Desktop Action new]\nIcon=new\nName=New\n"
      );
    }
  }

  mod files {
    use super::*;

    mod home {
      use pretty_assertions::assert_eq;

      use super::*;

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
        let path = place.launcher();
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
