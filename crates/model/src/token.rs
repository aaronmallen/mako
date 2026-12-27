use std::{fmt, str::FromStr};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use getset::Getters;

/// What Mako 26.12.1 and an agent of that version share. Later ones need none, and use one only to talk to the other.
#[derive(Clone, Getters)]
#[getset(get = "pub")]
pub struct Token {
  certificate: String,
  secret: String,
}

impl Token {
  pub fn new(secret: [u8; 32], certificate: &[u8]) -> Self {
    Self {
      certificate: fingerprint(certificate),
      secret: hex(&secret),
    }
  }
}

impl fmt::Display for Token {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    let bytes: Vec<u8> = [&self.secret, &self.certificate]
      .into_iter()
      .flat_map(|hex| unhex(hex))
      .collect();
    write!(formatter, "mako1-{}", URL_SAFE_NO_PAD.encode(bytes))
  }
}

impl FromStr for Token {
  type Err = TokenError;

  fn from_str(source: &str) -> Result<Self, Self::Err> {
    let bytes = source
      .trim()
      .strip_prefix("mako1-")
      .and_then(|encoded| URL_SAFE_NO_PAD.decode(encoded).ok())
      .filter(|bytes| bytes.len() == 64)
      .ok_or(TokenError)?;
    let (secret, certificate) = bytes.split_at(32);
    Ok(Self {
      certificate: hex(certificate),
      secret: hex(secret),
    })
  }
}

#[derive(Debug, thiserror::Error)]
#[error("this is not a Mako agent token")]
pub struct TokenError;

pub fn fingerprint(certificate: &[u8]) -> String {
  hex(ring::digest::digest(&ring::digest::SHA256, certificate).as_ref())
}

fn hex(bytes: &[u8]) -> String {
  bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(source: &str) -> Vec<u8> {
  source
    .as_bytes()
    .chunks(2)
    .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  mod token {
    use super::*;

    mod from_str {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_back_the_secret_and_the_certificate_it_printed() {
        let token = Token::new([7; 32], b"certificate");
        let parsed: Token = format!("  {token}\n").parse().unwrap();
        assert_eq!(parsed.secret(), token.secret());
        assert_eq!(parsed.certificate(), &fingerprint(b"certificate"));
      }

      #[test]
      fn it_refuses_a_cut_off_or_foreign_token() {
        let token = Token::new([7; 32], b"certificate").to_string();
        for source in ["", "1-abcdef", &token[..token.len() - 4]] {
          assert!(source.parse::<Token>().is_err(), "{source}");
        }
      }
    }
  }
}
