//! A release server on this computer, for the tests of the other crates.

use std::{
  env::consts::{ARCH, EXE_SUFFIX, OS},
  io::{BufRead, BufReader, Write},
  net::{TcpListener, TcpStream},
  sync::{Arc, Condvar, Mutex},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use flate2::{Compression, write::GzEncoder};
use minisign::{KeyAlgorithm, KeyPair};

/// What goes wrong with a release.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Fault {
  /// The server ends the connection in the middle of the file.
  BrokenDownload,
  /// The release has no file for this system.
  MissingSystem,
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
    std::thread::spawn(move || {
      for stream in listener.incoming().flatten() {
        let state = shared.clone();
        // A client that leaves early is part of some tests.
        std::thread::spawn(move || answer(stream, &state).ok());
      }
    });
    Self {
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
    self.requests().len() - self.downloads()
  }

  /// How often a client asked for the file of a release.
  pub fn downloads(&self) -> usize {
    let requests = self.requests();
    requests.iter().filter(|path| path.starts_with("/file")).count()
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

fn answer(mut stream: TcpStream, (state, changed): &(Mutex<State>, Condvar)) -> std::io::Result<()> {
  let mut lines = BufReader::new(stream.try_clone()?).lines();
  let request = lines.next().transpose()?.unwrap_or_default();
  while lines.next().transpose()?.is_some_and(|line| !line.is_empty()) {}
  let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
  let is_file = path.starts_with("/file");
  let mut state = state.lock().unwrap();
  state.requests.push(path);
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
    return wait(&stream);
  }
  let length = body.len();
  write!(
    stream,
    "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {length}\r\n\r\n"
  )?;
  match fault {
    Fault::BrokenDownload if is_file => stream.write_all(&body[..length / 2]),
    Fault::Stall if is_file => {
      stream.write_all(&body[..length / 2])?;
      wait(&stream)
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

/// Keeps the connection open until the client leaves.
fn wait(mut stream: &TcpStream) -> std::io::Result<()> {
  std::io::copy(&mut stream, &mut std::io::sink()).map(|_| ())
}
