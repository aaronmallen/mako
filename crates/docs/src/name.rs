const LONGEST: usize = 200;
/// What Windows keeps for itself, with or without an ending.
const RESERVED: [&str; 6] = ["AUX", "CON", "CONIN$", "CONOUT$", "NUL", "PRN"];

/// The name of the folder for a host, which works on every system and never leaves the docs folder.
pub fn folder_name(host: &str) -> String {
  let mut name = String::new();
  for (at, character) in host.char_indices() {
    if at + character.len_utf8() > LONGEST {
      break;
    }
    let is_special =
      matches!(character, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || character.is_control();
    let is_hidden = at == 0 && character == '.';
    name.push(if is_special || is_hidden { '-' } else { character });
  }
  let kept = name.trim_end_matches(['.', ' ']).len();
  let ending = "-".repeat(name.len() - kept);
  name.truncate(kept);
  name.push_str(&ending);
  let first = name.split('.').next().unwrap_or_default().trim_end();
  if is_reserved(first) {
    name.insert(first.len(), '-');
  }
  if name.is_empty() { "-".into() } else { name }
}

fn is_reserved(name: &str) -> bool {
  let name = name.to_uppercase();
  let is_port = ["COM", "LPT"].iter().any(|port| {
    let number = name.strip_prefix(port).unwrap_or_default();
    let mut characters = number.chars();
    matches!(characters.next(), Some('0'..='9' | '¹' | '²' | '³')) && characters.next().is_none()
  });
  is_port || RESERVED.contains(&name.as_str())
}

#[cfg(test)]
mod tests {
  use super::*;

  mod folder_name {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_gives_a_name_that_every_system_takes() {
      for (host, folder) in [
        ("media-box", "media-box"),
        ("rack/1:a", "rack-1-a"),
        ("a\\b*c?d\"e<f>g|h", "a-b-c-d-e-f-g-h"),
        ("nas.", "nas-"),
        ("nas. .", "nas---"),
        (".", "-"),
        ("..", "--"),
        ("../../etc", "-.-..-etc"),
        (".hidden", "-hidden"),
        ("CON", "CON-"),
        ("nul.txt", "nul-.txt"),
        ("con .txt", "con- .txt"),
        ("com1", "com1-"),
        ("LPT²", "LPT²-"),
        ("com10", "com10"),
        ("console", "console"),
        ("Büro 東京", "Büro 東京"),
        (" ", "-"),
      ] {
        assert_eq!(folder_name(host), folder, "{host}");
      }
    }

    #[test]
    fn it_cuts_a_long_name_between_two_letters() {
      let name = folder_name(&"é".repeat(150));
      assert_eq!(name, "é".repeat(100));
      let name = folder_name(&format!("{}. x", "a".repeat(198)));
      assert_eq!(name, format!("{}--", "a".repeat(198)));
    }
  }
}
