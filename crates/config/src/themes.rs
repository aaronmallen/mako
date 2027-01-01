//! The folder with the themes of the user. A theme is a file there that ends in `.theme`, and its name is the rest.

use std::{
  fs::Permissions,
  io::{ErrorKind, Result, Write},
  path::{Path, PathBuf},
};

use crate::{
  Theme, ThemeError,
  theme::{LARGEST, read_source},
};

const ENDING: &str = ".theme";
/// The file that Makos lock to take turns.
const LOCK: &str = ".mako-lock";
/// How many characters the name of a new theme may have.
const LONGEST_NAME: usize = 64;

/// A file in the folder with the themes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListedTheme {
  pub name: String,
  /// The bytes that gave these colors, for a later comparison before a write.
  pub source: Vec<u8>,
  /// Its colors, or why nobody can use it.
  pub theme: std::result::Result<Theme, ThemeError>,
}

/// Why Mako does not take a name for a new theme.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum NameError {
  #[error("Type a name.")]
  Empty,
  #[error("A name cannot end with a dot or a space.")]
  End,
  #[error("A name cannot hold {0}")]
  Holds(char),
  #[error("A name cannot hold a character that does not show.")]
  Invisible,
  #[error("Use {LONGEST_NAME} characters at most. This has {0}.")]
  Long(usize),
  #[error("That name belongs to Mako.")]
  Own,
  #[error("A name cannot start with a dot.")]
  Start,
  #[error("A theme has that name already. Upper and lower case count as the same.")]
  Taken,
  #[error("Windows keeps that name for itself.")]
  Windows,
}

/// The two themes that Mako brings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnTheme {
  Dark,
  Light,
}

impl OwnTheme {
  pub const ALL: [Self; 2] = [Self::Dark, Self::Light];

  /// The one with this name, in any case of letters.
  pub fn named(name: &str) -> Option<Self> {
    Self::ALL.into_iter().find(|own| own.name().eq_ignore_ascii_case(name))
  }

  /// The name that the settings give it.
  pub const fn name(self) -> &'static str {
    match self {
      Self::Dark => "mako-dark",
      Self::Light => "mako-light",
    }
  }
}

/// Why Mako did not write or delete a theme. Nothing changed then.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SaveError {
  #[error("the disk is full")]
  Full,
  #[error("{0}")]
  Io(ErrorKind),
  #[error("{0}")]
  Name(NameError),
  #[error("no right to write in this folder")]
  NoRight,
  #[error("no right to delete in this folder")]
  NoRightToDelete,
  #[error("the file {0}")]
  Theme(ThemeError),
}

impl From<std::io::Error> for SaveError {
  fn from(error: std::io::Error) -> Self {
    match error.kind() {
      ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => Self::NoRight,
      ErrorKind::QuotaExceeded | ErrorKind::StorageFull => Self::Full,
      kind => Self::Io(kind),
    }
  }
}

/// The folder with the themes of the user, which need not be there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Themes {
  folder: PathBuf,
}

impl Themes {
  pub(crate) const fn new(folder: PathBuf) -> Self {
    Self {
      folder,
    }
  }

  /// Writes a new theme, and never over a file that is there.
  pub fn create(&self, name: &str, text: &[u8]) -> std::result::Result<(), SaveError> {
    if text.len() > LARGEST {
      return Err(SaveError::Theme(ThemeError::TooLarge));
    }
    check_name(name, []).map_err(SaveError::Name)?;
    std::fs::create_dir_all(&self.folder)?;
    let _turn = self.take_turn()?;
    let path = self.folder.join(format!("{name}{ENDING}"));
    let file = half_written(&path, None, text)?;
    #[cfg(test)]
    tests::act_meanwhile();
    let wanted = format!("{name}{ENDING}").to_lowercase();
    for entry in self.folder.read_dir()? {
      if entry?.file_name().to_string_lossy().to_lowercase() == wanted {
        return Err(SaveError::Name(NameError::Taken));
      }
    }
    match file.persist_noclobber(&path) {
      Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Err(SaveError::Name(NameError::Taken)),
      Err(error) => Err(error.error.into()),
      Ok(_) => Ok(()),
    }
  }

  pub const fn folder(&self) -> &PathBuf {
    &self.folder
  }

  /// Every theme in the folder, by name. It reads each file, which can take a while.
  pub fn list(&self) -> Result<Vec<ListedTheme>> {
    let entries = match self.folder.read_dir() {
      Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
      entries => entries?,
    };
    let mut themes = Vec::new();
    for entry in entries {
      let entry = entry?;
      let file = entry.file_name();
      let shown = file.to_string_lossy();
      let Some(name) = shown.strip_suffix(ENDING).filter(|_| !shown.starts_with('.')) else {
        continue;
      };
      // This follows a link, as the type of the entry does not.
      if entry.path().is_dir() {
        continue;
      }
      let source = if file.to_str().is_some() {
        self.source(name)
      } else {
        Err(ThemeError::OddName)
      };
      let theme = source.as_deref().map_err(|error| *error).and_then(Theme::parse);
      themes.push(ListedTheme {
        name: name.into(),
        source: source.unwrap_or_default(),
        theme: theme.map_err(|error| {
          if error == ThemeError::Gone {
            ThemeError::OddName
          } else {
            error
          }
        }),
      });
    }
    themes.sort_by_cached_key(|theme| (theme.name.to_lowercase(), theme.name.clone()));
    Ok(themes)
  }

  /// Reads the theme with this name. A name that leads out of the folder is that of no theme.
  pub fn read(&self, name: &str) -> std::result::Result<Theme, ThemeError> {
    Theme::parse(&self.source(name)?)
  }

  /// Deletes a theme that still holds `old`, or its link. When it holds something else, that comes back and it stays.
  pub fn remove(&self, name: &str, old: &[u8]) -> std::result::Result<Option<Vec<u8>>, SaveError> {
    let no_right = |error: std::io::Error| match error.into() {
      SaveError::NoRight => SaveError::NoRightToDelete,
      error => error,
    };
    let _turn = match self.take_turn() {
      // Nothing is left to delete without the folder.
      Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
      turn => turn.map_err(no_right)?,
    };
    #[cfg(test)]
    tests::act_meanwhile();
    match self.source(name) {
      Err(ThemeError::Gone) => Ok(None),
      Err(error) => Err(SaveError::Theme(error)),
      Ok(now) if now != old => Ok(Some(now)),
      // The same moment stays as in `save`.
      Ok(_) => match std::fs::remove_file(self.path(name).ok_or(SaveError::Theme(ThemeError::Gone))?) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(no_right(error)),
        _ => Ok(None),
      },
    }
  }

  /// Puts this text in the file of a theme that still holds `old` or is gone. When it holds something else, that comes
  /// back and the file stays as it is. A link stays a link, and a file keeps its rights.
  pub fn save(&self, name: &str, old: &[u8], text: &[u8]) -> std::result::Result<Option<Vec<u8>>, SaveError> {
    if text.len() > LARGEST {
      return Err(SaveError::Theme(ThemeError::TooLarge));
    }
    let path = self.path(name).ok_or(SaveError::Theme(ThemeError::OddName))?;
    std::fs::create_dir_all(&self.folder)?;
    let _turn = self.take_turn()?;
    let was_link = path.is_symlink();
    let is_there = match self.source(name) {
      Err(ThemeError::Gone) => false,
      Err(error) => return Err(SaveError::Theme(error)),
      Ok(now) if now != old => return Ok(Some(now)),
      Ok(_) => true,
    };
    let (target, rights) = if is_there {
      let target = std::fs::canonicalize(&path)?;
      // A new file could take the place of one that nobody may write, so it asks for the right first.
      let rights = std::fs::File::options()
        .write(true)
        .open(&target)?
        .metadata()?
        .permissions();
      (target, Some(rights))
    } else {
      (path.clone(), None)
    };
    let file = half_written(&target, rights, text)?.into_temp_path();
    #[cfg(test)]
    tests::act_meanwhile();
    let now = match self.source(name) {
      Err(ThemeError::Gone) if !was_link => {
        return match file.persist_noclobber(&target) {
          Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
            self.source(name).map(Some).map_err(SaveError::Theme)
          }
          result => result.map(|()| None).map_err(|error| error.error.into()),
        };
      }
      now => now.map_err(SaveError::Theme)?,
    };
    // The name leads to another file than before, even if that one holds the same text.
    if !is_there || std::fs::canonicalize(&path)? != target {
      return Ok(Some(now));
    }
    let now = read_source(&target).map_err(SaveError::Theme)?;
    if now != old {
      return Ok(Some(now));
    }
    // Another program that saves the file in the moment before this still loses its text. No system can compare and
    // replace a file in one step.
    std::fs::rename(&file, target)?;
    Ok(None)
  }

  /// The text of the theme with this name, also when it is broken.
  pub fn source(&self, name: &str) -> std::result::Result<Vec<u8>, ThemeError> {
    if OwnTheme::named(name).is_some() {
      return Err(ThemeError::OwnName);
    }
    let path = self.path(name).ok_or(ThemeError::Gone)?;
    match read_source(&path) {
      Err(ThemeError::Io(ErrorKind::NotFound)) if path.is_symlink() => Err(ThemeError::DeadLink),
      Err(ThemeError::Io(ErrorKind::NotFound)) => Err(ThemeError::Gone),
      source => source,
    }
  }

  /// The file of a theme, unless its name could lead out of the folder on some system.
  fn path(&self, name: &str) -> Option<PathBuf> {
    let is_safe = !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':', '\0']);
    is_safe.then(|| self.folder.join(format!("{name}{ENDING}")))
  }

  /// Waits until no other Mako writes here.
  fn take_turn(&self) -> Result<std::fs::File> {
    let file = std::fs::File::options()
      .create(true)
      .truncate(false)
      .write(true)
      .open(self.folder.join(LOCK))?;
    file.lock()?;
    Ok(file)
  }
}

/// Says why a new theme cannot have this name, beside these.
pub fn check_name<'a>(name: &str, taken: impl IntoIterator<Item = &'a str>) -> std::result::Result<(), NameError> {
  let stem = name.split('.').next().unwrap_or_default().trim_end().to_lowercase();
  let is_port = |port: &str| {
    let number = stem.strip_prefix(port).unwrap_or_default();
    number.chars().count() == 1 && number.contains(|c: char| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
  };
  let is_of_windows = ["aux", "con", "nul", "prn"].contains(&stem.as_str()) || is_port("com") || is_port("lpt");
  if name.trim().is_empty() {
    Err(NameError::Empty)
  } else if name.starts_with('.') {
    Err(NameError::Start)
  } else if let Some(sign) = name.chars().find(|sign| "/\\:*?\"<>|".contains(*sign)) {
    Err(NameError::Holds(sign))
  } else if name.chars().any(char::is_control) {
    Err(NameError::Invisible)
  } else if name.ends_with(['.', ' ']) {
    Err(NameError::End)
  } else if name.chars().count() > LONGEST_NAME {
    Err(NameError::Long(name.chars().count()))
  } else if OwnTheme::named(name).is_some() {
    Err(NameError::Own)
  } else if is_of_windows {
    Err(NameError::Windows)
  } else if taken
    .into_iter()
    .any(|other| other.to_lowercase() == name.to_lowercase())
  {
    Err(NameError::Taken)
  } else {
    Ok(())
  }
}

/// A new file beside this one with the whole text, which can take its place. What a stop left there goes first.
fn half_written(path: &Path, rights: Option<Permissions>, text: &[u8]) -> Result<tempfile::NamedTempFile> {
  mako_files::sweep(path)?;
  let mut builder = tempfile::Builder::new();
  // `sweep` finds it by this name.
  let prefix = mako_files::prefix(path);
  builder.prefix(&prefix);
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;

    // As any program makes a file, and not for this user alone.
    builder.permissions(Permissions::from_mode(0o666));
  }
  let mut file = builder.tempfile_in(path.parent().unwrap_or(Path::new(".")))?;
  if let Some(rights) = rights {
    file.as_file().set_permissions(rights)?;
  }
  file.write_all(text)?;
  mako_files::sync(file.as_file())?;
  Ok(file)
}

#[cfg(test)]
mod tests {
  use std::cell::RefCell;

  use super::*;

  thread_local! {
    static MEANWHILE: RefCell<Option<Act>> = const { RefCell::new(None) };
  }

  type Act = Box<dyn FnMut()>;

  /// Does what the test asked for, right before Mako looks whether the file is as it was.
  pub fn act_meanwhile() {
    MEANWHILE.with_borrow_mut(|act| act.iter_mut().for_each(|act| act()));
  }

  /// Lets another program act each time that Mako is about to change a file, in this test alone.
  fn meanwhile(act: impl FnMut() + 'static) {
    MEANWHILE.set(Some(Box::new(act)));
  }

  mod check_name {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_says_why_a_name_cannot_be() {
      let long = "é".repeat(65);
      for (name, reason) in [
        ("", "Type a name."),
        ("  ", "Type a name."),
        (
          "coal",
          "A theme has that name already. Upper and lower case count as the same.",
        ),
        ("mako-dark", "That name belongs to Mako."),
        ("Mako-Light", "That name belongs to Mako."),
        (".dark", "A name cannot start with a dot."),
        ("dark.", "A name cannot end with a dot or a space."),
        ("dark ", "A name cannot end with a dot or a space."),
        ("a/b", "A name cannot hold /"),
        ("a\\b", "A name cannot hold \\"),
        ("a\nb", "A name cannot hold a character that does not show."),
        ("con", "Windows keeps that name for itself."),
        ("COM0", "Windows keeps that name for itself."),
        ("NUL.old", "Windows keeps that name for itself."),
        ("lpt1", "Windows keeps that name for itself."),
        (&long, "Use 64 characters at most. This has 65."),
      ] {
        let error = check_name(name, ["Coal"]).unwrap_err();
        assert_eq!(error.to_string(), reason, "{name}");
      }
    }

    #[test]
    fn it_takes_the_rest() {
      let long = "é".repeat(64);
      for name in ["my nord", "nord.2", "con man", "com", "com10", "émile", &long] {
        assert_eq!(check_name(name, ["Coal"]), Ok(()), "{name}");
      }
    }
  }

  mod own_theme {
    use super::*;

    mod named {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_takes_any_case_of_letters() {
        assert_eq!(OwnTheme::named("Mako-DARK"), Some(OwnTheme::Dark));
        assert_eq!(OwnTheme::named("mako-light"), Some(OwnTheme::Light));
        assert_eq!(OwnTheme::named("mako"), None);
      }
    }
  }

  mod save_error {
    use super::*;

    mod from_error {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_names_a_full_disk() {
        for kind in [ErrorKind::QuotaExceeded, ErrorKind::StorageFull] {
          assert_eq!(
            SaveError::from(std::io::Error::from(kind)).to_string(),
            "the disk is full"
          );
        }
      }
    }
  }

  mod themes {
    use super::*;

    const GOOD: &str = "theme[title]=\"#ff\"";

    /// Takes the right to write in a folder away. It says no for root, whom nothing stops.
    #[cfg(unix)]
    fn close(folder: &Path) -> bool {
      use std::os::unix::fs::PermissionsExt;

      std::fs::set_permissions(folder, Permissions::from_mode(0o555)).unwrap();
      let is_closed = std::fs::write(folder.join("probe"), "").is_err();
      if !is_closed {
        open_again(folder);
      }
      is_closed
    }

    /// The files in the folder, by name, without the one that Makos lock.
    fn files(themes: &Themes) -> Vec<String> {
      let entries = themes.folder().read_dir().unwrap();
      let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
      let mut names: Vec<_> = names.filter(|name| name != LOCK).collect();
      names.sort();
      names
    }

    #[cfg(unix)]
    fn open_again(folder: &Path) {
      use std::os::unix::fs::PermissionsExt;

      std::fs::set_permissions(folder, Permissions::from_mode(0o755)).unwrap();
    }

    /// A folder of themes inside another one, with these files.
    fn themes(files: &[(&str, &str)]) -> (tempfile::TempDir, Themes) {
      let directory = tempfile::tempdir().unwrap();
      let folder = directory.path().join("themes");
      std::fs::create_dir(&folder).unwrap();
      for (name, source) in files {
        std::fs::write(folder.join(name), source).unwrap();
      }
      (directory, Themes::new(folder))
    }

    mod create {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_makes_the_folder_too() {
        let directory = tempfile::tempdir().unwrap();
        let themes = Themes::new(directory.path().join("mako/themes"));
        themes.create("my nord", GOOD.as_bytes()).unwrap();
        assert_eq!(themes.source("my nord").unwrap(), GOOD.as_bytes());
        assert_eq!(files(&themes), ["my nord.theme"]);
      }

      #[test]
      fn it_never_writes_over_a_theme() {
        let (_directory, themes) = themes(&[("Nord.theme", GOOD)]);
        for name in ["Nord", "nord"] {
          assert_eq!(themes.create(name, b"new"), Err(SaveError::Name(NameError::Taken)));
        }
        // It comes between the check and the write.
        let path = themes.folder().join("late.theme");
        meanwhile(move || std::fs::write(&path, "late").unwrap());
        assert_eq!(themes.create("Late", b"new"), Err(SaveError::Name(NameError::Taken)));
        assert_eq!(themes.create("late", b"new"), Err(SaveError::Name(NameError::Taken)));
        assert_eq!(themes.source("Nord").unwrap(), GOOD.as_bytes());
        assert_eq!(themes.source("late").unwrap(), b"late");
        assert_eq!(files(&themes), ["Nord.theme", "late.theme"]);
      }

      #[test]
      fn it_refuses_a_file_that_mako_could_not_open() {
        let (_directory, themes) = themes(&[]);
        let result = themes.create("large", &[b'x'; LARGEST + 1]);
        assert_eq!(result, Err(SaveError::Theme(ThemeError::TooLarge)));
        assert_eq!(files(&themes), [""; 0]);
      }
    }

    mod list {
      use pretty_assertions::assert_eq;

      use super::*;

      /// Each name, with why nobody can use it.
      fn listed(themes: &Themes) -> Vec<(String, Option<ThemeError>)> {
        let list = themes.list().unwrap();
        list.into_iter().map(|theme| (theme.name, theme.theme.err())).collect()
      }

      #[cfg(unix)]
      #[test]
      fn it_follows_links() {
        use std::os::unix::fs::symlink;

        let (directory, themes) = themes(&[]);
        let elsewhere = directory.path().join("elsewhere");
        std::fs::write(&elsewhere, GOOD).unwrap();
        symlink(&elsewhere, themes.folder().join("linked.theme")).unwrap();
        symlink(directory.path().join("nothing"), themes.folder().join("dead.theme")).unwrap();
        symlink(directory.path(), themes.folder().join("folder.theme")).unwrap();
        assert_eq!(
          listed(&themes),
          [("dead".into(), Some(ThemeError::DeadLink)), ("linked".into(), None)]
        );
      }

      #[test]
      fn it_gives_each_theme_by_name() {
        let (_directory, themes) = themes(&[
          ("nord.theme", GOOD),
          ("Coal.theme", GOOD),
          ("half.theme", "theme[title]="),
          ("amber night.theme", GOOD),
          (".hidden.theme", GOOD),
          (".theme", GOOD),
          ("notes.md", GOOD),
          ("nord.theme.bak", GOOD),
        ]);
        std::fs::create_dir(themes.folder().join("more.theme")).unwrap();
        assert_eq!(
          listed(&themes),
          [
            ("amber night".into(), None),
            ("Coal".into(), None),
            ("half".into(), Some(ThemeError::NoColor)),
            ("nord".into(), None),
          ]
        );
        assert_eq!(
          themes.list().unwrap()[0].theme.as_ref().unwrap().color("title"),
          Some(0xff_ff_ff)
        );
      }

      #[test]
      fn it_gives_none_without_a_folder_and_the_reason_when_it_cannot_read() {
        let directory = tempfile::tempdir().unwrap();
        assert_eq!(Themes::new(directory.path().join("themes")).list().unwrap(), []);
        let file = directory.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert!(Themes::new(file).list().is_err());
      }

      #[test]
      fn it_refuses_a_file_with_a_name_of_mako() {
        let (_directory, themes) = themes(&[("Mako-Dark.theme", GOOD), ("mako-light.theme", GOOD)]);
        assert_eq!(
          listed(&themes),
          [
            ("Mako-Dark".into(), Some(ThemeError::OwnName)),
            ("mako-light".into(), Some(ThemeError::OwnName)),
          ]
        );
      }

      // macOS takes no such name, and Windows neither.
      #[cfg(target_os = "linux")]
      #[test]
      fn it_refuses_a_name_that_no_setting_can_hold() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let (_directory, themes) = themes(&[("a:b.theme", GOOD)]);
        std::fs::write(themes.folder().join(OsStr::from_bytes(b"\xff.theme")), GOOD).unwrap();
        assert_eq!(
          listed(&themes),
          [
            ("a:b".into(), Some(ThemeError::OddName)),
            ("\u{fffd}".into(), Some(ThemeError::OddName)),
          ]
        );
      }
    }

    mod read {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_never_leaves_the_folder() {
        let (directory, themes) = themes(&[("nord.theme", GOOD)]);
        std::fs::write(directory.path().join("out.theme"), GOOD).unwrap();
        assert!(themes.read("nord").is_ok());
        let full = directory.path().join("out");
        for name in [
          "../out",
          "..\\out",
          "../themes/nord",
          "./nord",
          "..",
          "",
          "C:out",
          "C:\\out",
          "nord\0",
          full.to_str().unwrap(),
          "gone",
        ] {
          assert_eq!(themes.read(name), Err(ThemeError::Gone), "{name}");
        }
      }
    }

    mod remove {
      use pretty_assertions::assert_eq;

      use super::*;

      #[cfg(unix)]
      #[test]
      fn it_deletes_a_link_and_not_what_it_leads_to() {
        let (directory, themes) = themes(&[]);
        let elsewhere = directory.path().join("elsewhere");
        std::fs::write(&elsewhere, GOOD).unwrap();
        std::os::unix::fs::symlink(&elsewhere, themes.folder().join("linked.theme")).unwrap();
        assert_eq!(themes.remove("linked", GOOD.as_bytes()), Ok(None));
        assert_eq!(files(&themes), [""; 0]);
        assert_eq!(std::fs::read(elsewhere).unwrap(), GOOD.as_bytes());
      }

      #[test]
      fn it_deletes_only_what_mako_read() {
        let (_directory, themes) = themes(&[("nord.theme", GOOD)]);
        assert_eq!(themes.remove("nord", b"old"), Ok(Some(GOOD.into())));
        let path = themes.folder().join("nord.theme");
        meanwhile(move || std::fs::write(&path, "late").unwrap());
        assert_eq!(themes.remove("nord", GOOD.as_bytes()), Ok(Some(b"late".into())));
        assert_eq!(files(&themes), ["nord.theme"]);
        assert_eq!(themes.remove("nord", b"late"), Ok(None));
        assert_eq!(files(&themes), [""; 0]);
      }

      #[cfg(unix)]
      #[test]
      fn it_says_when_it_has_no_right() {
        let (_directory, themes) = themes(&[("nord.theme", GOOD)]);
        if !close(themes.folder()) {
          return;
        }
        let result = themes.remove("nord", GOOD.as_bytes());
        open_again(themes.folder());
        assert_eq!(result, Err(SaveError::NoRightToDelete));
        assert_eq!(files(&themes), ["nord.theme"]);
      }

      #[test]
      fn it_takes_a_file_that_is_gone_as_done() {
        let (_directory, themes) = themes(&[]);
        assert_eq!(themes.remove("nord", b"old"), Ok(None));
      }
    }

    mod save {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_back_what_another_program_wrote() {
        let (_directory, themes) = themes(&[("nord.theme", GOOD)]);
        assert_eq!(themes.save("nord", b"old", b"new"), Ok(Some(GOOD.into())));
        let path = themes.folder().join("nord.theme");
        meanwhile(move || std::fs::write(&path, "late").unwrap());
        assert_eq!(themes.save("nord", GOOD.as_bytes(), b"new"), Ok(Some(b"late".into())));
        assert_eq!(themes.source("nord").unwrap(), b"late");
        assert_eq!(files(&themes), ["nord.theme"]);
      }

      #[cfg(unix)]
      #[test]
      fn it_keeps_a_link_and_the_rights() {
        use std::os::unix::fs::PermissionsExt;

        let (directory, themes) = themes(&[]);
        let elsewhere = directory.path().join("elsewhere");
        std::fs::write(&elsewhere, GOOD).unwrap();
        std::fs::set_permissions(&elsewhere, Permissions::from_mode(0o640)).unwrap();
        let link = themes.folder().join("linked.theme");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        assert_eq!(themes.save("linked", GOOD.as_bytes(), b"new"), Ok(None));
        assert!(link.is_symlink());
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"new");
        assert_eq!(elsewhere.metadata().unwrap().permissions().mode() & 0o777, 0o640);
      }

      #[test]
      fn it_keeps_a_theme_that_just_came() {
        // The text that Mako knew is no reason to write over the new file.
        for late in ["late", GOOD] {
          let (_directory, themes) = themes(&[]);
          let path = themes.folder().join("nord.theme");
          meanwhile(move || std::fs::write(&path, late).unwrap());
          assert_eq!(themes.save("nord", GOOD.as_bytes(), b"new"), Ok(Some(late.into())));
          assert_eq!(themes.source("nord").unwrap(), late.as_bytes());
          assert_eq!(files(&themes), ["nord.theme"]);
        }
      }

      #[test]
      fn it_leaves_the_old_file_after_a_stop() {
        let (_directory, themes) = themes(&[("nord.theme", GOOD)]);
        meanwhile(|| panic!("a stop"));
        let stopped = std::panic::AssertUnwindSafe(|| themes.save("nord", GOOD.as_bytes(), b"new"));
        assert!(std::panic::catch_unwind(stopped).is_err());
        assert_eq!(themes.source("nord").unwrap(), GOOD.as_bytes());
        // A real stop leaves the new file too, and the next save clears it.
        std::fs::write(themes.folder().join(".mako-save-nord.theme.a1B2c3"), "half").unwrap();
        meanwhile(|| {});
        assert_eq!(themes.save("nord", GOOD.as_bytes(), b"new"), Ok(None));
        assert_eq!(files(&themes), ["nord.theme"]);
      }

      #[test]
      fn it_lets_one_of_two_makos_win() {
        let (_directory, themes) = themes(&[("nord.theme", GOOD)]);
        for _ in 0..20 {
          let old = themes.source("nord").unwrap();
          let results = std::thread::scope(|scope| {
            let save = |text: &'static [u8]| {
              let (themes, old) = (&themes, &old);
              scope.spawn(move || (text, themes.save("nord", old, text).unwrap()))
            };
            [save(b"one"), save(b"two")].map(|save| save.join().unwrap())
          });
          let now = themes.source("nord").unwrap();
          let won: Vec<_> = results
            .iter()
            .filter(|(_, other)| other.is_none())
            .map(|(text, _)| *text)
            .collect();
          assert_eq!(won, [now.as_slice()]);
          assert!(results.contains(&(if now == b"one" { b"two" } else { b"one" }, Some(now))));
          std::fs::write(themes.folder().join("nord.theme"), GOOD).unwrap();
        }
      }

      #[test]
      fn it_refuses_a_file_that_mako_could_not_open() {
        let (_directory, themes) = themes(&[("nord.theme", GOOD)]);
        let result = themes.save("nord", GOOD.as_bytes(), &[b'x'; LARGEST + 1]);
        assert_eq!(result, Err(SaveError::Theme(ThemeError::TooLarge)));
        assert_eq!(themes.source("nord").unwrap(), GOOD.as_bytes());
      }

      #[cfg(unix)]
      #[test]
      fn it_says_when_it_has_no_right() {
        use std::os::unix::fs::PermissionsExt;

        let (_directory, themes) = themes(&[("nord.theme", GOOD)]);
        if !close(themes.folder()) {
          return;
        }
        let results = [
          themes.save("nord", GOOD.as_bytes(), b"new").map(|_| ()),
          themes.create("other", b"new"),
        ];
        open_again(themes.folder());
        assert_eq!(results, [Err(SaveError::NoRight), Err(SaveError::NoRight)]);
        let path = themes.folder().join("nord.theme");
        std::fs::set_permissions(&path, Permissions::from_mode(0o444)).unwrap();
        assert_eq!(themes.save("nord", GOOD.as_bytes(), b"new"), Err(SaveError::NoRight));
        assert_eq!(themes.source("nord").unwrap(), GOOD.as_bytes());
        assert_eq!(files(&themes), ["nord.theme"]);
      }

      #[test]
      fn it_writes_a_file_that_is_gone_again() {
        let (_directory, themes) = themes(&[]);
        assert_eq!(themes.save("nord", GOOD.as_bytes(), b"new"), Ok(None));
        assert_eq!(themes.source("nord").unwrap(), b"new");
        let path = themes.folder().join("nord.theme");
        meanwhile(move || std::fs::remove_file(&path).unwrap());
        assert_eq!(themes.save("nord", b"new", b"newer"), Ok(None));
        assert_eq!(themes.source("nord").unwrap(), b"newer");
      }

      #[cfg(unix)]
      #[test]
      fn it_writes_nothing_once_the_link_leads_elsewhere() {
        use std::os::unix::fs::symlink;

        for second in [Some("second"), Some(GOOD), None] {
          let (directory, themes) = themes(&[]);
          let [one, two] = ["one", "two"].map(|name| directory.path().join(name));
          std::fs::write(&one, GOOD).unwrap();
          std::fs::write(&two, second.unwrap_or_default()).unwrap();
          let link = themes.folder().join("linked.theme");
          symlink(&one, &link).unwrap();
          let (first, other) = (one.clone(), two.clone());
          meanwhile(move || {
            std::fs::write(&first, "late").unwrap();
            std::fs::remove_file(&link).unwrap();
            if second.is_some() {
              symlink(&other, &link).unwrap();
            }
          });
          let result = themes.save("linked", GOOD.as_bytes(), b"new");
          let expected = second.map(|text| Some(text.into()));
          assert_eq!(result, expected.ok_or(SaveError::Theme(ThemeError::Gone)));
          assert_eq!(std::fs::read(&one).unwrap(), b"late");
          assert_eq!(std::fs::read(&two).unwrap(), second.unwrap_or_default().as_bytes());
        }
      }
    }
  }
}
