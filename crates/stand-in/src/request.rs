use std::{
  io::{BufRead, BufReader, ErrorKind, Read, Result},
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
  /// Reads one request, with a body whose length its headers give. It fails when the client leaves before the end, and
  /// when a header or that length makes no sense.
  pub(crate) fn read(stream: impl Read) -> Result<Self> {
    let mut stream = BufReader::new(stream);
    let mut line = || -> Result<String> {
      let mut line = String::new();
      stream.read_line(&mut line)?;
      let line = line.strip_suffix('\n').ok_or(ErrorKind::UnexpectedEof)?;
      Ok(line.strip_suffix('\r').unwrap_or(line).to_owned())
    };
    let first = line()?;
    let mut headers = Vec::new();
    loop {
      let line = line()?;
      if line.is_empty() {
        break;
      }
      let (name, value) = line.split_once(':').ok_or(ErrorKind::InvalidData)?;
      headers.push((name.to_lowercase(), value.trim().to_owned()));
    }
    let mut parts = first.split(' ').filter(|part| !part.is_empty());
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
      return Err(ErrorKind::InvalidData.into());
    };
    let mut received = Self {
      at: Instant::now(),
      body: Vec::new(),
      headers,
      method: method.to_owned(),
      path: path.to_owned(),
    };
    let length = received.header("content-length").map_or(Ok(0), str::parse);
    received.body.resize(length.map_err(|_| ErrorKind::InvalidData)?, 0);
    stream.read_exact(&mut received.body)?;
    Ok(received)
  }

  /// The first header with this name, which is in small letters.
  pub fn header(&self, name: &str) -> Option<&str> {
    let header = self.headers.iter().find(|(known, _)| known == name);
    header.map(|(_, value)| value.as_str())
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod received {
    use super::*;

    mod read {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_fails_when_the_client_leaves_before_the_end() {
        for text in [
          "",
          "GET /a",
          "GET /a HTTP/1.1\r\n",
          "GET /a HTTP/1.1\r\nHost: box.lan\r\n",
          "POST /a HTTP/1.1\r\nContent-Length: 4\r\n\r\nbod",
        ] {
          let error = Received::read(text.as_bytes()).unwrap_err();
          assert_eq!(error.kind(), ErrorKind::UnexpectedEof, "{text:?}");
        }
      }

      #[test]
      fn it_takes_no_header_or_length_that_makes_no_sense() {
        for headers in [
          "Host box.lan",
          " ",
          "Host: box.lan\r\n\t",
          "Content-Length:",
          "Content-Length: -1",
          "Content-Length: four",
        ] {
          let text = format!("POST /a HTTP/1.1\r\n{headers}\r\n\r\nbody");
          let error = Received::read(text.as_bytes()).unwrap_err();
          assert_eq!(error.kind(), ErrorKind::InvalidData, "{headers:?}");
        }
      }

      #[test]
      fn it_wants_a_method_and_a_target() {
        for text in ["\r\n\r\n", "GET\r\n\r\n", "GET \r\n\r\n"] {
          let error = Received::read(text.as_bytes()).unwrap_err();
          assert_eq!(error.kind(), ErrorKind::InvalidData, "{text:?}");
        }
        let request = Received::read(&b"GET /a\r\n\r\n"[..]).unwrap();
        assert_eq!((request.method.as_str(), request.path.as_str()), ("GET", "/a"));
        assert_eq!(request.body, b"");
      }
    }
  }
}
