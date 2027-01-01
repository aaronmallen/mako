//! Reads theme files in the format of btop. A theme can come from anywhere, so nothing in it is trusted, and no error
//! quotes it.

use std::{
  collections::BTreeMap,
  fs::File,
  io::{ErrorKind, Read},
  path::Path,
};

use getset::Getters;

/// The names that btop knows, in order.
pub(crate) const BTOP_NAMES: [&str; 48] = [
  "available_end",
  "available_mid",
  "available_start",
  "cached_end",
  "cached_mid",
  "cached_start",
  "cpu_box",
  "cpu_end",
  "cpu_mid",
  "cpu_start",
  "div_line",
  "download_end",
  "download_mid",
  "download_start",
  "followed_bg",
  "followed_fg",
  "free_end",
  "free_mid",
  "free_start",
  "graph_text",
  "hi_fg",
  "inactive_fg",
  "main_bg",
  "main_fg",
  "mem_box",
  "meter_bg",
  "net_box",
  "proc_banner_bg",
  "proc_banner_fg",
  "proc_box",
  "proc_follow_bg",
  "proc_misc",
  "proc_pause_bg",
  "process_end",
  "process_mid",
  "process_start",
  "selected_bg",
  "selected_fg",
  "temp_end",
  "temp_mid",
  "temp_start",
  "title",
  "upload_end",
  "upload_mid",
  "upload_start",
  "used_end",
  "used_mid",
  "used_start",
];
/// The largest theme file that Mako reads, in bytes.
pub(crate) const LARGEST: usize = 64 * 1024;
/// What some editors put at the start of a file.
pub(crate) const MARK: &[u8] = b"\xef\xbb\xbf";
/// How many digits a number may have. btop stops at one that is too long.
const MOST_DIGITS: usize = 9;
/// The names that only Mako knows, in order. btop skips them.
pub(crate) const OWN_NAMES: [&str; 15] = [
  "mako_accent_ink",
  "mako_bad",
  "mako_gem_blue",
  "mako_gem_bone",
  "mako_gem_coral",
  "mako_gem_gold",
  "mako_gem_green",
  "mako_gem_lime",
  "mako_gem_pink",
  "mako_gem_teal",
  "mako_good",
  "mako_ground",
  "mako_on_accent",
  "mako_shadow",
  "mako_warn",
];

/// The colors that a theme file holds.
#[derive(Clone, Debug, Default, Eq, Getters, PartialEq)]
pub struct Theme {
  /// The numbers of the lines whose value is no color.
  #[getset(get = "pub")]
  bad_lines: Vec<usize>,
  colors: BTreeMap<&'static str, u32>,
}

impl Theme {
  /// Reads the text of a theme file.
  pub fn parse(source: &[u8]) -> Result<Self, ThemeError> {
    let source = source.strip_prefix(MARK).unwrap_or(source);
    let mut theme = Self::default();
    for (index, line) in source.split(|byte| *byte == b'\n').enumerate() {
      let Some((name, value)) = setting(line) else {
        continue;
      };
      theme.colors.remove(name);
      match value {
        Value::Bad => theme.bad_lines.push(index + 1),
        Value::Color(color) => {
          theme.colors.insert(name, color);
        }
        Value::Empty => {}
      }
    }
    if theme.colors.is_empty() {
      return Err(ThemeError::NoColor);
    }
    Ok(theme)
  }

  pub fn read(path: &Path) -> Result<Self, ThemeError> {
    Self::parse(&read_source(path)?)
  }

  /// The color with this name, as red, green and blue bytes.
  pub fn color(&self, name: &str) -> Option<u32> {
    self.colors.get(name).copied()
  }

  /// The colors of the graphs and meters of btop.
  pub fn gradients(&self) -> impl Iterator<Item = u32> + '_ {
    let ends = ["_end", "_mid", "_start"];
    self
      .colors
      .iter()
      .filter(move |(name, _)| ends.iter().any(|end| name.ends_with(end)))
      .map(|(_, color)| *color)
  }

  /// Whether the file gives a color that only Mako knows.
  pub fn is_for_mako(&self) -> bool {
    self.colors.keys().any(|name| OWN_NAMES.contains(name))
  }
}

/// Why Mako cannot use a theme file.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ThemeError {
  #[error("is a link to nothing")]
  DeadLink,
  #[error("is gone from the folder")]
  Gone,
  #[error("cannot be read: {0}")]
  Io(ErrorKind),
  #[error("holds no color that Mako can read")]
  NoColor,
  #[error("is not a file")]
  NotFile,
  #[error("has a name that Mako cannot use")]
  OddName,
  #[error("has a name that belongs to Mako")]
  OwnName,
  #[error("is larger than 64 KB")]
  TooLarge,
}

impl From<std::io::Error> for ThemeError {
  fn from(error: std::io::Error) -> Self {
    Self::Io(error.kind())
  }
}

#[derive(Clone, Copy)]
pub(crate) enum Value {
  Bad,
  Color(u32),
  Empty,
}

/// Opens a file to read, and waits for nothing: opening a pipe would block until someone writes to it.
pub(crate) fn open(path: &Path) -> std::io::Result<File> {
  let mut options = File::options();
  options.read(true);
  #[cfg(unix)]
  {
    use std::os::unix::fs::OpenOptionsExt;

    options.custom_flags((rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY).bits() as i32);
  }
  options.open(path)
}

pub(crate) fn read_source(path: &Path) -> Result<Vec<u8>, ThemeError> {
  // It looks twice, since opening a device can do something, and another file can take the place meanwhile.
  if !std::fs::metadata(path)?.is_file() {
    return Err(ThemeError::NotFile);
  }
  let file = open(path)?;
  if !file.metadata()?.is_file() {
    return Err(ThemeError::NotFile);
  }
  let mut source = Vec::new();
  file.take(LARGEST as u64 + 1).read_to_end(&mut source)?;
  if source.len() > LARGEST {
    return Err(ThemeError::TooLarge);
  }
  Ok(source)
}

/// The name and the value on a line, for a name that btop or Mako knows. Like btop, it skips what is around them.
pub(crate) fn setting(line: &[u8]) -> Option<(&'static str, Value)> {
  if line.starts_with(b"#") {
    return None;
  }
  let line = String::from_utf8_lossy(line);
  let (name, rest) = line.split_once('[')?.1.split_once(']')?;
  let name = BTOP_NAMES.iter().chain(&OWN_NAMES).find(|known| **known == name)?;
  let value = rest.split_once('=')?.1.trim();
  let value = match value.strip_prefix('"') {
    Some(quoted) => quoted.split_once('"').map(|(value, _)| value),
    None => Some(value),
  };
  let value = match value {
    Some("") => Value::Empty,
    Some(value) => color(value).map_or(Value::Bad, Value::Color),
    None => Value::Bad,
  };
  Some((name, value))
}

/// Where the value starts on a line that `setting` reads.
pub(crate) fn value_start(line: &[u8]) -> Option<usize> {
  b"[]=".iter().try_fold(0, |start, sign| {
    Some(start + line[start..].iter().position(|byte| byte == sign)? + 1)
  })
}

/// Reads `#RRGGBB`, `#BW` for a gray, or three numbers with spaces between them, where one over 255 counts as 255.
fn color(value: &str) -> Option<u32> {
  if let Some(digits) = value.strip_prefix('#') {
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
      return None;
    }
    let number = u32::from_str_radix(digits, 16);
    return match digits.len() {
      2 => number.ok().map(|gray| gray * 0x01_01_01),
      6 => number.ok(),
      _ => None,
    };
  }
  let mut numbers = value.split(' ').filter(|part| !part.is_empty()).map(|part| {
    let is_number = part.len() <= MOST_DIGITS && part.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| part.parse::<u32>().ok().map(|part| part.min(255)))?
  });
  let color = (0..3).try_fold(0, |color, _| Some(color << 8 | numbers.next()??))?;
  numbers.next().is_none().then_some(color)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod color {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_reads_the_three_ways_to_write_one() {
      for (value, expected) in [
        ("#1a1B26", 0x1a_1b_26),
        ("#7f", 0x7f_7f_7f),
        ("26 27 38", 0x1a_1b_26),
        ("  26   27 38 ", 0x1a_1b_26),
        ("0 256 999999999", 0x00_ff_ff),
        ("007 0 0", 0x07_00_00),
      ] {
        assert_eq!(color(value), Some(expected), "{value}");
      }
    }

    #[test]
    fn it_refuses_what_is_none() {
      let long = format!("{} 0 0", "1".repeat(40));
      for value in [
        "#",
        "#1",
        "#123",
        "#12345",
        "#1234567",
        "#+12345",
        "#12345g",
        "1a1b26",
        "red",
        "1 2",
        "1 2 3 4",
        "-1 2 3",
        "+1 2 3",
        "1 2 3a",
        "1,2,3",
        "1000000000 0 0",
        &long,
        "#ééé",
      ] {
        assert_eq!(color(value), None, "{value}");
      }
    }
  }

  mod theme {
    use super::*;

    fn color(source: &str, name: &str) -> Option<u32> {
      Theme::parse(source.as_bytes()).unwrap().color(name)
    }

    mod gradients {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_the_colors_of_the_graphs_alone() {
        let source = "theme[title]=\"#11\"\ntheme[cpu_start]=\"#22\"\ntheme[cpu_mid]=\"\"\ntheme[temp_end]=\"#33\"";
        let theme = Theme::parse(source.as_bytes()).unwrap();
        assert_eq!(theme.gradients().collect::<Vec<_>>(), [0x22_22_22, 0x33_33_33]);
      }
    }

    mod is_for_mako {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_asks_for_a_color_and_not_for_a_name_alone() {
        let is_for_mako = |line: &str| {
          let source = format!("theme[main_bg]=\"#11\"\n{line}");
          Theme::parse(source.as_bytes()).unwrap().is_for_mako()
        };
        let lines = [
          "theme[mako_ground]=\"#22\"",
          "",
          "theme[mako_ground]=\"\"",
          "theme[mako_other]=\"#22\"",
        ];
        assert_eq!(lines.map(is_for_mako), [true, false, false, false]);
      }
    }

    mod parse {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_counts_an_empty_value_as_missing() {
        for empty in ["\"\"", "", "  "] {
          let source = format!("theme[main_bg]={empty}\ntheme[cpu_mid]={empty}\ntheme[title]=\"#ff\"");
          let theme = Theme::parse(source.as_bytes()).unwrap();
          assert_eq!((theme.color("main_bg"), theme.color("cpu_mid")), (None, None));
          assert_eq!(theme.bad_lines(), &[] as &[usize]);
          assert_eq!(theme.color("title"), Some(0xff_ff_ff));
        }
      }

      #[test]
      fn it_gives_the_numbers_of_the_bad_lines() {
        let source = "# mine\ntheme[title]=\"#ff\"\ntheme[hi_fg]=\"red\"\n\ntheme[cpu_box]=\"#12\ntheme[main_fg]=1 2\n";
        let theme = Theme::parse(source.as_bytes()).unwrap();
        assert_eq!(theme.bad_lines(), &[3, 5, 6]);
        assert_eq!(theme.colors.len(), 1);
      }

      #[test]
      fn it_keeps_the_names_of_mako_and_skips_unknown_ones() {
        let source = "theme[mako_gem_blue]=\"#10\"\ntheme[mako_none]=\"#20\"\ntheme[other]=\"no color\"\n";
        let theme = Theme::parse(source.as_bytes()).unwrap();
        assert_eq!(theme.colors, BTreeMap::from([("mako_gem_blue", 0x10_10_10)]));
        assert_eq!(theme.bad_lines(), &[] as &[usize]);
      }

      /// The files are those of btop at one commit. See the page beside them.
      #[test]
      fn it_opens_each_theme_of_btop() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests-data/btop");
        let mut count = 0;
        for entry in folder.read_dir().unwrap() {
          let path = entry.unwrap().path();
          if path.extension().is_none_or(|extension| extension != "theme") {
            continue;
          }
          count += 1;
          let file = path.file_stem().unwrap().to_str().unwrap();
          let theme = Theme::read(&path).unwrap();
          assert_eq!(theme.bad_lines(), &[] as &[usize], "{file}");
          assert!(!theme.is_for_mako(), "{file}");
          let optional = |name: &str| {
            let starts = [
              "follow",
              "graph_text",
              "meter_bg",
              "proc_banner",
              "proc_follow",
              "proc_pause",
              "process_",
            ];
            starts.iter().any(|start| name.starts_with(start))
          };
          let source = std::fs::read_to_string(&path).unwrap();
          let names: Vec<_> = BTOP_NAMES.iter().filter(|name| !optional(name)).collect();
          assert_eq!(names.len(), 37);
          for name in names {
            let is_clear = *name == "main_bg" && ["adapta", "flat-remix", "matcha-dark-sea"].contains(&file);
            let is_flat =
              (name.ends_with("_mid") || name.ends_with("_end")) && source.contains(&format!("theme[{name}]=\"\""));
            assert_eq!(theme.color(name).is_none(), is_clear || is_flat, "{file}: {name}");
          }
        }
        assert_eq!(count, 49);
      }

      #[test]
      fn it_reads_values_with_and_without_quotes() {
        for value in [
          "\"#123456\"",
          "#123456",
          "  #123456  ",
          "\"18 52 86\"",
          "18 52 86",
          "\"#123456\" # mine",
        ] {
          for end in ["\n", "\r\n", ""] {
            for mark in ["", "\u{feff}"] {
              let source = format!("{mark}theme[main_bg]={value}{end}");
              assert_eq!(color(&source, "main_bg"), Some(0x12_34_56), "{source:?}");
            }
          }
        }
      }

      #[test]
      fn it_refuses_a_file_with_no_color() {
        for source in [
          "",
          "hello",
          "theme[main_bg]=\"\"",
          "theme[main_bg]=\"red\"",
          "theme[other]=\"#ff\"",
        ] {
          assert_eq!(Theme::parse(source.as_bytes()), Err(ThemeError::NoColor), "{source}");
        }
      }

      #[test]
      fn it_skips_a_line_that_starts_with_a_hash() {
        let source = "theme[title]=\"#ff\"\n#theme[title]=\"#00\"\n";
        assert_eq!(color(source, "title"), Some(0xff_ff_ff));
      }

      #[test]
      fn it_takes_the_last_of_two_with_one_name() {
        assert_eq!(
          color("theme[title]=\"#11\"\ntheme[title]=\"#22\"", "title"),
          Some(0x22_22_22)
        );
        assert_eq!(
          color("theme[title]=\"#11\"\ntheme[title]=\"\"\ntheme[hi_fg]=\"#33\"", "title"),
          None
        );
      }

      #[test]
      fn it_withstands_what_is_no_theme() {
        let many: String = (0..100_000).map(|name| format!("theme[x{name}]=\"#ff\"\n")).collect();
        let long = format!("theme[title]=\"{}\"", "1".repeat(1_000_000));
        let open = "theme[".repeat(100_000);
        let digits = format!("theme[title]={} 1 1", "9".repeat(40));
        for source in [
          many.as_bytes(),
          long.as_bytes(),
          open.as_bytes(),
          digits.as_bytes(),
          b"theme[title]=\"\xff\xfe\"",
          b"\xff\xfe[\x00]=\n[]=\n]=[\n=[title]\n[title]",
        ] {
          assert_eq!(Theme::parse(source), Err(ThemeError::NoColor));
        }
        let theme = Theme::parse(b"\xff\xfe\ntheme[title]=\"#22\"").unwrap();
        assert_eq!(theme.color("title"), Some(0x22_22_22));
      }
    }

    mod read {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_quotes_no_text_of_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.theme");
        std::fs::write(&path, "password = \"hunter2\"").unwrap();
        let error = Theme::read(&path).unwrap_err();
        assert_eq!(error.to_string(), "holds no color that Mako can read");
        let gone = Theme::read(&folder.path().join("b.theme")).unwrap_err();
        assert_eq!(gone, ThemeError::Io(ErrorKind::NotFound));
      }

      #[test]
      fn it_refuses_a_file_over_64_kb() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.theme");
        let mut source = b"theme[title]=\"#22\"\n".to_vec();
        source.resize(LARGEST, b'#');
        std::fs::write(&path, &source).unwrap();
        assert!(Theme::read(&path).is_ok());
        source.push(b'#');
        std::fs::write(&path, &source).unwrap();
        assert_eq!(Theme::read(&path), Err(ThemeError::TooLarge));
      }

      #[test]
      fn it_refuses_a_folder() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(Theme::read(folder.path()), Err(ThemeError::NotFile));
      }

      #[cfg(unix)]
      #[test]
      fn it_refuses_a_pipe_and_a_device_without_waiting() {
        let folder = tempfile::tempdir().unwrap();
        let pipe = folder.path().join("pipe.theme");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status().unwrap();
        assert!(made.success());
        assert_eq!(Theme::read(&pipe), Err(ThemeError::NotFile));
        // A pipe that takes the place of the file after the first look does not hold up the open either.
        assert!(!open(&pipe).unwrap().metadata().unwrap().is_file());
        assert_eq!(Theme::read(Path::new("/dev/zero")), Err(ThemeError::NotFile));
      }
    }
  }
}
