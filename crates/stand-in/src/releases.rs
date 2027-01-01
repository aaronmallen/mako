use std::{
  env::consts::{ARCH, EXE_SUFFIX, OS},
  io::Write,
  net::{TcpListener, TcpStream},
  sync::{Arc, Condvar, Mutex},
  time::Duration,
};

use base64::{Engine, prelude::BASE64_STANDARD};
use flate2::{Compression, write::GzEncoder};
use minisign::{KeyAlgorithm, KeyPair};

use crate::{
  Received,
  acceptor::{Acceptor, Limits, wait_for_ever},
  wait,
};

/// How long a wait for a client goes on. It only ends a test that hangs.
const PATIENCE: Duration = Duration::from_secs(60);

/// What goes wrong with a release.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Fault {
  /// The server ends the connection in the middle of the file.
  BrokenDownload,
  /// The release has no file for this system.
  MissingSystem,
  /// The server does not say how long the file is.
  NoLength,
  #[default]
  None,
  /// The server takes the connection and says nothing.
  Silence,
  /// The server sends half of the file and then nothing more.
  Stall,
  /// The signature belongs to another file.
  WrongSignature,
}

/// Offers one release at a time, signed with a key of its own.
pub struct Releases {
  _acceptor: Acceptor,
  address: String,
  key: KeyPair,
  state: Arc<(Mutex<State>, Condvar)>,
}

impl Releases {
  /// Starts a server that has no release yet, so a check fails.
  pub fn start() -> Self {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::<(Mutex<State>, Condvar)>::default();
    let shared = state.clone();
    let acceptor = Acceptor::start(listener, Limits::default(), move |stream| {
      // A client that leaves early is part of some tests.
      answer(stream, &shared).ok();
    });
    Self {
      _acceptor: acceptor,
      address,
      key: KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap(),
      state,
    }
  }

  /// Takes the release away, so that each check fails until another is on offer.
  pub fn break_down(&self) {
    self.state.0.lock().unwrap().manifest.clear();
  }

  /// How often a client asked which release is the newest.
  pub fn checks(&self) -> usize {
    self.state.0.lock().unwrap().count(false)
  }

  /// How often a client asked for the file of a release.
  pub fn downloads(&self) -> usize {
    self.state.0.lock().unwrap().count(true)
  }

  /// Makes downloads of the release that is on offer wait, also when another takes its place.
  pub fn hold(&self) {
    let mut state = self.state.0.lock().unwrap();
    state.held = Some(state.version.clone());
  }

  /// The key that checks a release, as a build of Mako holds it.
  pub fn key(&self) -> String {
    BASE64_STANDARD.encode(self.key.pk.to_box().unwrap().into_string())
  }

  /// Lets the downloads that wait go on.
  pub fn let_go(&self) {
    self.state.0.lock().unwrap().held = None;
    self.state.1.notify_all();
  }

  pub fn manifest(&self) -> String {
    format!("{}/latest.json", self.address)
  }

  /// Offers this program as the newest version of the agent.
  pub fn offer(&self, version: &str, program: &[u8], fault: Fault) {
    self.publish(version, "", &format!("agent-{OS}-{ARCH}"), pack(program), fault);
  }

  /// Offers this file as the newest version of Mako itself.
  pub fn offer_app(&self, version: &str, notes: &str, file: &[u8], fault: Fault) {
    self.publish(version, notes, &format!("{OS}-{ARCH}"), file.to_vec(), fault);
  }

  /// The paths that clients asked for.
  pub fn requests(&self) -> Vec<String> {
    self.state.0.lock().unwrap().requests.clone()
  }

  /// Gives a wait until clients asked so many times in all which release is the newest. It blocks its thread, so an async
  /// test hands it to `spawn_blocking`.
  pub fn until_checks(&self, count: usize) -> impl FnOnce() + Send + use<> {
    self.until(false, count)
  }

  /// The same for the file of a release. A download that is on hold counts too.
  pub fn until_downloads(&self, count: usize) -> impl FnOnce() + Send + use<> {
    self.until(true, count)
  }

  fn publish(&self, version: &str, notes: &str, system: &str, archive: Vec<u8>, fault: Fault) {
    let format = if system.starts_with("agent") { "app" } else { "appimage" };
    let signed: &[u8] = if fault == Fault::WrongSignature {
      b"another file"
    } else {
      &archive
    };
    let signature = minisign::sign(None, &self.key.sk, signed, None, None).unwrap();
    let system = if fault == Fault::MissingSystem {
      "another-system"
    } else {
      system
    };
    let manifest = serde_json::json!({
      "version": version,
      "notes": notes,
      "platforms": {system: {
        "format": format,
        "signature": BASE64_STANDARD.encode(signature.into_string()),
        "url": format!("{}/file", self.address),
      }},
    });
    let mut state = self.state.0.lock().unwrap();
    state.archive = archive;
    state.fault = fault;
    state.manifest = manifest.to_string();
    state.version = version.to_owned();
  }

  fn until(&self, is_file: bool, count: usize) -> impl FnOnce() + Send + use<> {
    let shared = self.state.clone();
    move || {
      let (state, changed) = &*shared;
      let is_short = |state: &mut State| state.count(is_file) < count;
      let (mut state, waited) = changed
        .wait_timeout_while(state.lock().unwrap(), PATIENCE, is_short)
        .unwrap();
      if waited.timed_out() {
        // A client that waits for its download would keep the test from its end.
        state.held = None;
        changed.notify_all();
        let (checks, downloads) = (state.count(false), state.count(true));
        drop(state);
        panic!("{checks} checks and {downloads} downloads came");
      }
    }
  }
}

impl Drop for Releases {
  /// Lets the downloads that wait go on, or their threads would never end.
  fn drop(&mut self) {
    self.let_go();
  }
}

#[derive(Default)]
struct State {
  archive: Vec<u8>,
  fault: Fault,
  /// The version whose downloads wait before their first byte.
  held: Option<String>,
  manifest: String,
  requests: Vec<String>,
  version: String,
}

impl State {
  /// How many requests were for the file of a release, or for the newest release.
  fn count(&self, is_file: bool) -> usize {
    let requests = self.requests.iter();
    requests.filter(|path| path.starts_with("/file") == is_file).count()
  }
}

fn answer(mut stream: TcpStream, (state, changed): &(Mutex<State>, Condvar)) -> std::io::Result<()> {
  let path = Received::read(&stream)?.path;
  wait_for_ever(&stream)?;
  let is_file = path.starts_with("/file");
  let mut state = state.lock().unwrap();
  state.requests.push(path);
  changed.notify_all();
  // Taken now, so that a held download gets the release that was there when it asked.
  let (fault, version) = (state.fault, state.version.clone());
  let body = if is_file {
    state.archive.clone()
  } else {
    state.manifest.clone().into_bytes()
  };
  if is_file {
    let held = Some(version);
    state = changed.wait_while(state, |state| state.held == held).unwrap();
  }
  drop(state);
  if fault == Fault::Silence {
    return wait(stream);
  }
  let length = body.len();
  write!(stream, "HTTP/1.1 200 OK\r\nconnection: close\r\n")?;
  if fault != Fault::NoLength || !is_file {
    write!(stream, "content-length: {length}\r\n")?;
  }
  write!(stream, "\r\n")?;
  match fault {
    Fault::BrokenDownload if is_file => stream.write_all(&body[..length / 2]),
    Fault::Stall if is_file => {
      stream.write_all(&body[..length / 2])?;
      wait(stream)
    }
    _ => stream.write_all(&body),
  }
}

fn pack(program: &[u8]) -> Vec<u8> {
  let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
  let mut header = tar::Header::new_gnu();
  header.set_mode(0o755);
  header.set_size(program.len() as u64);
  archive
    .append_data(&mut header, format!("mako-agent/mako-agent{EXE_SUFFIX}"), program)
    .unwrap();
  archive.into_inner().unwrap().finish().unwrap()
}

#[cfg(test)]
mod tests {
  use super::*;

  mod releases {
    use super::*;

    mod drop {
      use std::io::Read;

      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_lets_a_held_download_go() {
        let releases = Releases::start();
        releases.offer_app("99.9.9", "", b"the whole file", Fault::None);
        releases.hold();
        let address = releases.address.trim_start_matches("http://");
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(b"GET /file HTTP/1.1\r\n\r\n").unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        releases.until_downloads(1)();
        std::mem::drop(releases);
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        assert_eq!(body, "the whole file");
      }
    }

    mod until_checks {
      use std::sync::mpsc::{TryRecvError, channel};

      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_waits_for_checks_alone() {
        let releases = Releases::start();
        releases.offer_app("99.9.9", "", b"file", Fault::None);
        let ask = |path: &str| {
          let address = releases.address.trim_start_matches("http://");
          let mut stream = TcpStream::connect(address).unwrap();
          write!(stream, "GET {path} HTTP/1.1\r\n\r\n").unwrap();
          wait(stream).unwrap();
        };
        let (until, (tell, told)) = (releases.until_checks(2), channel());
        let waiting = std::thread::spawn(move || {
          until();
          tell.send(()).unwrap();
        });
        ask("/latest.json");
        ask("/file");
        ask("/file");
        assert_eq!(told.try_recv(), Err(TryRecvError::Empty));
        ask("/latest.json");
        waiting.join().unwrap();
        assert_eq!((releases.checks(), releases.downloads()), (2, 2));
      }
    }
  }
}
