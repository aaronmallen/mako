//! `notes.md`, which only people write. Mako changes it when they press "Save" and at no other time.

use std::path::Path;

use jiff::Timestamp;

use crate::{
  Problem,
  file::{self, Lock, TRIES},
};

/// A file above this size is no notes.
const LARGEST: u64 = 1024 * 1024;
/// What some programs put at the start of a text on Windows.
const MARK: &str = "\u{feff}";
pub const NAME: &str = "notes.md";
/// What new notes start with.
pub const STARTER: &str =
  "# What this host is for\n\n\n# Where its config lives\n\n\n# Backups\n\n\n# How to rebuild it\n";

/// The notes of a host at the moment when Mako read them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Notes {
  /// The whole file, or nothing when there is none.
  file: Option<String>,
}

impl Notes {
  /// Whether nobody wrote anything yet but the headings that Mako starts with.
  pub fn is_empty(&self) -> bool {
    let text = self.text();
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let headings: Vec<&str> = STARTER.lines().filter(|line| !line.is_empty()).collect();
    lines.all(|line| headings.contains(&line))
  }

  /// Whether there is a file.
  pub const fn is_there(&self) -> bool {
    self.file.is_some()
  }

  /// The text to show and to edit, with the same end for every line.
  pub fn text(&self) -> String {
    let text = self.file.as_deref().unwrap_or_default();
    text.trim_start_matches(MARK).replace("\r\n", "\n")
  }

  /// The file with this text in it. Every line that stays keeps its end. When the edit adds or removes lines, that holds
  /// for the lines before its first change and after its last one. The rest end as the first line of the file does.
  fn with(&self, text: &str) -> String {
    let old = self.file.as_deref().unwrap_or_default();
    let start = if old.starts_with(MARK) { MARK } else { "" };
    let old: Vec<&str> = old.trim_start_matches(MARK).split_inclusive('\n').collect();
    let new: Vec<&str> = text.split_inclusive('\n').collect();
    let is_same = |(old, new): &(&&str, &&str)| old.replace("\r\n", "\n") == **new;
    let before = old.iter().zip(&new).take_while(is_same).count();
    let rest = old.len().min(new.len()) - before;
    let after = old
      .iter()
      .rev()
      .zip(new.iter().rev())
      .take(rest)
      .take_while(is_same)
      .count();
    let is_windows = old.first().is_some_and(|line| line.ends_with("\r\n"));
    let mut file = start.to_owned();
    file.extend(old[..before].iter().copied());
    for (at, line) in new.iter().enumerate().take(new.len() - after).skip(before) {
      if old.len() == new.len() && is_same(&(&old[at], line)) {
        file.push_str(old[at]);
        continue;
      }
      match line
        .strip_suffix('\n')
        .filter(|line| is_windows && !line.ends_with('\r'))
      {
        Some(line) => file.extend([line, "\r\n"]),
        None => file.push_str(line),
      }
    }
    file.extend(old[old.len() - after..].iter().copied());
    file
  }
}

/// How a save of notes went.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Saved {
  /// Somebody else changed the file since Mako read it, so nothing was written. This is what it holds now.
  Changed(Notes),
  Done(Notes),
}

/// Reads the notes in the folder of a host.
pub fn read(folder: &Path) -> Result<Notes, Problem> {
  if std::fs::metadata(folder.join(NAME)).is_ok_and(|data| data.len() > LARGEST) {
    return Err(Problem::TooLarge(NAME.into()));
  }
  Ok(Notes {
    file: file::read(folder, NAME)?,
  })
}

/// Writes the notes, unless the file changed since `before`. Notes that somebody deleted are written again. It refuses a
/// text that `read` would refuse.
pub(crate) fn save(lock: &Lock, before: &Notes, text: &str) -> Result<Saved, Problem> {
  let notes = Notes {
    file: Some(before.with(text)),
  };
  let file = notes.file.as_deref().unwrap_or_default();
  if file.len() as u64 > LARGEST {
    return Err(Problem::TooLarge(NAME.into()));
  }
  for _ in 0..TRIES {
    let now = read(lock.folder())?;
    if now.is_there() && now != *before {
      return Ok(Saved::Changed(now));
    }
    if now == notes || lock.write(NAME, now.file.as_deref(), file)? {
      return Ok(Saved::Done(notes));
    }
  }
  Err(Problem::Busy(NAME.into()))
}

/// Keeps a text that the user did not choose in a file beside this one, with the same rights, and returns the name of
/// that file.
pub(crate) fn set_aside(lock: &Lock, source: &str, text: &str, at: i64) -> Result<String, Problem> {
  let stem = source.trim_end_matches(".md");
  let time = Timestamp::from_millisecond(at).unwrap_or_default();
  let first = format!("{stem} (not kept, {})", time.strftime("%-d %b %H-%M"));
  let names = (2..).map(|number| format!("{first} ({number}).md"));
  let names = std::iter::once(format!("{first}.md")).chain(names);
  let mut free = names.filter(|name| !lock.folder().join(name).exists());
  loop {
    let name = free.next().unwrap_or_default();
    if lock.write_like(source, &name, None, text)? {
      return Ok(name);
    }
  }
}

#[cfg(test)]
mod tests {
  use std::fs;

  use super::*;
  use crate::file::tests::{save_meanwhile, take};

  fn folder(text: &str) -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join(NAME), text).unwrap();
    folder
  }

  fn now(folder: &tempfile::TempDir) -> String {
    fs::read_to_string(folder.path().join(NAME)).unwrap()
  }

  mod notes {
    use super::*;

    mod is_empty {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_counts_the_headings_alone_as_no_notes() {
        for (text, is_empty) in [
          ("", true),
          (STARTER, true),
          ("\u{feff}# Backups\r\n", true),
          ("# Backups\n\nNone.\n", false),
        ] {
          let folder = folder(text);
          assert_eq!(
            super::super::read(folder.path()).unwrap().is_empty(),
            is_empty,
            "{text:?}"
          );
        }
        assert!(Notes::default().is_empty() && !Notes::default().is_there());
      }
    }
  }

  mod read {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_refuses_what_is_no_text_or_far_too_large() {
      let folder = folder("");
      fs::write(folder.path().join(NAME), [0xff, 0xfe, 0]).unwrap();
      let broken = Err(Problem::Broken(NAME.into()));
      assert_eq!(super::super::read(folder.path()), broken);
      assert!(super::super::save(&take(folder.path()).unwrap(), &Notes::default(), "Mine").is_err());
      let file = fs::File::create(folder.path().join(NAME)).unwrap();
      file.set_len(LARGEST + 1).unwrap();
      let too_large = Err(Problem::TooLarge(NAME.into()));
      assert_eq!(super::super::read(folder.path()), too_large);
      assert_eq!(fs::metadata(folder.path().join(NAME)).unwrap().len(), LARGEST + 1);
    }
  }

  mod save {
    use pretty_assertions::assert_eq;

    use super::*;

    fn save(folder: &tempfile::TempDir, before: &Notes, text: &str) -> Saved {
      super::super::save(&take(folder.path()).unwrap(), before, text).unwrap()
    }

    #[test]
    fn it_gives_both_texts_when_the_file_changed() {
      let folder = folder("One\n");
      let before = read(folder.path()).unwrap();
      fs::write(folder.path().join(NAME), "Two\n").unwrap();
      let Saved::Changed(theirs) = save(&folder, &before, "Mine\n") else {
        panic!("it was saved");
      };
      assert_eq!((theirs.text().as_str(), now(&folder).as_str()), ("Two\n", "Two\n"));
      let aside = set_aside(&take(folder.path()).unwrap(), NAME, &theirs.text(), 1_798_411_380_000).unwrap();
      assert_eq!(aside, "notes (not kept, 27 Dec 22-43).md");
      assert!(matches!(save(&folder, &theirs, "Mine\n"), Saved::Done(_)));
      assert_eq!(now(&folder), "Mine\n");
      assert_eq!(fs::read_to_string(folder.path().join(aside)).unwrap(), "Two\n");
      let second = set_aside(&take(folder.path()).unwrap(), NAME, "Three", 1_798_411_380_000).unwrap();
      assert_eq!(second, "notes (not kept, 27 Dec 22-43) (2).md");
    }

    #[test]
    fn it_gives_both_texts_when_the_file_changed_at_the_last_moment() {
      let folder = folder("One\n");
      let before = read(folder.path()).unwrap();
      save_meanwhile(&folder.path().join(NAME), "Two\n");
      let Saved::Changed(theirs) = save(&folder, &before, "Mine\n") else {
        panic!("it was saved");
      };
      assert_eq!((theirs.text().as_str(), now(&folder).as_str()), ("Two\n", "Two\n"));
    }

    #[test]
    fn it_keeps_the_lines_as_the_person_wrote_them() {
      for (old, text, new) in [
        ("a\r\nb\r\nc", "a\nx\nb\nc", "a\r\nx\r\nb\r\nc"),
        ("a\nb\r\nc\n", "a\nb\nc\nd", "a\nb\r\nc\nd"),
        ("\u{feff}a\r\n", "a\n", "\u{feff}a\r\n"),
        ("a\n\n\tb  \n", "a\n\n\tb  \n", "a\n\n\tb  \n"),
        ("a\r\na\na\r\n", "a\na\n", "a\r\na\n"),
        ("a\r\nb\nc\r\n", "x\nb\ny\n", "x\r\nb\ny\r\n"),
        ("a\r\nb\nc\r\n", "x\nb\nc\ny\n", "x\r\nb\r\nc\r\ny\r\n"),
        ("a", "", ""),
        ("", "a", "a"),
      ] {
        let folder = folder(old);
        let before = read(folder.path()).unwrap();
        let after = Saved::Done(read(self::folder(new).path()).unwrap());
        assert_eq!(save(&folder, &before, text), after);
        assert_eq!(now(&folder), new, "{old:?}, {text:?}");
      }
    }

    #[cfg(unix)]
    #[test]
    fn it_leaves_the_file_when_it_cannot_write() {
      use std::os::unix::fs::PermissionsExt;

      let folder = folder("One\n");
      let before = read(folder.path()).unwrap();
      let path = folder.path().join(NAME);
      fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
      let result = super::super::save(&take(folder.path()).unwrap(), &before, "Mine\n");
      assert_eq!(result, Err(Problem::ReadOnly));
      assert_eq!(now(&folder), "One\n");
    }

    #[test]
    fn it_refuses_what_it_could_not_open_again() {
      let largest = LARGEST as usize;
      for (old, fits) in [
        ("a\n", "b".repeat(largest)),
        // Each line gets one byte more on its way to the file.
        ("a\r\n", format!("{}bb", "\n".repeat(largest / 2 - 1))),
      ] {
        let folder = folder(old);
        let before = read(folder.path()).unwrap();
        let result = super::super::save(&take(folder.path()).unwrap(), &before, &format!("{fits}b"));
        assert_eq!(result, Err(Problem::TooLarge("notes.md".into())));
        assert_eq!(now(&folder), old);
        let Saved::Done(saved) = save(&folder, &before, &fits) else {
          panic!("it changed");
        };
        assert_eq!(now(&folder).len(), largest);
        assert!(read(folder.path()).unwrap() == saved && saved.text() == fits);
      }
    }

    #[test]
    fn it_writes_notes_again_that_somebody_deleted() {
      let folder = folder("One\n");
      let before = read(folder.path()).unwrap();
      fs::remove_file(folder.path().join(NAME)).unwrap();
      assert!(matches!(save(&folder, &before, "Mine\n"), Saved::Done(_)));
      assert_eq!(now(&folder), "Mine\n");
    }
  }

  #[cfg(unix)]
  mod set_aside {
    use std::os::unix::fs::PermissionsExt;

    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_the_copy_the_rights_of_the_file() {
      let folder = folder("One\n");
      let mode = |name: &str| {
        let data = fs::metadata(folder.path().join(name)).unwrap();
        data.permissions().mode() & 0o777
      };
      for rights in [0o600, 0o444, 0o664] {
        fs::set_permissions(folder.path().join(NAME), fs::Permissions::from_mode(rights)).unwrap();
        let name = super::super::set_aside(&take(folder.path()).unwrap(), NAME, "Two\n", 0).unwrap();
        assert_eq!(mode(&name), rights);
      }
    }
  }
}
