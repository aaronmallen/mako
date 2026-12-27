use std::{io::Write, path::Path};

use mako_model::Token;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::Error;

/// What tells this agent from others. The agent lets anyone in who can reach it, but Mako 26.12.1 checks the
/// certificate and asks for the secret, so both stay the same for as long as the file does.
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

  pub fn load(folder: &Path) -> Result<Self, Error> {
    match std::fs::read(folder.join("identity.json")) {
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::create(folder),
      contents => Ok(serde_json::from_slice(&contents?)?),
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
      fn it_reads_a_file_from_the_first_release() {
        let folder = tempfile::tempdir().unwrap();
        let saved = include_bytes!("../tests-data/identity-26.12.1.json");
        std::fs::write(folder.path().join("identity.json"), saved).unwrap();
        let token = Identity::load(folder.path()).unwrap().token().to_string();
        assert_eq!(
          token,
          "mako1-IBNEQugWJzP-8RQRiVGxWL4VNS4kXXUsTdowHr19J0fhNFYvE9UmGazF0cq8MO3cBVSIiNcaV9ryiiJoMHekdw"
        );
      }

      #[test]
      fn it_keeps_one_token_between_runs_and_hides_it_from_other_users() {
        let folder = tempfile::tempdir().unwrap();
        let first = Identity::load(&folder.path().join("state")).unwrap();
        let second = Identity::load(&folder.path().join("state")).unwrap();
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
