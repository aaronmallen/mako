use std::{
  collections::VecDeque,
  fs::File,
  io::{BufWriter, ErrorKind, Write},
  path::{Path, PathBuf},
};

use mako_model::{Averager, Reading};

use crate::Error;

/// How many steps to wait before another try when the file cannot be written: one hour.
const RETRY: usize = 360;

/// The last readings of this host, in memory and in a file with one reading a line. A new line goes at the end of the
/// file. The lines that are too old go when the file is a seventh longer than it has to be.
pub struct RingBuffer {
  averager: Averager,
  capacity: usize,
  file: Option<File>,
  /// Whether `readings` holds those of the file. Until then nothing may take the place of the file.
  is_read: bool,
  path: PathBuf,
  readings: VecDeque<Reading>,
  /// How many more lines the file takes before it is written anew.
  room: usize,
}

impl RingBuffer {
  /// Takes back what the file holds. Without a file that works, the readings are only kept in memory.
  pub fn open(path: PathBuf, capacity: usize) -> Self {
    let mut buffer = Self {
      averager: Averager::default(),
      capacity,
      file: None,
      is_read: false,
      path,
      readings: VecDeque::new(),
      room: 0,
    };
    // A power cut can leave half a line at the end, which the next one must not follow.
    buffer.rewrite();
    buffer
  }

  pub fn push(&mut self, reading: Reading) {
    let Some(step) = self.averager.push(reading) else {
      return;
    };
    self.readings.push_back(step);
    if self.readings.len() > self.capacity {
      self.readings.pop_front();
    }
    if self.room == 0 {
      self.rewrite();
      return;
    }
    self.room -= 1;
    if let Some(file) = &mut self.file
      && let Err(error) = line(&step).and_then(|line| Ok(file.write_all(&line)?))
    {
      self.give_up(&error);
    }
  }

  pub fn since(&self, at: Option<i64>) -> Vec<Reading> {
    self
      .readings
      .iter()
      .filter(|reading| at.is_none_or(|at| reading.at() > at))
      .copied()
      .collect()
  }

  fn give_up(&mut self, error: &Error) {
    eprintln!("mako-agent: cannot read or save the history, and will try again in an hour: {error}");
    self.file = None;
    self.room = RETRY;
  }

  fn rewrite(&mut self) {
    // Windows does not replace a file that is open.
    self.file = None;
    match self.take_back().and_then(|()| write(&self.path, &self.readings)) {
      Ok(file) => {
        self.file = Some(file);
        self.room = self.capacity / 7;
      }
      Err(error) => self.give_up(&error),
    }
  }

  /// Puts the readings of the file before those in memory, unless that is done.
  fn take_back(&mut self) -> Result<(), Error> {
    if self.is_read {
      return Ok(());
    }
    let mut readings = read(&self.path, self.capacity)?;
    readings.append(&mut self.readings);
    readings.drain(..readings.len().saturating_sub(self.capacity));
    self.readings = readings;
    self.is_read = true;
    Ok(())
  }
}

fn line(reading: &Reading) -> Result<Vec<u8>, Error> {
  let mut line = serde_json::to_vec(reading)?;
  line.push(b'\n');
  Ok(line)
}

/// Reads the newest lines, and passes over the damaged ones.
fn read(path: &Path, capacity: usize) -> Result<VecDeque<Reading>, Error> {
  let contents = match std::fs::read(path) {
    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(VecDeque::new()),
    contents => contents?,
  };
  let mut readings: VecDeque<Reading> = contents
    .rsplit(|byte| *byte == b'\n')
    .filter_map(|line| serde_json::from_slice(line).ok())
    .take(capacity)
    .collect();
  readings.make_contiguous().reverse();
  Ok(readings)
}

/// Puts a new file in the place of the old one, and leaves it open for more lines.
fn write(path: &Path, readings: &VecDeque<Reading>) -> Result<File, Error> {
  let folder = path.parent().unwrap_or(Path::new("."));
  let mut file = BufWriter::new(tempfile::NamedTempFile::new_in(folder)?);
  for reading in readings {
    file.write_all(&line(reading)?)?;
  }
  let file = file.into_inner().map_err(std::io::IntoInnerError::into_error)?;
  mako_files::sync(file.as_file())?;
  file.persist(path)?;
  Ok(File::options().append(true).open(path)?)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod ring_buffer {
    use super::*;

    /// Adds this many seconds of readings, of which each ten become one step once the next ten start.
    fn fill(buffer: &mut RingBuffer, seconds: std::ops::Range<i64>) {
      for second in seconds {
        buffer.push(Reading::default().with_at(second * 1000).with_cpu(Some(second as f64)));
      }
    }

    fn lines(path: &Path) -> usize {
      std::fs::read_to_string(path).unwrap().lines().count()
    }

    mod open {
      use pretty_assertions::assert_eq;

      use super::*;

      #[cfg(unix)]
      #[test]
      fn it_leaves_a_file_that_it_cannot_read_until_it_can() {
        use std::os::unix::fs::PermissionsExt;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("history.jsonl");
        let allow = |mode| std::fs::set_permissions(&path, PermissionsExt::from_mode(mode)).unwrap();
        let mut buffer = RingBuffer::open(path.clone(), 1000);
        fill(&mut buffer, 0..40);
        let old = buffer.since(None);
        drop(buffer);
        let bytes = std::fs::read(&path).unwrap();
        allow(0o200);
        if std::fs::read(&path).is_ok() {
          // Root may read anything.
          return;
        }
        let mut buffer = RingBuffer::open(path.clone(), 1000);
        fill(&mut buffer, 40..80);
        assert_eq!(buffer.since(None).len(), 3);
        allow(0o600);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        fill(&mut buffer, 80..60 + RETRY as i64 * 10);
        let all = buffer.since(None);
        assert_eq!(all[..3], old);
        assert!(all.len() > RETRY);
        drop(buffer);
        assert_eq!(RingBuffer::open(path.clone(), 1000).since(None), all);
      }

      #[test]
      fn it_takes_back_the_readings_after_a_stop_without_warning() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("history.jsonl");
        let mut buffer = RingBuffer::open(path.clone(), 100);
        fill(&mut buffer, 0..40);
        let before = buffer.since(None);
        assert_eq!(before.len(), 3);
        let mut file = File::options().append(true).open(&path).unwrap();
        file.write_all(b"{\"at\":30000,\"cp").unwrap();
        // The system closes the files of a program that stops.
        drop((buffer, file));
        let mut next = RingBuffer::open(path.clone(), 100);
        assert_eq!(next.since(None), before);
        fill(&mut next, 40..60);
        let after = next.since(None);
        drop(next);
        assert_eq!(RingBuffer::open(path, 100).since(None), after);
      }

      #[test]
      fn it_works_from_memory_when_it_cannot_write() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("missing/history.jsonl");
        let mut buffer = RingBuffer::open(path.clone(), 1000);
        fill(&mut buffer, 0..40);
        assert_eq!(buffer.since(None).len(), 3);
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        fill(&mut buffer, 40..60 + RETRY as i64 * 10);
        let all = buffer.since(None);
        assert!(all.len() > RETRY);
        drop(buffer);
        assert_eq!(RingBuffer::open(path, 1000).since(None), all);
      }
    }

    mod push {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_latency_out_of_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("history.jsonl");
        let mut buffer = RingBuffer::open(path.clone(), 14);
        buffer.push(Reading::default().with_latency(Some(12.0)));
        buffer.push(Reading::default().with_at(10_000));
        assert_eq!(lines(&path), 1);
        assert!(!std::fs::read_to_string(path).unwrap().contains("latency"));
      }

      #[test]
      fn it_keeps_the_file_from_growing_without_end() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("history.jsonl");
        let mut buffer = RingBuffer::open(path.clone(), 14);
        for ten in 0..100 {
          fill(&mut buffer, ten * 10..(ten + 1) * 10);
          assert!(lines(&path) <= 16);
        }
        let kept = buffer.since(None);
        drop(buffer);
        assert_eq!(RingBuffer::open(path.clone(), 14).since(None), kept);
        assert_eq!(lines(&path), 14);
      }
    }

    mod since {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_returns_the_averaged_steps_after_a_time_and_drops_the_oldest() {
        let folder = tempfile::tempdir().unwrap();
        let mut buffer = RingBuffer::open(folder.path().join("history.jsonl"), 2);
        fill(&mut buffer, 0..40);
        let cpu = |at| -> Vec<_> { buffer.since(at).iter().filter_map(Reading::cpu).collect() };
        assert_eq!(cpu(None), [14.5, 24.5]);
        assert_eq!(cpu(Some(10_000)), [24.5]);
      }
    }
  }
}
