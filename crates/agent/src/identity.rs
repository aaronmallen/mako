use std::{io::Write, path::Path};

use mako_model::Token;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::Error;

#[derive(Deserialize, Serialize)]
pub struct Identity {
  pub(crate) certificate: Vec<u8>,
  pub(crate) key: Vec<u8>,
  secret: [u8; 32],
}

impl Identity {
  pub fn create(folder: &Path) -> Result<Self, Error> {
    let certified = rcgen::generate_simple_self_signed(vec!["mako-agent".into()])?;
    let mut secret = [0; 32];
    SystemRandom::new().fill(&mut secret).map_err(|_| Error::Random)?;
    let identity = Self {
      certificate: certified.cert.der().to_vec(),
      key: certified.signing_key.serialize_der(),
      secret,
    };
    std::fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(&serde_json::to_vec(&identity)?)?;
    file.as_file().sync_all()?;
    file.persist(folder.join("identity.json"))?;
    Ok(identity)
  }

  pub fn load(folder: &Path) -> Result<(Self, bool), Error> {
    match std::fs::read(folder.join("identity.json")) {
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((Self::create(folder)?, true)),
      contents => Ok((serde_json::from_slice(&contents?)?, false)),
    }
  }

  pub fn token(&self) -> Token {
    Token::new(self.secret, &self.certificate)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod identity {
    use super::*;

    mod load {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_one_token_between_runs_and_hides_it_from_other_users() {
        let folder = tempfile::tempdir().unwrap();
        let (first, is_new) = Identity::load(&folder.path().join("state")).unwrap();
        assert!(is_new);
        let (second, is_new) = Identity::load(&folder.path().join("state")).unwrap();
        assert!(!is_new);
        assert_eq!(first.token().to_string(), second.token().to_string());
        #[cfg(unix)]
        {
          use std::os::unix::fs::PermissionsExt;
          let file = folder.path().join("state/identity.json");
          assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
        }
      }
    }
  }
}
