use std::io::{self, ErrorKind};

/// Why Mako does not read or write some docs. The files stay as they are.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Problem {
  /// The file with this name is not text, or it is not as Mako wrote it.
  #[error("cannot read {0} any more")]
  Broken(String),
  /// Another program saves the file with this name again and again.
  #[error("{0} changes each time that Mako tries")]
  Busy(String),
  #[error("the disk with the docs folder is full")]
  Full,
  /// The docs folder is not there.
  #[error("cannot find the docs folder")]
  Gone,
  /// A folder that is not of Mako has the name that a file of Mako needs.
  #[error("a folder named {0} is in the way")]
  InTheWay(String),
  /// A newer Mako wrote them.
  #[error("a newer Mako wrote these docs")]
  Newer,
  #[error("{0}")]
  Other(String),
  #[error("cannot write to the docs folder")]
  ReadOnly,
  /// The file with this name is too large to be what it should be.
  #[error("{0} is too large")]
  TooLarge(String),
  /// Docs under the name of a host may be of another computer, and the user did not say yet.
  #[error("nobody said yet if the docs under this name are of this host")]
  Unanswered,
}

impl From<io::Error> for Problem {
  fn from(error: io::Error) -> Self {
    match error.kind() {
      ErrorKind::NotFound => Self::Gone,
      ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => Self::ReadOnly,
      ErrorKind::QuotaExceeded | ErrorKind::StorageFull => Self::Full,
      _ => Self::Other(error.to_string()),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod problem {
    use super::*;

    mod from {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_tells_a_full_disk_from_one_that_may_not_be_written() {
        for (kind, problem) in [
          (ErrorKind::NotFound, Problem::Gone),
          (ErrorKind::PermissionDenied, Problem::ReadOnly),
          (ErrorKind::QuotaExceeded, Problem::Full),
          (ErrorKind::ReadOnlyFilesystem, Problem::ReadOnly),
          (ErrorKind::StorageFull, Problem::Full),
        ] {
          assert_eq!(Problem::from(io::Error::from(kind)), problem);
        }
      }
    }
  }
}
