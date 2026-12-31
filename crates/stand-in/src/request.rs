use std::{
  io::{BufRead, BufReader, ErrorKind, Read, Result},
  time::Instant,
};

/// How many bytes a body may have.
const BODY_LIMIT: usize = 16 * 1024 * 1024;
/// How many bytes the first line and the headers may have together.
const HEAD_LIMIT: u64 = 64 * 1024;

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
  /// when a header or that length makes no sense or is over a limit.
  pub(crate) fn read(stream: impl Read) -> Result<Self> {
    let mut stream = BufReader::new(stream);
    let mut head = stream.by_ref().take(HEAD_LIMIT);
    let mut line = || -> Result<String> {
      let mut line = String::new();
      head.read_line(&mut line)?;
      let is_too_long = head.limit() == 0;
      let line = line.strip_suffix('\n').ok_or(if is_too_long {
        ErrorKind::InvalidData
      } else {
        ErrorKind::UnexpectedEof
      })?;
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
    let length = length.ok().filter(|length| *length <= BODY_LIMIT);
    received.body.resize(length.ok_or(ErrorKind::InvalidData)?, 0);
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
      fn it_takes_a_request_at_the_limits_and_none_over_them() {
        const START: &str = "POST /a HTTP/1.1\r\n";
        let end = |length: usize| format!("Content-Length: {length}\r\n\r\n");
        // Headers that fill up the head to so many bytes, with this many in each.
        let head = |size: usize, each: usize, length: usize| {
          let end = end(length);
          let mut head = START.to_owned();
          while head.len() + end.len() < size {
            let space = size - head.len() - end.len();
            let line = if space < 2 * each { space } else { each };
            head += &format!("a:{}\r\n", "b".repeat(line - 4));
          }
          head + &end
        };
        let limit = HEAD_LIMIT as usize;
        for each in [100, limit] {
          let text = head(limit, each, 4);
          assert_eq!(text.len(), limit);
          let request = Received::read((text + "body").as_bytes()).unwrap();
          assert_eq!(request.body, b"body");
          let error = Received::read((head(limit + 1, each, 4) + "body").as_bytes()).unwrap_err();
          assert_eq!(error.kind(), ErrorKind::InvalidData);
        }
        let endless = Received::read(std::io::repeat(b'a')).unwrap_err();
        assert_eq!(endless.kind(), ErrorKind::InvalidData);
        let body = |length| {
          Received::read(
            (START.to_owned() + &end(length))
              .as_bytes()
              .chain(std::io::repeat(b'a')),
          )
        };
        assert_eq!(body(BODY_LIMIT).unwrap().body.len(), BODY_LIMIT);
        for length in [BODY_LIMIT + 1, usize::MAX] {
          assert_eq!(body(length).unwrap_err().kind(), ErrorKind::InvalidData, "{length}");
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
