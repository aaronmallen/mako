use std::{
  io::{BufRead, BufReader, Read, Result},
  time::Instant,
};

/// A request as a client sent it.
#[derive(Clone, Debug)]
pub struct Received {
  pub at: Instant,
  pub body: Vec<u8>,
  /// Each name is in small letters, in the order they came.
  pub headers: Vec<(String, String)>,
  pub method: String,
  pub path: String,
}

impl Received {
  /// Reads one request, with a body whose length its headers give.
  pub(crate) fn read(stream: impl Read) -> Result<Self> {
    let mut stream = BufReader::new(stream);
    let mut line = || {
      let mut line = String::new();
      stream.read_line(&mut line).map(|_| line.trim_end().to_owned())
    };
    let first = line()?;
    let mut headers = Vec::new();
    while let Some((name, value)) = line()?.split_once(':') {
      headers.push((name.to_lowercase(), value.trim().to_owned()));
    }
    let mut parts = first.split(' ').map(ToOwned::to_owned);
    let mut received = Self {
      at: Instant::now(),
      body: Vec::new(),
      headers,
      method: parts.next().unwrap_or_default(),
      path: parts.next().unwrap_or_default(),
    };
    let length = received.header("content-length").and_then(|length| length.parse().ok());
    received.body.resize(length.unwrap_or_default(), 0);
    stream.read_exact(&mut received.body)?;
    Ok(received)
  }

  /// The first header with this name, which is in small letters.
  pub fn header(&self, name: &str) -> Option<&str> {
    let header = self.headers.iter().find(|(known, _)| known == name);
    header.map(|(_, value)| value.as_str())
  }
}
