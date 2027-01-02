//! Makes the names that a host sends safe to show.
//!
//! A name is also a key: of an alert, of a series and of a line in the change log. So one that is fine stays as it is,
//! byte for byte, also with spaces at its ends. One that is not gets a mark made from all of it, which keeps it apart
//! from others and is the same each time. What comes out is fine, so a second pass changes nothing.

use serde::{Deserialize, Deserializer};

use crate::approval::{clean, hash, is_hidden};

/// How many characters a line of the change log may have. It can hold two images with their digests.
const LINE_LIMIT: usize = 2000;
/// How many characters a name may have. No system lets the name of a file be longer, and so that of a program.
const NAME_LIMIT: usize = 256;
/// The same for why Mako could not read a part of a host.
const REASON_LIMIT: usize = 1000;

pub fn clean_line(text: &mut String) {
  keep_apart(text, LINE_LIMIT);
}

pub fn clean_name(name: &mut String) {
  keep_apart(name, NAME_LIMIT);
}

pub fn clean_reason(reason: &mut String) {
  if !is_fine(reason, REASON_LIMIT) {
    *reason = clean(reason, REASON_LIMIT);
  }
}

/// Reads a name that a Mako from before may have saved as the host sent it.
pub fn read_name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
  let mut name = String::deserialize(deserializer)?;
  clean_name(&mut name);
  Ok(name)
}

fn is_fine(text: &str, limit: usize) -> bool {
  let is_short = text.len() <= limit || text.chars().nth(limit).is_none();
  // Persian, Sinhala and many emoji are spelled with joiners, and real names start with a mark of their direction. None
  // of these four turns the text around it.
  let is_spelling = |letter| matches!(letter, '\u{200c}'..='\u{200f}');
  is_short
    && !text
      .chars()
      .any(|letter| letter.is_control() || is_hidden(letter) && !is_spelling(letter))
}

fn keep_apart(text: &mut String, limit: usize) {
  if is_fine(text, limit) {
    return;
  }
  let hash = hash("mako name 1", &[text.as_bytes()]).to_string();
  let mark = format!("…{}", &hash[..8]);
  *text = clean(text, limit - mark.chars().count()) + &mark;
}

#[cfg(test)]
mod tests {
  use super::*;

  fn cleaned(name: &str) -> String {
    let mut name = name.to_owned();
    clean_name(&mut name);
    name
  }

  mod clean_name {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_the_same_each_time_and_changes_nothing_twice() {
      for name in ["eth0\n", "\u{202e}", &"é".repeat(5000)] {
        let once = cleaned(name);
        assert_eq!(cleaned(name), once);
        assert_eq!(cleaned(&once), once);
      }
    }

    #[test]
    fn it_keeps_names_apart_that_differ_only_in_what_it_takes_out() {
      let long = "a".repeat(5000);
      let names = [
        "eth0",
        "eth0\n",
        "\u{202e}eth0",
        "eth0\u{2066}",
        "",
        "\n",
        "\u{200b}",
        &long,
        &long[1..],
      ];
      let shown: std::collections::BTreeSet<String> = names.iter().map(|name| cleaned(name)).collect();
      assert_eq!(shown.len(), names.len(), "{shown:?}");
    }

    #[test]
    fn it_leaves_a_name_that_is_fine_as_it_is() {
      for name in [
        "",
        "/",
        " tank ",
        "My  Disk",
        "外付け\u{3000}ディスク",
        "a\u{a0}b",
        "Google Chrome Helper (Renderer)",
        "می\u{200c}خواهم",
        "👨\u{200d}👩\u{200d}👧 Photos",
        "\u{200e}WhatsApp",
        "x…0a1b2c3d",
        &"é".repeat(256),
      ] {
        assert_eq!(cleaned(name), name);
      }
    }

    #[test]
    fn it_makes_one_short_line() {
      let shown = cleaned(&format!("card\r\n\u{202e}{}", "b".repeat(5000)));
      assert!(shown.starts_with("card bbb"), "{shown}");
      assert_eq!(shown.chars().count(), 256);
      assert!(!shown.contains(['\r', '\n', '\u{202e}']));
    }
  }
}
