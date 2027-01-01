//! Writes the text of theme files, for Mako and for btop.

use std::collections::BTreeMap;

use crate::{
  ThemeError,
  theme::{BTOP_NAMES, LARGEST, MARK, OWN_NAMES, Value, setting, value_start},
};

/// What the names of btop take in a new file, for those that Mako does not use itself. btop fills each gap with a dark
/// color of its own.
const FILLED: [(&str, &str); 28] = [
  ("available_start", "mako_gem_gold"),
  ("cached_start", "mako_gem_blue"),
  ("cpu_end", "mako_bad"),
  ("cpu_mid", "mako_warn"),
  ("cpu_start", "mako_good"),
  ("download_start", "mako_gem_teal"),
  ("followed_bg", "selected_bg"),
  ("followed_fg", "title"),
  ("free_start", "mako_good"),
  ("graph_text", "inactive_fg"),
  ("mem_box", "cpu_box"),
  ("meter_bg", "div_line"),
  ("net_box", "cpu_box"),
  ("proc_banner_bg", "mako_warn"),
  ("proc_banner_fg", "mako_on_accent"),
  ("proc_box", "cpu_box"),
  ("proc_follow_bg", "hi_fg"),
  ("proc_misc", "mako_good"),
  ("proc_pause_bg", "mako_bad"),
  ("process_end", "mako_bad"),
  ("process_mid", "mako_warn"),
  ("process_start", "mako_good"),
  ("selected_fg", "title"),
  ("temp_end", "mako_bad"),
  ("temp_mid", "mako_warn"),
  ("temp_start", "mako_good"),
  ("upload_start", "mako_gem_pink"),
  ("used_start", "mako_bad"),
];
/// What hides a line. After an empty line, btop looks for the next `[` even in a comment, so a `#` alone would not do. It
/// skips the rest of a line once it finds a name there that it does not know.
const HIDDEN: &[u8] = b"#[off] ";
const TITLE: &str = "# A theme for Mako that btop opens too. btop skips the names that start with mako_.\n";

/// The text of a new file with these colors, by name. It has every name of btop.
pub fn new_theme(colors: &BTreeMap<&'static str, u32>) -> String {
  let filled = BTreeMap::from(FILLED);
  let lines = BTOP_NAMES.iter().chain(&OWN_NAMES).map(|name| {
    let from = filled.get(name).unwrap_or(name);
    let value = colors.get(from).copied().map(written).unwrap_or_default();
    format!("theme[{name}]=\"{value}\"\n")
  });
  std::iter::once(TITLE.to_owned()).chain(lines).collect()
}

/// Puts these colors in the text of a file and keeps the rest. A name changes in its last place, and one that is missing
/// comes at the end. What btop would stumble over is mended: a line whose value is no color is hidden, and a value
/// without quotes gets them.
pub fn recolor(source: &[u8], colors: &BTreeMap<&'static str, u32>) -> Result<Vec<u8>, ThemeError> {
  let text = source.strip_prefix(MARK).unwrap_or(source);
  let mut new = source[..source.len() - text.len()].to_vec();
  let lines: Vec<_> = text.split_inclusive(|byte| *byte == b'\n').collect();
  let end: &[u8] = if lines.first().is_some_and(|line| line.ends_with(b"\r\n")) {
    b"\r\n"
  } else {
    b"\n"
  };
  let settings: Vec<_> = lines.iter().map(|line| setting(line)).collect();
  let last: BTreeMap<_, _> = settings
    .iter()
    .enumerate()
    .filter_map(|(index, setting)| Some((setting.as_ref()?.0, index)))
    .collect();
  for (index, (line, setting)) in lines.iter().zip(&settings).enumerate() {
    let Some((name, value)) = setting else {
      new.extend_from_slice(line);
      continue;
    };
    let color = colors.get(name).filter(|_| last[name] == index).copied();
    if matches!(value, Value::Bad) {
      new.extend_from_slice(HIDDEN);
      new.extend_from_slice(line);
      if let Some(color) = color {
        add(&mut new, name, color, end);
      }
    } else {
      new.extend(with_value(line, color));
    }
  }
  for name in BTOP_NAMES
    .iter()
    .chain(&OWN_NAMES)
    .filter(|name| !last.contains_key(*name))
  {
    if let Some(color) = colors.get(name) {
      add(&mut new, name, *color, end);
    }
  }
  if new.len() > LARGEST {
    return Err(ThemeError::TooLarge);
  }
  Ok(new)
}

/// Adds a line of its own.
fn add(text: &mut Vec<u8>, name: &str, color: u32, end: &[u8]) {
  if text.last().is_some_and(|byte| *byte != b'\n') {
    text.extend_from_slice(end);
  }
  text.extend(format!("theme[{name}]=\"{}\"", written(color)).bytes());
  text.extend_from_slice(end);
}

/// The line with this color, or with the value that it has, in quotes. What follows a value in quotes stays.
fn with_value(line: &[u8], color: Option<u32>) -> Vec<u8> {
  let (start, value) = line.split_at(value_start(line).unwrap_or(line.len()));
  let mut parts = value.splitn(3, |byte| *byte == b'"');
  // `setting` skips every kind of space here, also those that are not ASCII.
  let text = String::from_utf8_lossy(value);
  let is_quoted = text.trim_start().starts_with('"');
  let (old, rest) = match (parts.next(), parts.next(), parts.next()) {
    (_, Some(old), Some(rest)) if is_quoted => (old, rest),
    _ => {
      let ending = value
        .iter()
        .rev()
        .take_while(|byte| matches!(byte, b'\r' | b'\n'))
        .count();
      (text.trim().as_bytes(), &value[value.len() - ending..])
    }
  };
  let value = color.map_or_else(|| old.to_vec(), |color| written(color).into_bytes());
  [start, b"\"", &value, b"\"", rest].concat()
}

fn written(color: u32) -> String {
  format!("#{color:06x}")
}

#[cfg(test)]
pub mod tests {
  use super::*;
  use crate::Theme;

  /// The names that Mako uses, each with a color of its own.
  pub fn colors() -> BTreeMap<&'static str, u32> {
    let shared = [
      "cpu_box",
      "div_line",
      "hi_fg",
      "inactive_fg",
      "main_bg",
      "main_fg",
      "selected_bg",
      "title",
    ];
    shared
      .into_iter()
      .chain(OWN_NAMES)
      .zip((1..).map(|step| step * 0x01_02_03))
      .collect()
  }

  /// Reads a file as `loadFile` and `generateColors` of btop do, at the commit that the page beside its themes names.
  /// It gives the names with a value, and each thing that btop would log as an error or stop at.
  fn read_as_btop(text: &[u8]) -> (BTreeMap<String, String>, Vec<String>) {
    struct Stream<'a> {
      is_at_end: bool,
      text: &'a [u8],
    }

    impl<'a> Stream<'a> {
      fn until(&mut self, stop: u8) -> &'a [u8] {
        let found = self.text.iter().position(|byte| *byte == stop);
        self.is_at_end |= found.is_none();
        let (taken, rest) = self.text.split_at(found.unwrap_or(self.text.len()));
        self.text = rest.get(1..).unwrap_or_default();
        taken
      }
    }

    let mut stream = Stream {
      is_at_end: false,
      text,
    };
    let mut values = BTreeMap::new();
    loop {
      if stream.text.first() == Some(&b'#') {
        stream.until(b'\n');
        continue;
      }
      stream.until(b'[');
      if stream.is_at_end {
        break;
      }
      let name = String::from_utf8_lossy(stream.until(b']')).into_owned();
      if !BTOP_NAMES.contains(&name.as_str()) {
        stream.until(b'\n');
        continue;
      }
      stream.until(b'=');
      stream.text = stream.text.trim_ascii_start();
      if stream.text.is_empty() {
        break;
      }
      let value = if stream.text[0] == b'"' {
        stream.until(b'"');
        let value = stream.until(b'"');
        stream.until(b'\n');
        value
      } else {
        stream.until(b'\n')
      };
      values.insert(name, String::from_utf8_lossy(value).into_owned());
    }
    let is_good = |value: &str| match value.strip_prefix('#') {
      Some(digits) => matches!(digits.len(), 2 | 6) && digits.bytes().all(|byte| byte.is_ascii_hexdigit()),
      None => {
        let parts: Vec<_> = value.split(' ').filter(|part| !part.is_empty()).collect();
        parts.len() == 3 && parts.iter().all(|part| part.parse::<i32>().is_ok())
      }
    };
    let bad = values.iter().filter(|(_, value)| !value.is_empty() && !is_good(value));
    let bad = bad.map(|(name, value)| format!("{name}: {value}")).collect();
    (values, bad)
  }

  fn recolored(source: &str) -> String {
    String::from_utf8(recolor(source.as_bytes(), &colors()).unwrap()).unwrap()
  }

  mod new_theme {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_leaves_no_gap_for_btop() {
      let text = new_theme(&colors());
      let (values, bad) = read_as_btop(text.as_bytes());
      assert_eq!(bad, [""; 0]);
      assert_eq!(values.len(), BTOP_NAMES.len());
      let empty: Vec<_> = values
        .iter()
        .filter(|(_, value)| value.is_empty())
        .map(|(name, _)| name)
        .collect();
      let ends = ["available", "cached", "download", "free", "upload", "used"];
      let expected: Vec<_> = ends
        .iter()
        .flat_map(|name| [format!("{name}_end"), format!("{name}_mid")])
        .collect();
      assert_eq!(empty, expected.iter().collect::<Vec<_>>());
    }

    #[test]
    fn it_reads_back_the_same() {
      let theme = Theme::parse(new_theme(&colors()).as_bytes()).unwrap();
      for (name, color) in colors() {
        assert_eq!(theme.color(name), Some(color), "{name}");
      }
      assert_eq!(theme.color("upload_start"), theme.color("mako_gem_pink"));
    }
  }

  mod recolor {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_changes_a_name_in_its_last_place() {
      let new = recolored("theme[title]=\"#11\"\ntheme[title]=\"#22\" # mine\n");
      assert!(new.starts_with("theme[title]=\"#11\"\ntheme[title]=\"#08101"), "{new}");
      assert!(new.contains("\" # mine\n"));
      assert_eq!(new.matches("theme[title]").count(), 2);
    }

    #[test]
    fn it_gives_btop_no_error_in_any_of_its_themes() {
      let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests-data/btop");
      let mut count = 0;
      for entry in folder.read_dir().unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "theme") {
          continue;
        }
        count += 1;
        let source = std::fs::read(&path).unwrap();
        let new = recolor(&source, &colors()).unwrap();
        let ((old_values, _), (values, bad)) = (read_as_btop(&source), read_as_btop(&new));
        assert_eq!(bad, [""; 0], "{path:?}");
        for (name, value) in old_values {
          let expected = colors().get(name.as_str()).copied().map_or(value, written);
          assert_eq!(values[&name], expected, "{path:?}: {name}");
        }
        assert_eq!(recolor(&new, &colors()).unwrap(), new, "{path:?}");
      }
      assert_eq!(count, 49);
    }

    #[test]
    fn it_hides_what_btop_stumbles_over() {
      let digits = format!("theme[temp_start]=\"{} 1 1\"", "9".repeat(40));
      let lines = [digits.as_str(), "theme[cpu_mid]=\"#12", "theme[hi_fg]=\"red\""];
      // btop does not see a hash after an empty line.
      for between in ["", "\n", "words\n"] {
        for end in ["\n", "\r\n"] {
          let source: String = lines.iter().map(|line| format!("{between}{line}{end}")).collect();
          let source = format!("theme[cpu_end]=\"#33\"{end}{source}theme[used_end]=\"#44\"{end}");
          assert!(!read_as_btop(source.as_bytes()).1.is_empty());
          let new = recolored(&source);
          let (values, bad) = read_as_btop(new.as_bytes());
          assert_eq!(bad, [""; 0], "{new}");
          assert_eq!(
            (values["cpu_end"].as_str(), values["used_end"].as_str()),
            ("#33", "#44")
          );
          assert!(!values.contains_key("temp_start") && !values.contains_key("cpu_mid"));
          assert_eq!(values["hi_fg"], written(colors()["hi_fg"]));
          for line in lines {
            assert!(new.contains(&format!("\n{between}#[off] {line}{end}")), "{new}");
          }
          assert_eq!(Theme::parse(new.as_bytes()).unwrap().bad_lines(), &[] as &[usize]);
        }
      }
    }

    #[test]
    fn it_keeps_a_color_after_a_space_that_is_not_ascii() {
      let source = "theme[cpu_mid]=\u{a0}\"#12\" # \u{a0}\"why\"\r\ntheme[cpu_end]=\u{a0}#33\u{a0}\r\n";
      let new = recolored(source);
      let expected = "theme[cpu_mid]=\"#12\" # \u{a0}\"why\"\r\ntheme[cpu_end]=\"#33\"\r\n";
      assert!(new.starts_with(expected), "{new:?}");
      let theme = Theme::parse(new.as_bytes()).unwrap();
      assert_eq!(
        (theme.color("cpu_mid"), theme.color("cpu_end")),
        (Some(0x12_12_12), Some(0x33_33_33))
      );
    }

    #[test]
    fn it_keeps_what_mako_does_not_set() {
      let source = "\u{feff}# mine\r\n\r\ntheme[other]=\"no color\"\r\nwords\r\ntheme[used_mid]=\"1 2 3\" # why\r\ntheme[main_bg]=\"#11\"";
      let new = recolored(source);
      let kept = source.strip_suffix("\"#11\"").unwrap();
      let added = new.strip_prefix(kept).unwrap();
      assert!(added.starts_with("\"#050a0f\"\r\ntheme["), "{added}");
      assert_eq!(new.matches('\n').count(), new.matches("\r\n").count());
      assert_eq!(new.lines().count(), 6 + 22);
      let theme = Theme::parse(new.as_bytes()).unwrap();
      assert!(
        colors()
          .into_iter()
          .all(|(name, color)| theme.color(name) == Some(color))
      );
    }

    #[test]
    fn it_puts_quotes_around_a_value_that_has_none() {
      let new = recolored("theme[cpu_mid]=\r\ntheme[cpu_end]= #33 \r\ntheme[main_bg]=#11\r\n");
      let expected = "theme[cpu_mid]=\"\"\r\ntheme[cpu_end]=\"#33\"\r\ntheme[main_bg]=\"#050a0f\"\r\n";
      assert!(new.starts_with(expected), "{new:?}");
      let (values, bad) = read_as_btop(new.as_bytes());
      assert_eq!(
        (values["cpu_mid"].as_str(), values["cpu_end"].as_str(), bad.len()),
        ("", "#33", 0)
      );
    }

    #[test]
    fn it_refuses_a_result_over_64_kb() {
      let mut source = b"# ".to_vec();
      source.resize(LARGEST - 100, b'x');
      assert_eq!(recolor(&source, &colors()), Err(ThemeError::TooLarge));
      source.truncate(LARGEST / 2);
      assert!(recolor(&source, &colors()).is_ok());
    }
  }
}
