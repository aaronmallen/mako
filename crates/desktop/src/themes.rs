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
    let started = std::thread::Builder::new().name("theme".into()).spawn(move || {
      #[cfg(test)]
      tests::wait_while_held();
      // Nobody listens once the settings name another theme.
      let _ = sender.send(files.read(&name));
    });
    match started {
      Ok(_) => self.answer = Some(answer),
      Err(error) => log::warn!("cannot look at the file of a theme: {error}"),
    }
  }

  fn start(&mut self, files: &Themes) {
    self.look(files);
    if let Some(answer) = self
      .answer
      .as_ref()
      .and_then(|answer| answer.recv_timeout(PATIENCE).ok())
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
  use std::sync::atomic::{AtomicBool, Ordering};

  use super::*;

  /// Whether each look at a file goes on for good, as on a share that hangs. Each test has a process of its own.
  static IS_HELD: AtomicBool = AtomicBool::new(false);

  pub fn hold(is_held: bool) {
    IS_HELD.store(is_held, Ordering::SeqCst);
  }

  pub(super) fn wait_while_held() {
    while IS_HELD.load(Ordering::SeqCst) {
      std::thread::sleep(Duration::from_millis(5));
    }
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
}
