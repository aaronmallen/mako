//! The themes that the settings name for the two modes: reading them, and following their files.

use std::{
  sync::mpsc::{Receiver, channel},
  time::Duration,
};

use mako_config::{OwnTheme, Settings, Theme, ThemeError, Themes};

use crate::palette::Palette;

/// How long the window waits for the first theme, so that it need not open in other colors.
const PATIENCE: Duration = Duration::from_millis(500);

type Answer = Result<Theme, ThemeError>;

struct Followed {
  /// The answer of the look that is under way.
  answer: Option<Receiver<Answer>>,
  /// Whether the last look failed while a theme shows. Another program may just write the file.
  is_doubtful: bool,
  name: String,
  state: State,
}

impl Followed {
  fn new(name: &str) -> Self {
    Self {
      answer: None,
      is_doubtful: false,
      name: name.into(),
      state: OwnTheme::named(name).map_or(State::Waiting, State::Own),
    }
  }

  fn follow(&mut self, files: &Themes) -> bool {
    let answer = self.answer.as_ref().and_then(|answer| answer.try_recv().ok());
    let is_changed = answer.is_some_and(|answer| {
      self.answer = None;
      self.take(answer)
    });
    if self.answer.is_none() {
      self.look(files);
    }
    is_changed
  }

  /// Reads the file on a thread of its own, since a share can hold it up for good.
  fn look(&mut self, files: &Themes) {
    if matches!(self.state, State::Own(_)) {
      return;
    }
    let (files, name) = (files.clone(), self.name.clone());
    let (sender, answer) = channel();
    #[cfg(test)]
    let waiting = std::thread::current();
    let started = std::thread::Builder::new().name("theme".into()).spawn(move || {
      #[cfg(test)]
      tests::wait_while_held();
      // Nobody listens once the settings name another theme.
      let _ = sender.send(files.read(&name));
      // The app asks for the answer on a timer. A test waits for something to happen.
      #[cfg(test)]
      waiting.unpark();
    });
    match started {
      Ok(_) => self.answer = Some(answer),
      Err(error) => log::warn!("cannot look at the file of a theme: {error}"),
    }
  }

  fn start(&mut self, files: &Themes) {
    self.look(files);
    let patience = PATIENCE;
    #[cfg(test)]
    let patience = tests::patience(patience);
    if let Some(answer) = self
      .answer
      .as_ref()
      .and_then(|answer| answer.recv_timeout(patience).ok())
    {
      self.answer = None;
      self.take(answer);
    }
  }

  /// Says whether something changed.
  fn take(&mut self, answer: Answer) -> bool {
    let state = match answer {
      Ok(theme) => State::Shown(theme),
      Err(_) if matches!(self.state, State::Shown(_)) && !self.is_doubtful => {
        self.is_doubtful = true;
        return false;
      }
      Err(error) => State::Failed(error),
    };
    self.is_doubtful = false;
    if self.state == state {
      return false;
    }
    if let State::Failed(error) = &state {
      log::warn!("Mako shows its own colors, since the theme {:?} {error}", self.name);
    }
    self.state = state;
    true
  }
}

/// The theme for the dark mode and the one for the light mode.
pub struct FollowedThemes {
  dark: Followed,
  files: Themes,
  light: Followed,
}

impl FollowedThemes {
  pub fn new(files: Themes, settings: &Settings, is_dark: bool) -> Self {
    let mut themes = Self {
      dark: Followed::new(settings.theme(true)),
      files,
      light: Followed::new(settings.theme(false)),
    };
    let files = themes.files.clone();
    themes.of_mut(is_dark).start(&files);
    themes
  }

  /// Takes what the last looks found and looks again. It waits for nothing, and says whether a theme changed.
  pub fn follow(&mut self) -> bool {
    let is_changed = self.dark.follow(&self.files);
    self.light.follow(&self.files) || is_changed
  }

  pub fn issue(&self, dark: bool) -> Option<Option<ThemeError>> {
    let followed = if dark { &self.dark } else { &self.light };
    match followed.state {
      State::Failed(error) => Some(Some(error)),
      State::Waiting => Some(None),
      _ => None,
    }
  }

  /// The colors for this mode. While a theme cannot be shown, they are Mako's own for the mode.
  pub fn palette(&self, is_dark: bool) -> Palette {
    let followed = if is_dark { &self.dark } else { &self.light };
    match &followed.state {
      State::Failed(_) | State::Waiting => Palette::own(is_dark),
      State::Own(own) => Palette::own(*own == OwnTheme::Dark),
      State::Shown(theme) => Palette::from_theme(theme, is_dark),
    }
  }

  pub fn preview(&mut self, dark: bool, name: &str, theme: Theme) {
    let followed = self.of_mut(dark);
    if followed.name == name {
      // A look that is under way can hold the file from before.
      followed.answer = None;
      followed.take(Ok(theme));
    }
  }

  /// Follows the themes that the settings name now. An answer about another one counts no more.
  pub fn take_settings(&mut self, settings: &Settings) {
    let files = self.files.clone();
    for is_dark in [true, false] {
      let name = settings.theme(is_dark);
      let followed = self.of_mut(is_dark);
      if followed.name != name {
        *followed = Followed::new(name);
        followed.look(&files);
      }
    }
  }

  const fn of_mut(&mut self, is_dark: bool) -> &mut Followed {
    if is_dark { &mut self.dark } else { &mut self.light }
  }
}

#[derive(Debug, Eq, PartialEq)]
enum State {
  /// The file cannot be used.
  Failed(ThemeError),
  /// It is one of Mako's own, which has no file.
  Own(OwnTheme),
  Shown(Theme),
  /// Nobody read the file yet.
  Waiting,
}

#[cfg(test)]
pub mod tests {
  use std::sync::{
    Condvar, Mutex,
    atomic::{AtomicUsize, Ordering},
  };

  use super::*;

  /// Whether each look at a file goes on for good, as on a share that hangs. Each test has a process of its own.
  static IS_HELD: Mutex<bool> = Mutex::new(false);
  /// Tells the looks that nobody holds them any more.
  static LET_GO: Condvar = Condvar::new();
  /// How often the window waited for a look.
  static WAITS: AtomicUsize = AtomicUsize::new(0);

  pub fn hold(is_held: bool) {
    *IS_HELD.lock().unwrap() = is_held;
    LET_GO.notify_all();
  }

  /// How long the window of a test waits. A look that nobody holds has its answer in time on a busy computer too.
  pub(super) fn patience(patience: Duration) -> Duration {
    WAITS.fetch_add(1, Ordering::SeqCst);
    if *IS_HELD.lock().unwrap() {
      patience
    } else {
      Duration::from_secs(60)
    }
  }

  pub fn waits() -> usize {
    WAITS.load(Ordering::SeqCst)
  }

  pub(super) fn wait_while_held() {
    drop(LET_GO.wait_while(IS_HELD.lock().unwrap(), |is_held| *is_held).unwrap());
  }

  mod followed {
    use super::*;

    mod take {
      use pretty_assertions::assert_eq;

      use super::*;

      fn theme(color: &str) -> Theme {
        Theme::parse(format!("theme[main_bg]=\"{color}\"").as_bytes()).unwrap()
      }

      #[test]
      fn it_gives_up_a_theme_only_after_two_looks_that_failed() {
        let mut followed = Followed::new("nord");
        let broken = || Err(ThemeError::NoColor);
        assert!(followed.take(Ok(theme("#101010"))));
        assert!(!followed.take(broken()));
        assert!(!followed.take(Ok(theme("#101010"))));
        assert!(!followed.take(broken()));
        assert_eq!(followed.state, State::Shown(theme("#101010")));
        assert!(followed.take(broken()));
        assert_eq!(followed.state, State::Failed(ThemeError::NoColor));
        // It says each reason once.
        assert!(!followed.take(broken()));
        assert!(followed.take(Err(ThemeError::Gone)));
        assert!(followed.take(Ok(theme("#202020"))));
      }

      #[test]
      fn it_says_at_once_why_a_theme_never_showed() {
        assert!(Followed::new("nord").take(Err(ThemeError::Gone)));
      }
    }
  }

  mod followed_themes {
    use super::*;

    mod preview {
      use pretty_assertions::assert_eq;

      use super::*;

      /// Waits for the look that is under way in each mode, and takes what it found.
      fn finish_looks(themes: &mut FollowedThemes) {
        for is_dark in [true, false] {
          let followed = themes.of_mut(is_dark);
          let answer = followed.answer.take().unwrap();
          // The limit only ends a test that hangs.
          followed.take(answer.recv_timeout(Duration::from_secs(120)).unwrap());
        }
      }

      /// Both modes with one theme, and an answer from before under way for each.
      fn followed() -> (tempfile::TempDir, FollowedThemes) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.toml");
        std::fs::write(&path, "theme_dark = 'nord'\ntheme_light = 'nord'\n").unwrap();
        std::fs::create_dir(folder.path().join("themes")).unwrap();
        std::fs::write(folder.path().join("themes/nord.theme"), source("#101010")).unwrap();
        let file = mako_config::File::new(Some(path)).unwrap();
        let mut themes = FollowedThemes::new(file.themes(), &file.load().unwrap(), true);
        for is_dark in [true, false] {
          let (sender, answer) = channel();
          sender.send(Ok(theme("#101010"))).unwrap();
          themes.of_mut(is_dark).answer = Some(answer);
        }
        (folder, themes)
      }

      fn source(color: &str) -> String {
        format!("theme[main_bg]=\"{color}\"")
      }

      fn theme(color: &str) -> Theme {
        Theme::parse(source(color).as_bytes()).unwrap()
      }

      #[test]
      fn it_drops_an_answer_from_before_and_follows_the_file_again() {
        let (folder, mut themes) = followed();
        let path = folder.path().join("themes/nord.theme");
        std::fs::write(&path, source("#202020")).unwrap();
        for is_dark in [true, false] {
          themes.preview(is_dark, "nord", theme("#202020"));
        }
        assert!(!themes.follow());
        for is_dark in [true, false] {
          assert_eq!(themes.of_mut(is_dark).state, State::Shown(theme("#202020")));
        }
        finish_looks(&mut themes);
        std::fs::write(&path, source("#303030")).unwrap();
        themes.follow();
        finish_looks(&mut themes);
        for is_dark in [true, false] {
          assert_eq!(themes.of_mut(is_dark).state, State::Shown(theme("#303030")));
        }
      }

      #[test]
      fn it_leaves_the_look_at_another_theme_alone() {
        let (_folder, mut themes) = followed();
        themes.preview(true, "coal", theme("#202020"));
        assert!(themes.dark.answer.is_some());
      }
    }
  }
}
