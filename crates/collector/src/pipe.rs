//! A named pipe between a test and a shell, so that neither has to look again and again whether the other is done.

use std::{
  fs::File,
  io::{BufRead, BufReader, Read, Write},
  path::PathBuf,
  process::Command,
  sync::mpsc,
  time::Duration,
};

/// Ends a test that hangs. No result may depend on it.
pub const LONG: Duration = Duration::from_secs(120);

/// A program that reads it waits until this is gone. One that writes a line to it ends a `wait`.
pub struct Pipe {
  /// Both ends, so that it never looks closed to a program while the test has it.
  file: File,
  path: PathBuf,
  _folder: tempfile::TempDir,
}

impl Pipe {
  pub fn new() -> Self {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("pipe");
    assert!(Command::new("mkfifo").arg(&path).status().unwrap().success());
    Self {
      file: File::options().read(true).write(true).open(&path).unwrap(),
      path,
      _folder: folder,
    }
  }

  /// Lets one program go on that reads a line.
  pub fn go_on(&self) {
    (&self.file).write_all(b"\n").unwrap();
  }

  /// Its path in quotes, for a shell.
  pub fn path(&self) -> String {
    format!("'{}'", self.path.display())
  }

  /// Waits until a program has written a line.
  pub fn wait(&self) {
    let (sender, line) = mpsc::channel();
    let file = self.file.try_clone().unwrap();
    std::thread::spawn(move || sender.send(BufReader::new(file).read_line(&mut String::new())));
    line.recv_timeout(LONG).unwrap().unwrap();
  }

  /// Waits until every program that has it open for writing is gone.
  pub fn wait_for_end(self) {
    let (sender, end) = mpsc::channel();
    let mut reader = File::open(&self.path).unwrap();
    drop(self.file);
    std::thread::spawn(move || sender.send(reader.read_to_end(&mut Vec::new())));
    end.recv_timeout(LONG).unwrap().unwrap();
  }
}
