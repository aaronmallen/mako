use std::{
  io::{ErrorKind, Write},
  path::Path,
};

use mako_files::rights;
use mako_model::Token;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::Error;

pub const FILE: &str = "identity.json";

/// What tells this agent from others. The agent lets anyone in who can reach it, but Mako 26.12.1 checks the
/// certificate and asks for the secret, so both stay the same for as long as the file does.
#[derive(Deserialize, Serialize)]
pub struct Identity {
  pub(crate) certificate: Vec<u8>,
  pub(crate) key: Vec<u8>,
  secret: [u8; 32],
}

impl Identity {
  /// Makes an identity, or gives the one that another program made in the same moment.
  pub fn create(folder: &Path) -> Result<Self, Error> {
    let certified = rcgen::generate_simple_self_signed(vec!["mako-agent".into()])?;
    let mut secret = [0; 32];
    SystemRandom::new().fill(&mut secret).map_err(|_| Error::Random)?;
    let identity = Self {
      certificate: certified.cert.der().to_vec(),
      key: certified.signing_key.serialize_der(),
      secret,
    };
    rights::create_folder(folder)?;
    let mut file = tempfile::Builder::new().make_in(folder, rights::create_file)?;
    file.write_all(&serde_json::to_vec(&identity)?)?;
    mako_files::sync(file.as_file())?;
    let (new, path) = (file.into_temp_path(), folder.join(FILE));
    // The library moves no file to a long path on Windows.
    match std::fs::hard_link(&new, &path) {
      Ok(()) => Ok(identity),
      Err(error) if error.kind() == ErrorKind::AlreadyExists => Self::read(folder),
      Err(_) => {
        // Not every file system lets a file have two names.
        std::fs::rename(new, path)?;
        Ok(identity)
      }
    }
  }

  /// The identity in this folder, which is a new one at the first start.
  pub fn load(folder: &Path) -> Result<Self, Error> {
    match Self::read(folder) {
      Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => Self::create(folder),
      identity => identity,
    }
  }

  fn read(folder: &Path) -> Result<Self, Error> {
    Ok(serde_json::from_slice(&std::fs::read(folder.join(FILE))?)?)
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
      fn it_gives_programs_that_start_at_once_the_same_identity() {
        let folder = tempfile::tempdir().unwrap();
        let start = std::sync::Barrier::new(8);
        let tokens = std::thread::scope(|scope| {
          let load = || {
            start.wait();
            Identity::load(&folder.path().join("state"))
              .unwrap()
              .token()
              .to_string()
          };
          let threads: Vec<_> = (0..8).map(|_| scope.spawn(load)).collect();
          threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<std::collections::HashSet<_>>()
        });
        assert_eq!(tokens.len(), 1);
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

      #[test]
      fn it_leaves_a_damaged_file_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(FILE);
        let saved = &include_bytes!("../tests-data/identity-26.12.1.json")[..100];
        std::fs::write(&file, saved).unwrap();
        assert!(matches!(Identity::load(folder.path()), Err(Error::Damaged(_))));
        assert_eq!(std::fs::read(&file).unwrap(), saved);
      }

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
    }
  }
}
