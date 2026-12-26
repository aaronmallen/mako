use std::{
  io::Error as IoError,
  path::{Path, PathBuf},
  process::{Command, ExitCode},
  sync::Mutex,
  time::Duration,
};

use mako_updater::{Progress, Updater};

use crate::Error;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// Puts the newest version in the place of this program. It returns that version and where it is, or nothing when this
/// one is the newest.
pub async fn install(updater: Updater) -> Result<Option<(String, PathBuf)>, Error> {
  tokio::task::spawn_blocking(move || {
    let Some(release) = updater.check()? else {
      return Ok(None);
    };
    let Some(path) = updater.path() else {
      return Ok(None);
    };
    release.download(&Progress::default())?.replace(path)?;
    Ok(Some((release.version().to_owned(), path.to_owned())))
  })
  .await?
}

/// Starts the new version with the arguments this one got.
pub fn start(program: &Path) -> Result<ExitCode, IoError> {
  let mut command = Command::new(program);
  command.args(std::env::args_os().skip(1));
  run(&mut command)
}

/// Looks for an update once a day, or an hour after a failed try, and returns the program to start once it has installed
/// one. It keeps the reason of a failed try until the next one works.
pub async fn watch(updater: Option<Updater>, failure: &Mutex<Option<String>>) -> PathBuf {
  let Some(updater) = updater else {
    return std::future::pending().await;
  };
  loop {
    let result = install(updater.clone()).await;
    *failure.lock().unwrap() = result.as_ref().err().map(ToString::to_string);
    let wait = match result {
      Ok(Some((version, path))) => {
        eprintln!("mako-agent: updated to {version}, starting it");
        return path;
      }
      Ok(None) => DAY,
      Err(error) => {
        eprintln!("mako-agent: cannot update: {error}");
        HOUR
      }
    };
    tokio::time::sleep(wait).await;
  }
}

/// Becomes the new program, so that whatever started this one sees no change.
#[cfg(unix)]
fn run(command: &mut Command) -> Result<ExitCode, IoError> {
  use std::os::unix::process::CommandExt;

  Err(command.exec())
}

/// Windows cannot turn one program into another, so this one stays until the new one ends.
#[cfg(not(unix))]
fn run(command: &mut Command) -> Result<ExitCode, IoError> {
  let status = command.status()?;
  Ok(if status.success() {
    ExitCode::SUCCESS
  } else {
    ExitCode::FAILURE
  })
}

#[cfg(all(test, unix))]
mod tests {
  use super::*;

  mod install {
    use std::{
      io::{BufRead, BufReader, Write},
      net::TcpListener,
      os::unix::fs::PermissionsExt,
    };

    use pretty_assertions::assert_eq;

    use super::*;

    // Made for these tests with `cargo packager signer`, and used for nothing else.
    const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDU3MTlCNjYyNkRBQ0Y0NkEKUldScTlLeHRZcllaVjFLNEFXRDdrOWp6VnF1c1FVbmdyelZiN2poYjBpTjJtSnBJNk5sM3djZlcK";

    /// Offers this archive as version 99.9.9 on this computer, to an agent in a file at `program`.
    fn offer(archive: &'static [u8], signature: &str, program: &Path) -> Updater {
      let listener = TcpListener::bind("127.0.0.1:0").unwrap();
      let address = format!("http://{}", listener.local_addr().unwrap());
      let target = format!("agent-{}-{}", std::env::consts::OS, std::env::consts::ARCH);
      let manifest = serde_json::json!({
        "version": "99.9.9",
        "platforms": {target: {"format": "app", "signature": signature, "url": format!("{address}/file")}},
      })
      .to_string();
      std::thread::spawn(move || {
        for stream in listener.incoming() {
          let mut stream = stream.unwrap();
          let lines = BufReader::new(stream.try_clone().unwrap()).lines();
          let request: Vec<String> = lines.map(Result::unwrap).take_while(|line| !line.is_empty()).collect();
          let body = if request[0].contains("/file") {
            archive
          } else {
            manifest.as_bytes()
          };
          let head = format!(
            "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
            body.len()
          );
          stream.write_all(&[head.as_bytes(), body].concat()).unwrap();
        }
      });
      std::fs::write(program, "the old version").unwrap();
      std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
      Updater::custom(format!("{address}/latest.json"), KEY, program).for_agent()
    }

    #[tokio::test]
    async fn it_keeps_the_old_version_when_the_new_one_does_not_start() {
      let folder = tempfile::tempdir().unwrap();
      let program = folder.path().join("mako-agent");
      let updater = offer(
        include_bytes!("../tests-data/bad.tar.gz"),
        include_str!("../tests-data/bad.tar.gz.sig"),
        &program,
      );
      let error = install(updater).await.unwrap_err().to_string();
      assert_eq!(error, "the new version does not start here (no such library)");
      assert_eq!(std::fs::read_to_string(&program).unwrap(), "the old version");
      assert_eq!(folder.path().read_dir().unwrap().count(), 1);
    }

    #[tokio::test]
    async fn it_puts_the_new_version_in_place() {
      let folder = tempfile::tempdir().unwrap();
      let program = folder.path().join("mako-agent");
      let updater = offer(
        include_bytes!("../tests-data/good.tar.gz"),
        include_str!("../tests-data/good.tar.gz.sig"),
        &program,
      );
      let (version, path) = install(updater).await.unwrap().unwrap();
      assert_eq!((version.as_str(), &path), ("99.9.9", &program));
      let output = Command::new(&program).arg("--version").output().unwrap();
      assert_eq!(output.stdout, b"mako-agent 99.9.9\n");
    }

    #[tokio::test]
    async fn it_refuses_a_wrong_signature() {
      let folder = tempfile::tempdir().unwrap();
      let program = folder.path().join("mako-agent");
      let updater = offer(
        include_bytes!("../tests-data/good.tar.gz"),
        include_str!("../tests-data/bad.tar.gz.sig"),
        &program,
      );
      assert!(install(updater).await.is_err());
      assert_eq!(std::fs::read_to_string(&program).unwrap(), "the old version");
    }
  }
}
