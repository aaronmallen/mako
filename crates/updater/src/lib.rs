use std::{
  env::consts::{ARCH, EXE_SUFFIX, OS},
  path::{Path, PathBuf},
  process::Command,
  sync::atomic::{AtomicU64, Ordering},
};

use cargo_packager_updater::{Config, Update, UpdaterBuilder, WindowsConfig, WindowsUpdateInstallMode, semver, url};

/// The manifest that the release workflow adds to each release.
const MANIFEST: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/download/latest/latest.json");

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("{0}")]
  Address(#[from] url::ParseError),
  #[error("the new version does not start here ({0})")]
  DoesNotStart(String),
  #[error("{0}")]
  Io(#[from] std::io::Error),
  #[error("the download holds no {0}")]
  Missing(String),
  #[error("{0}")]
  Update(#[from] cargo_packager_updater::Error),
  #[error("{0}")]
  Version(#[from] semver::Error),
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
  /// computer. The caller starts it again.
  pub fn replace(&self, path: &Path) -> Result<(), Error> {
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
    file.as_file().sync_all()?;
    // A system does not run a file that is still open for writing.
    let new = file.into_temp_path();
    let output = Command::new(&new).arg("--version").output()?;
    let printed = String::from_utf8_lossy(&output.stdout);
    if printed.split_whitespace().last() != Some(self.update.version.as_str()) {
      let reason = if printed.is_empty() {
        String::from_utf8_lossy(&output.stderr)
      } else {
        printed
      };
      return Err(Error::DoesNotStart(reason.trim().to_owned()));
    }
    if cfg!(windows) {
      // Windows lets a program that runs move, but not be written over.
      let old = old(path);
      let _ = std::fs::remove_file(&old);
      std::fs::rename(path, &old)?;
      if let Err(error) = new.persist(path) {
        std::fs::rename(&old, path)?;
        return Err(error.error.into());
      }
    } else {
      new.persist(path).map_err(|error| error.error)?;
    }
    Ok(())
  }
}

/// How much of a download has arrived, for another thread to read.
#[derive(Debug, Default)]
pub struct Progress {
  done: AtomicU64,
  total: AtomicU64,
}

impl Progress {
  pub fn percent(&self) -> u64 {
    let total = self.total.load(Ordering::Relaxed).max(1);
    (self.done.load(Ordering::Relaxed) * 100 / total).min(100)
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

  /// Looks for new versions of the agent, which is the program that runs now.
  pub fn agent() -> Self {
    let updater = Self {
      path: std::env::current_exe().ok(),
      ..Self::new()
    };
    if cfg!(windows)
      && let Some(path) = &updater.path
    {
      // An update leaves the last version here, because it was still running.
      let _ = std::fs::remove_file(old(path));
    }
    updater.for_agent()
  }

  /// Whether Mako can replace itself. It cannot when a package manager owns it, or when this build holds no key to check
  /// a download with.
  pub fn can_install(&self) -> bool {
    self.path.is_some() && !self.key.is_empty()
  }

  /// Asks for the newest release, and returns it when it is newer than this one. It blocks until done.
  pub fn check(&self) -> Result<Option<Release>, Error> {
    let config = Config {
      endpoints: vec![self.manifest.parse()?],
      pubkey: self.key.clone(),
      windows: None,
    };
    let mut builder = UpdaterBuilder::new(Self::VERSION.parse()?, config);
    if let Some(path) = &self.path {
      builder = builder.executable_path(path);
    }
    if let Some(target) = &self.target {
      builder = builder.target(target);
    }
    Ok(builder.build()?.check()?.map(Release))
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

  /// Looks for the agent in a release, and not for the app.
  pub fn for_agent(mut self) -> Self {
    self.target = Some(format!("agent-{OS}-{ARCH}"));
    self
  }

  /// The program to start after an update.
  pub fn path(&self) -> Option<&Path> {
    self.path.as_deref()
  }
}

impl Default for Updater {
  fn default() -> Self {
    Self::new()
  }
}

fn old(path: &Path) -> PathBuf {
  path.with_extension("old")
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
