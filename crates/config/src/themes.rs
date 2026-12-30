//! The folder with the themes of the user. A theme is a file there that ends in `.theme`, and its name is the rest.

use std::{
  io::{ErrorKind, Result},
  path::PathBuf,
};

use crate::{Theme, ThemeError};

const ENDING: &str = ".theme";

/// A file in the folder with the themes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListedTheme {
  pub name: String,
  /// Its colors, or why nobody can use it.
  pub theme: std::result::Result<Theme, ThemeError>,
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
      let theme = if file.to_str().is_some() {
        self.read(name)
      } else {
        Err(ThemeError::OddName)
      };
      themes.push(ListedTheme {
        name: name.into(),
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
    if OwnTheme::named(name).is_some() {
      return Err(ThemeError::OwnName);
    }
    let path = self.path(name).ok_or(ThemeError::Gone)?;
    match Theme::read(&path) {
      Err(ThemeError::Io(ErrorKind::NotFound)) if path.is_symlink() => Err(ThemeError::DeadLink),
      Err(ThemeError::Io(ErrorKind::NotFound)) => Err(ThemeError::Gone),
      theme => theme,
    }
  }

  /// The file of a theme, unless its name could lead out of the folder on some system.
  fn path(&self, name: &str) -> Option<PathBuf> {
    let is_safe = !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':', '\0']);
    is_safe.then(|| self.folder.join(format!("{name}{ENDING}")))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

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

  mod themes {
    use super::*;

    const GOOD: &str = "theme[title]=\"#ff\"";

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
  }
}
