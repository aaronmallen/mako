mod place;
mod restart;

use std::{
  env::consts::{ARCH, EXE_SUFFIX, OS},
  path::{Path, PathBuf},
  sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
  },
};

use cargo_packager_updater::{
  Config, RemoteRelease, Update, UpdaterBuilder, WindowsConfig, WindowsUpdateInstallMode, semver, url,
};
use place::Silence;
pub use restart::{follow, start};

/// The manifest that the release workflow adds to each release.
const MANIFEST: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/download/latest/latest.json");

/// The answer to one look for a release.
pub struct Check {
  /// The newest version there is, whether or not it is newer than this one. It is here too when that release has no file
  /// for this system.
  pub newest: Option<String>,
  /// The release, when it is newer than this version.
  pub release: Result<Option<Release>, Error>,
}

/// An update that is on this computer and has the right signature.
pub struct Download {
  bytes: Vec<u8>,
  update: Update,
}

impl Download {
  /// Puts the new version in the place of this one. On Windows this ends the program, and the installer starts the new
  /// version when `starts_again` is set. Elsewhere the caller starts it.
  pub fn install(mut self, starts_again: bool) -> Result<(), Error> {
    if !starts_again {
      // The other modes tell the installer to start Mako again.
      self.update.config.windows = Some(WindowsConfig {
        install_mode: Some(WindowsUpdateInstallMode::BasicUi),
        installer_args: Some(vec!["/P".into()]),
      });
    }
    Ok(self.update.install(self.bytes)?)
  }

  /// Puts the program inside this archive in the place of the one at `path`, once it has shown that it starts on this
  /// computer. If another update put the same version or a newer one there meanwhile, that one stays. A program there
  /// that is broken goes, and one that cannot say its version now, or says something else, stops the update. It returns
  /// the version that is there now, and the caller starts it.
  pub fn replace(&self, path: &Path) -> Result<String, Error> {
    let name = format!("mako-agent{EXE_SUFFIX}");
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut file = tempfile::Builder::new()
      .prefix(".mako-agent-")
      .suffix(EXE_SUFFIX)
      .tempfile_in(folder)?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(&self.bytes[..]));
    let mut is_found = false;
    for entry in archive.entries()? {
      let mut entry = entry?;
      if entry.path()?.file_name().is_some_and(|found| found == name.as_str()) {
        std::io::copy(&mut entry, &mut file)?;
        is_found = true;
        break;
      }
    }
    if !is_found {
      return Err(Error::Missing(name));
    }
    file.as_file().set_permissions(path.metadata()?.permissions())?;
    mako_files::sync(file.as_file())?;
    // A system does not run a file that is still open for writing.
    let new = file.into_temp_path();
    let version = &self.update.version;
    let printed = place::printed_version(&new).map_err(|silence| Error::DoesNotStart(silence.to_string()))?;
    if printed != *version {
      return Err(Error::DoesNotStart(format!("it says that it is {printed}")));
    }
    let _lock = place::lock(folder)?;
    match place::printed_version(path) {
      Ok(current) if current == *version || is_older(version, &current) => return Ok(current),
      Ok(current) if current.parse::<semver::Version>().is_err() => {
        return Err(Error::Installed(format!("it says that it is {current}")));
      }
      Ok(_) | Err(Silence::Broken(_)) => {}
      Err(Silence::Unsure(reason)) => return Err(Error::Installed(reason)),
    }
    place::swap(new, path)?;
    Ok(version.clone())
  }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("{0}")]
  Address(#[from] url::ParseError),
  #[error("another update of this program does not end")]
  Busy,
  #[error("the new version does not start here ({0})")]
  DoesNotStart(String),
  #[error("cannot tell which version is installed, so nothing changed; try again ({0})")]
  Installed(String),
  #[error("{0}")]
  Io(#[from] std::io::Error),
  #[error("cannot keep other updates out of the folder of this program, so nothing changed; try again ({0})")]
  Lock(std::io::Error),
  #[error("the download holds no {0}")]
  Missing(String),
  #[error("{0}")]
  Update(#[from] cargo_packager_updater::Error),
  #[error("{0}")]
  Version(#[from] semver::Error),
}

impl Error {
  /// One of a few sentences for people elsewhere. Unlike the error itself, it holds nothing that a program or a server
  /// said, such as a path on this computer.
  pub const fn reason(&self) -> &'static str {
    use cargo_packager_updater::Error as Library;

    match self {
      Self::Address(_) | Self::Version(_) => "The agent cannot get the new release.",
      Self::Busy => "Another update of the agent does not end.",
      Self::DoesNotStart(_) => "The new version does not start on this host.",
      Self::Installed(_) => "The agent cannot tell which version is installed. Try again.",
      Self::Io(_) => "The agent cannot put the new version in its place.",
      Self::Lock(_) => "The agent cannot keep other updates out of its folder. Try again.",
      Self::Missing(_) | Self::Update(Library::TargetNotFound(_)) => "The new release has no agent for this host.",
      Self::Update(Library::Base64(_) | Library::Minisign(_) | Library::SignatureUtf8(_)) => {
        "The signature of the new version is wrong."
      }
      Self::Update(_) => "The agent cannot get the new release.",
    }
  }
}

/// How much of a download has arrived, for another thread to read.
#[derive(Debug, Default)]
pub struct Progress {
  done: AtomicU64,
  total: AtomicU64,
}

impl Progress {
  /// The share that has arrived, or nothing while the size is not known. Not every server says it.
  pub fn percent(&self) -> Option<u64> {
    let total = self.total.load(Ordering::Relaxed);
    let done = self.done.load(Ordering::Relaxed) * 100;
    done.checked_div(total).map(|percent| percent.min(100))
  }
}

/// A version newer than this one.
#[derive(Clone)]
pub struct Release(Update);

impl Release {
  /// Fetches the new version and checks its signature. It blocks until done.
  pub fn download(&self, progress: &Progress) -> Result<Download, Error> {
    let bytes = self.0.download_extended(
      |size, total| {
        progress.total.store(total.unwrap_or_default(), Ordering::Relaxed);
        progress.done.fetch_add(size as u64, Ordering::Relaxed);
      },
      || (),
    )?;
    Ok(Download {
      bytes,
      update: self.0.clone(),
    })
  }

  pub fn notes(&self) -> Option<&str> {
    self.0.body.as_deref().filter(|notes| !notes.trim().is_empty())
  }

  /// The web page of this release.
  pub fn page(&self) -> String {
    format!("{}/releases/tag/{}", env!("CARGO_PKG_REPOSITORY"), self.0.version)
  }

  pub fn version(&self) -> &str {
    &self.0.version
  }
}

/// Looks for new versions of this program.
#[derive(Clone)]
pub struct Updater {
  key: String,
  manifest: String,
  path: Option<PathBuf>,
  /// The name of the files to look for, when it is not this system's.
  target: Option<String>,
}

impl Updater {
  pub const VERSION: &str = env!("CARGO_PKG_VERSION");

  /// Looks for new versions of the agent, which is the program that runs now.
  pub fn agent() -> Self {
    let updater = Self {
      path: std::env::current_exe().ok(),
      ..Self::new()
    };
    if let Some(path) = &updater.path {
      place::remove_old(path);
    }
    updater.for_agent()
  }

  /// Looks somewhere else for releases, and replaces another program.
  pub fn custom(manifest: impl Into<String>, key: impl Into<String>, path: impl Into<PathBuf>) -> Self {
    Self {
      key: key.into(),
      manifest: manifest.into(),
      path: Some(path.into()),
      target: None,
    }
  }

  pub fn new() -> Self {
    Self {
      key: option_env!("MAKO_UPDATE_PUBLIC_KEY")
        .unwrap_or_default()
        .trim()
        .to_owned(),
      manifest: MANIFEST.into(),
      path: program(),
      target: None,
    }
  }

  /// Whether Mako can replace itself. It cannot when a package manager owns it, or when this build holds no key to check
  /// a download with.
  pub fn can_install(&self) -> bool {
    self.path.is_some() && !self.key.is_empty()
  }

  /// Asks for the newest release. It blocks until done.
  pub fn check(&self) -> Check {
    let newest = Arc::new(Mutex::new(None));
    let release = self.release(newest.clone());
    let newest = newest.lock().unwrap_or_else(PoisonError::into_inner).take();
    Check {
      newest,
      release,
    }
  }

  /// Looks for the agent in a release, and not for the app.
  pub fn for_agent(mut self) -> Self {
    self.target = Some(format!("agent-{OS}-{ARCH}"));
    self
  }

  /// The program to start after an update.
  pub fn path(&self) -> Option<&Path> {
    self.path.as_deref()
  }

  /// Returns the newest release when it is newer than this version, and puts what version that is into `newest`.
  fn release(&self, newest: Arc<Mutex<Option<String>>>) -> Result<Option<Release>, Error> {
    let config = Config {
      endpoints: vec![self.manifest.parse()?],
      pubkey: self.key.clone(),
      windows: None,
    };
    // The library calls this before it looks for a file for this system.
    let is_newer = move |current, release: RemoteRelease| {
      *newest.lock().unwrap_or_else(PoisonError::into_inner) = Some(release.version.to_string());
      release.version > current
    };
    let mut builder = UpdaterBuilder::new(Self::VERSION.parse()?, config).version_comparator(is_newer);
    if let Some(path) = &self.path {
      builder = builder.executable_path(path);
    }
    if let Some(target) = &self.target {
      builder = builder.target(target);
    }
    Ok(builder.build()?.check()?.map(Release))
  }
}

impl Default for Updater {
  fn default() -> Self {
    Self::new()
  }
}

/// Whether the first of two versions is older. One that cannot be read is not.
pub fn is_older(version: &str, than: &str) -> bool {
  match (version.parse::<semver::Version>(), than.parse()) {
    (Ok(version), Ok(than)) => version < than,
    _ => false,
  }
}

/// This program, when it was installed in a way that an update can replace: an AppImage, an app bundle or the Windows
/// installer.
fn program() -> Option<PathBuf> {
  if cfg!(target_os = "linux") {
    return std::env::var_os("APPIMAGE").map(PathBuf::from);
  }
  let path = std::env::current_exe().ok()?;
  let is_installed = if cfg!(target_os = "macos") {
    path.parent().is_some_and(|folder| folder.ends_with("Contents/MacOS"))
  } else {
    path.with_file_name("uninstall.exe").exists()
  };
  is_installed.then_some(path)
}

#[cfg(test)]
mod tests {
  use mako_stand_in::{Fault, Releases};

  use super::*;

  /// Fetches a release of 99.9.9 that holds this program.
  fn download(program: &[u8]) -> Download {
    let releases = Releases::start();
    releases.offer("99.9.9", program, Fault::None);
    let updater = Updater::custom(releases.manifest(), releases.key(), "mako-agent").for_agent();
    let release = updater.check().release.unwrap().unwrap();
    release.download(&Progress::default()).unwrap()
  }

  mod download {
    use super::*;

    mod replace {
      #[cfg(unix)]
      use std::os::unix::fs::PermissionsExt;

      use flate2::{Compression, write::GzEncoder};
      use pretty_assertions::assert_eq;

      use super::*;

      #[cfg(unix)]
      fn answer(version: &str) -> String {
        format!("#!/bin/sh\necho mako-agent {version}\n")
      }

      /// Packs an archive with one program of this name.
      fn pack(name: &str) -> Vec<u8> {
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(3);
        archive.append_data(&mut header, name, &b"new"[..]).unwrap();
        archive.into_inner().unwrap().finish().unwrap()
      }

      /// Puts a program in a new folder, and updates it to 99.9.9.
      #[cfg(unix)]
      fn update(installed: &str) -> (Result<String, Error>, String) {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("mako-agent");
        std::fs::write(&program, installed).unwrap();
        std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
        let result = download(answer("99.9.9").as_bytes()).replace(&program);
        (result, std::fs::read_to_string(program).unwrap())
      }

      #[test]
      fn it_changes_nothing_when_the_archive_holds_no_agent() {
        let folder = tempfile::tempdir().unwrap();
        let name = format!("mako-agent{EXE_SUFFIX}");
        let program = folder.path().join(&name);
        std::fs::write(&program, "installed").unwrap();
        let download = Download {
          bytes: pack("mako-agent/mako-agent-2"),
          ..download(b"")
        };
        let result = download.replace(&program);
        assert!(
          matches!(&result, Err(Error::Missing(missing)) if *missing == name),
          "{result:?}"
        );
        let files: Vec<_> = std::fs::read_dir(folder.path())
          .unwrap()
          .map(|entry| entry.unwrap().path())
          .collect();
        assert_eq!(files, [program.as_path()]);
        assert_eq!(std::fs::read(&program).unwrap(), b"installed");
      }

      #[cfg(unix)]
      #[test]
      fn it_leaves_a_program_whose_version_it_cannot_read() {
        let installed = answer("nightly");
        let (result, left) = update(&installed);
        assert!(matches!(result, Err(Error::Installed(_))), "{result:?}");
        assert_eq!(left, installed);
      }

      #[cfg(unix)]
      #[test]
      fn it_replaces_a_program_that_does_not_run() {
        let (result, left) = update("#!/bin/sh\nexit 1\n");
        assert_eq!(result.unwrap(), "99.9.9");
        assert_eq!(left, answer("99.9.9"));
      }
    }
  }

  mod is_older {
    use super::*;

    #[test]
    fn it_compares_numbers_and_leaves_alone_what_it_cannot_read() {
      assert!(is_older("26.12.9", "26.12.10"));
      assert!(is_older("26.12.10", "27.1.1"));
      for (version, than) in [
        ("26.12.10", "26.12.9"),
        ("26.12.1", "26.12.1"),
        ("", "26.12.1"),
        ("new", "26.12.1"),
        // What Mako makes of a version that it had to clean.
        ("26.12.1…", "26.12.9"),
        ("26.12.1", "?"),
      ] {
        assert!(!is_older(version, than), "{version} and {than}");
      }
    }
  }

  mod release {
    use super::*;

    mod download {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_a_percentage_only_when_the_server_says_the_size() {
        for (fault, percent) in [(Fault::None, Some(100)), (Fault::NoLength, None)] {
          let releases = Releases::start();
          releases.offer("99.9.9", b"new", fault);
          let updater = Updater::custom(releases.manifest(), releases.key(), "mako-agent").for_agent();
          let release = updater.check().release.unwrap().unwrap();
          let progress = Progress::default();
          assert_eq!(progress.percent(), None);
          release.download(&progress).unwrap();
          assert!(progress.done.load(Ordering::Relaxed) > 0);
          assert_eq!(progress.percent(), percent, "{fault:?}");
        }
      }
    }
  }
}
