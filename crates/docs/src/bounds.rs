//! Keeps what Mako writes inside the docs folder, whatever links others put there.

use std::{
  fs::{self, File},
  io::{self, ErrorKind},
  path::{Path, PathBuf},
};

use crate::Problem;

/// Where Mako may write.
#[derive(Clone, Debug, Default)]
pub struct Bounds {
  /// The files and folders elsewhere that the user allows, for links to them.
  pub approved: Vec<PathBuf>,
  /// The docs folder.
  pub root: PathBuf,
}

impl Bounds {
  /// Opens a folder, unless it lies elsewhere.
  pub fn open(&self, folder: &Path) -> Result<Dir, Problem> {
    let real = fs::canonicalize(folder)?;
    Ok(Dir::open(&self.base(folder, &real)?, &real)?)
  }

  /// Opens the folder that really holds this file, and gives its name there. `folder` is where `dir` was.
  pub fn target(&self, dir: &Dir, folder: &Path, name: &str) -> Result<(Option<Dir>, String), Problem> {
    if !dir.is_link(name)? {
      return Ok((None, name.into()));
    }
    let link = folder.join(name);
    let real = fs::canonicalize(&link).map_err(|error| match error.kind() {
      ErrorKind::NotFound => Problem::Other(format!("{name} is a link to nothing")),
      _ => error.into(),
    })?;
    let base = self.base(&link, &real)?;
    let (Some(parent), Some(name)) = (real.parent(), real.file_name().and_then(|name| name.to_str())) else {
      return Err(Problem::Other(format!("{name} is a link to no file")));
    };
    // The user can allow one file and not its folder.
    let base = if base == real { parent } else { &base };
    Ok((Some(Dir::open(base, parent)?), name.into()))
  }

  /// The allowed place that holds this one, both without links.
  fn base(&self, path: &Path, real: &Path) -> Result<PathBuf, Problem> {
    let root = fs::canonicalize(&self.root)?;
    // Others can turn a link in the docs folder to another place, so nothing that goes through it says what is allowed.
    let is_outside = |path: &&PathBuf| path.is_absolute() && !path.starts_with(&self.root) && !path.starts_with(&root);
    let approved = self.approved.iter().filter(is_outside);
    let approved: Vec<PathBuf> = approved.filter_map(|path| fs::canonicalize(path).ok()).collect();
    let mut bases = std::iter::once(root).chain(approved);
    bases.find(|base| real.starts_with(base)).ok_or_else(|| {
      Problem::Other(format!(
        "{} is a link to {}, outside the docs folder. To let Mako write there, add that path to docs_links in the \
         settings file",
        path.strip_prefix(&self.root).unwrap_or(path).display(),
        real.display()
      ))
    })
  }
}

/// A folder that stays the same one, also when somebody puts another in its place.
#[derive(Debug)]
pub struct Dir {
  /// While this is open, Windows lets nobody move the folder or one above it.
  #[cfg(windows)]
  _handle: File,
  #[cfg(unix)]
  handle: rustix::fd::OwnedFd,
  #[cfg(windows)]
  pub path: PathBuf,
}

#[cfg(unix)]
impl Dir {
  /// Goes from `base` down to `real` and follows no link on the way.
  fn open(base: &Path, real: &Path) -> io::Result<Self> {
    use rustix::fs::{Mode, OFlags, open, openat};

    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut handle = open(base, flags, Mode::empty())?;
    for name in real.strip_prefix(base).map_err(io::Error::other)? {
      handle = openat(&handle, name, flags | OFlags::NOFOLLOW, Mode::empty())?;
    }
    Ok(Self {
      handle,
    })
  }

  /// Makes a new file, for this user alone or as any program makes one.
  pub fn create(&self, name: &str, is_private: bool) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, openat};

    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    let mode = if is_private { 0o600 } else { 0o666 };
    Ok(openat(&self.handle, name, flags, Mode::from_raw_mode(mode))?.into())
  }

  /// The names of all that is here.
  pub fn names(&self) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in rustix::fs::Dir::read_from(&self.handle)? {
      names.extend(entry?.file_name().to_str().ok().map(ToOwned::to_owned));
    }
    Ok(names)
  }

  /// Opens a file to read it, but no link.
  pub fn read(&self, name: &str) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, openat};

    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(openat(&self.handle, name, flags, Mode::empty())?.into())
  }

  pub fn remove(&self, name: &str) -> io::Result<()> {
    Ok(rustix::fs::unlinkat(&self.handle, name, rustix::fs::AtFlags::empty())?)
  }

  /// Puts a file in the place of another one here.
  pub fn rename(&self, from: &str, to: &str) -> io::Result<()> {
    Ok(rustix::fs::renameat(&self.handle, from, &self.handle, to)?)
  }

  fn is_link(&self, name: &str) -> io::Result<bool> {
    use rustix::fs::{AtFlags, FileType, statat};

    match statat(&self.handle, name, AtFlags::SYMLINK_NOFOLLOW) {
      Err(rustix::io::Errno::NOENT) => Ok(false),
      data => Ok(FileType::from_raw_mode(data?.st_mode) == FileType::Symlink),
    }
  }
}

#[cfg(windows)]
impl Dir {
  /// Holds `real` open, so that nobody can move it, and makes sure that it is still where it was.
  fn open(_base: &Path, real: &Path) -> io::Result<Self> {
    use std::os::windows::fs::OpenOptionsExt;

    use windows_sys::Win32::Storage::FileSystem::{
      FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let mut refusals = 0;
    let handle = loop {
      let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(real);
      match handle {
        // A sharing violation: another Mako moves the folder now, which takes a moment.
        Err(error) if error.raw_os_error() == Some(32) && refusals < 20 => {
          refusals += 1;
          std::thread::sleep(std::time::Duration::from_millis(50));
        }
        handle => break handle?,
      }
    };
    if fs::canonicalize(real)? != real {
      return Err(io::Error::other("another program moved a folder of the docs"));
    }
    Ok(Self {
      _handle: handle,
      path: real.into(),
    })
  }

  /// Makes a new file. Its folder says who may use it, also when it `is_private`.
  pub fn create(&self, name: &str, _is_private: bool) -> io::Result<File> {
    fs::OpenOptions::new()
      .create_new(true)
      .write(true)
      .open(self.path.join(name))
  }

  /// The names of all that is here.
  pub fn names(&self) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(&self.path)? {
      names.extend(entry?.file_name().into_string().ok());
    }
    Ok(names)
  }

  /// Opens a file to read it, but no link.
  pub fn read(&self, name: &str) -> io::Result<File> {
    if self.is_link(name)? {
      return Err(io::Error::other(format!("{name} is a link now")));
    }
    File::open(self.path.join(name))
  }

  pub fn remove(&self, name: &str) -> io::Result<()> {
    fs::remove_file(self.path.join(name))
  }

  /// Puts a file in the place of another one here.
  pub fn rename(&self, from: &str, to: &str) -> io::Result<()> {
    fs::rename(self.path.join(from), self.path.join(to))
  }

  fn is_link(&self, name: &str) -> io::Result<bool> {
    match fs::symlink_metadata(self.path.join(name)) {
      Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
      data => Ok(data?.is_symlink()),
    }
  }
}
