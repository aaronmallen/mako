use std::fmt;

use zeroize::Zeroizing;

/// A key, a password or an address that can hold one. It overwrites its memory when it goes, and no log can print it.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
  /// Takes the text over, so no second copy stays behind when it is already a `String`.
  pub fn new(text: impl Into<String>) -> Self {
    Self(Zeroizing::new(text.into()))
  }

  /// The text itself, for the place that sends it.
  pub fn expose(&self) -> &str {
    &self.0
  }
}

impl fmt::Debug for Secret {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str("Secret(not shown)")
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod secret {
    use super::*;

    mod fmt {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_prints_no_part_of_the_text() {
        let secret = Secret::new("0000-marked");
        assert_eq!(format!("{secret:?} {:#?}", Some(&secret)).contains("0000"), false);
        assert_eq!(secret.expose(), "0000-marked");
      }
    }
  }
}
