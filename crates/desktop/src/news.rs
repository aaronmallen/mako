//! What changed in the version that runs, from the changelog that the program carries.

use crate::markdown::Document;

/// From more changes than this on, only the first ones show at once.
const MANY: usize = 14;
/// How many show then.
const SHOWN: usize = 8;

/// The changes of one version.
pub struct News {
  /// How many there are.
  pub changes: usize,
  /// The day of the version, as the changelog has it.
  pub date: String,
  /// The first changes, when there are too many to show at once.
  pub start: Option<Document>,
  pub version: String,
  pub whole: Document,
}

impl News {
  /// Finds this version in a changelog. A version with no words under its heading counts as missing.
  pub fn read(changelog: &str, version: &str) -> Option<Self> {
    let heading = format!("## [{version}]");
    let mut lines = changelog.lines();
    let date = lines.find_map(|line| line.strip_prefix(&heading))?;
    let part: Vec<_> = lines.take_while(|line| !line.starts_with("## ")).collect();
    let whole = Document::parse(&part.join("\n"));
    let changes = whole.items();
    whole.has_words().then(|| Self {
      changes,
      date: date.trim_start_matches([' ', '-']).trim_end().to_owned(),
      start: (changes > MANY).then(|| whole.first_items(SHOWN)),
      version: version.to_owned(),
      whole,
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod news {
    use super::*;

    mod read {
      use pretty_assertions::assert_eq;

      use super::*;

      const MADE: &str = "# Changelog\n\n## [Unreleased]\n\n- Not out yet.\n\n## [26.1.10] - 2026-01-31\n\n### \
                          Added\n\n- Ten.\n\n## [26.1.4] - 2026-01-20\n\n## [26.1.3] - 2026-01-12\n\n### Fixed\n\n## \
                          [26.1.2] - 2026-01-11\n\n### Fixed\n\n- Two\n  lines.\n- More.\n\n## [26.1.1] - \
                          2026-01-10\n\n- Initial release\n\n[26.1.1]: https://a.example\n";

      #[test]
      fn it_finds_each_version_of_the_changelog() {
        let changelog = include_str!("../../../CHANGELOG.md");
        let headings = changelog.lines().filter_map(|line| line.strip_prefix("## "));
        let versions: Vec<_> = headings.filter(|heading| !heading.contains("Unreleased")).collect();
        assert!(!versions.is_empty());
        for heading in versions {
          let version = heading.trim_start_matches('[').split(']').next().unwrap();
          let news = News::read(changelog, version);
          let news = news.unwrap_or_else(|| panic!("{heading} has no words"));
          assert!(news.changes > 0, "{heading}");
          assert_eq!(heading, format!("[{version}] - {}", news.date));
        }
      }

      #[test]
      fn it_finds_no_version_that_is_missing_or_empty() {
        for version in ["26.1", "26.1.", "26.1.5", "26.1.4", "26.1.3", ""] {
          assert!(News::read(MADE, version).is_none(), "{version}");
        }
        let links = "## [26.1.1] - 2026-01-10\n\n[26.1.1]: https://a.example\n\n[CalVer]: https://b.example\n";
        assert!(News::read(links, "26.1.1").is_none());
      }

      #[test]
      fn it_keeps_the_changes_of_one_version() {
        let part = |version| {
          let news = News::read(MADE, version).unwrap();
          (news.whole, news.changes, news.date)
        };
        let made = |text: &str, changes, date: &str| (Document::parse(text), changes, date.to_owned());
        assert_eq!(part("26.1.10"), made("### Added\n\n- Ten.\n", 1, "2026-01-31"));
        assert_eq!(
          part("26.1.2"),
          made("### Fixed\n\n- Two lines.\n- More.\n", 2, "2026-01-11")
        );
        assert_eq!(part("26.1.1"), made("- Initial release\n", 1, "2026-01-10"));
      }

      #[test]
      fn it_shows_the_first_changes_of_many() {
        let made = |added: usize, fixed: usize| {
          let changes = |count| "- One.\n".repeat(count);
          format!("### Added\n\n{}\n### Fixed\n\n{}", changes(added), changes(fixed))
        };
        let read = |text: String| News::read(&format!("## [1.2.3] - today\n\n{text}"), "1.2.3").unwrap();
        assert!(read(made(7, 7)).start.is_none());
        assert_eq!(read(made(6, 9)).start, Some(Document::parse(&made(6, 2))));
        // No heading stands at the end with nothing under it.
        let eight = Document::parse(&format!("### Added\n\n{}", "- One.\n".repeat(8)));
        assert_eq!(read(made(8, 9)).start, Some(eight));
      }
    }
  }
}
