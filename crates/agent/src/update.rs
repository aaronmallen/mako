use std::path::PathBuf;

use mako_model::{Update, UpdateOrders, UpdateState};
use mako_updater::{Progress, Updater};
use tokio::sync::watch;

use crate::Error;

/// Takes the orders to update from every connected Mako, and tells them all how it goes.
#[derive(Clone)]
pub struct Orders {
  answer: UpdateOrders,
  latest: watch::Sender<Update>,
}

impl Orders {
  pub fn new(answer: UpdateOrders) -> Self {
    Self {
      answer,
      latest: watch::Sender::default(),
    }
  }

  /// What this agent does with an order.
  pub const fn answer(&self) -> UpdateOrders {
    self.answer
  }

  /// Starts a try, unless one runs already or this agent takes no orders. It returns whether it started one.
  pub fn begin(&self) -> bool {
    self.answer == UpdateOrders::Accepted
      && self.latest.send_if_modified(|latest| {
        let is_free = latest.state != UpdateState::Installing;
        if is_free {
          latest.attempt += 1;
          latest.state = UpdateState::Installing;
        }
        is_free
      })
  }

  pub fn subscribe(&self) -> watch::Receiver<Update> {
    self.latest.subscribe()
  }

  fn end(&self, state: UpdateState) {
    self.latest.send_modify(|latest| latest.state = state);
  }

  async fn ordered(&self) {
    let mut latest = self.subscribe();
    let _ = latest.wait_for(|latest| latest.state == UpdateState::Installing).await;
  }
}

/// Puts the newest version in the place of this program. It returns the version that is there now and where it is, or
/// nothing when this one is the newest.
pub async fn install(updater: Updater) -> Result<Option<(String, PathBuf)>, Error> {
  tokio::task::spawn_blocking(move || {
    let Some(release) = updater.check().release? else {
      return Ok(None);
    };
    let Some(path) = updater.path() else {
      return Ok(None);
    };
    // This fails by itself when nothing arrives for 30 seconds.
    let version = release.download(&Progress::default())?.replace(path)?;
    Ok(Some((version, path.to_owned())))
  })
  .await?
}

/// Installs the newest version at each order, and does nothing by itself. It returns the program to start once it has
/// installed one.
pub async fn watch(updater: Option<Updater>, orders: &Orders) -> PathBuf {
  let Some(updater) = updater else {
    return std::future::pending().await;
  };
  loop {
    orders.ordered().await;
    match install(updater.clone()).await {
      Ok(Some((version, path))) => {
        eprintln!("mako-agent: updated to {version}, starting it");
        return path;
      }
      Ok(None) => orders.end(UpdateState::Newest),
      Err(error) => {
        eprintln!("mako-agent: cannot update: {error}");
        // Anyone who can reach this agent can hear this, so the error itself stays in the log.
        let reason = match &error {
          Error::Update(error) => error.reason(),
          _ => "The update stopped.",
        };
        orders.end(UpdateState::Failed(reason.into()));
      }
    }
  }
}

#[cfg(all(test, unix))]
mod tests {
  use super::*;

  mod install {
    use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};

    use mako_stand_in::{Fault, Releases};
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::{folder, identity::Identity};

    const OLD: &str = "#!/bin/sh\necho mako-agent 26.12.1\n";

    struct Place {
      folder: tempfile::TempDir,
      releases: Releases,
    }

    impl Place {
      fn new() -> Self {
        let place = Self {
          folder: tempfile::tempdir().unwrap(),
          releases: Releases::start(),
        };
        std::fs::write(place.program(), OLD).unwrap();
        allow(&place.program(), 0o755);
        place
      }

      /// Tries to install and returns why that failed, once it has made sure that the old version is as it was.
      async fn failure(self) -> String {
        let error = self.install().await.unwrap_err().to_string();
        assert_eq!(std::fs::read_to_string(self.program()).unwrap(), OLD, "{error}");
        assert_eq!(self.folder.path().read_dir().unwrap().count(), 1, "{error}");
        error
      }

      async fn install(&self) -> Result<Option<(String, PathBuf)>, Error> {
        install(self.updater()).await
      }

      fn program(&self) -> PathBuf {
        self.folder.path().join("mako-agent")
      }

      fn updater(&self) -> Updater {
        Updater::custom(self.releases.manifest(), self.releases.key(), self.program()).for_agent()
      }
    }

    fn allow(path: &Path, mode: u32) {
      std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn says(version: &str) -> Vec<u8> {
      format!("#!/bin/sh\necho mako-agent {version}\n").into_bytes()
    }

    #[test]
    fn it_asks_for_no_release_until_an_order_comes() {
      /// Lets this much time pass. An update runs on the one thread for blocking work, so what comes after it there ends
      /// only once the update has asked for its release. The first turn lets the agent start one.
      async fn pass(time: Duration) {
        tokio::time::advance(time).await;
        for _ in 0..2 {
          tokio::task::spawn_blocking(|| ()).await.unwrap();
        }
      }

      let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .start_paused(true)
        .build()
        .unwrap();
      runtime.block_on(async {
        let place = Place::new();
        let updater = place.updater();
        assert!(updater.can_install());
        place.releases.offer("99.9.9", &says("99.9.9"), Fault::WrongSignature);
        let orders = Orders::new(UpdateOrders::Accepted);
        let mut told = orders.subscribe();
        let watching = tokio::spawn({
          let orders = orders.clone();
          async move { watch(Some(updater), &orders).await }
        });
        let hour = Duration::from_secs(60 * 60);
        // Its start, an hour and more than a day.
        for wait in [Duration::from_secs(1), hour, 25 * hour] {
          pass(wait).await;
          assert_eq!(place.releases.checks() + place.releases.downloads(), 0);
        }
        assert!(orders.begin());
        told
          .wait_for(|latest| matches!(latest.state, UpdateState::Failed(_)))
          .await
          .unwrap();
        let checks = place.releases.checks();
        assert!(checks > 0);
        // It does not try again by itself.
        for wait in [2 * hour, 25 * hour] {
          pass(wait).await;
          assert_eq!(place.releases.checks(), checks);
        }
        place.releases.offer("99.9.9", &says("99.9.9"), Fault::None);
        assert!(orders.begin());
        assert_eq!(watching.await.unwrap(), place.program());
      });
    }

    /// Each of these takes as long as the agent waits.
    #[tokio::test]
    async fn it_gives_up_on_what_does_not_move() {
      let try_with = async |program: &[u8], fault| {
        let place = Place::new();
        place.releases.offer("99.9.9", program, fault);
        place.failure().await
      };
      let good = says("99.9.9");
      let all = async {
        tokio::join!(
          try_with(&good, Fault::Silence),
          try_with(&good, Fault::Stall),
          try_with(b"#!/bin/sh\nkill -STOP $$", Fault::None),
        )
      };
      let (_, _, hung) = tokio::time::timeout(Duration::from_secs(50), all).await.unwrap();
      assert!(hung.contains("it did not answer in 10 seconds"), "{hung}");
    }

    #[tokio::test]
    async fn it_keeps_a_newer_version_that_does_not_answer_in_time() {
      let place = Place::new();
      place.releases.offer("99.9.9", &says("99.9.9"), Fault::None);
      place.releases.hold();
      // It answers its own update, and is slow once a file says so.
      let newer = b"#!/bin/sh\n[ -e \"${0%/*}/busy\" ] && kill -STOP $$\necho mako-agent 99.9.10\n";
      let install_newer = async {
        tokio::task::spawn_blocking(place.releases.until_downloads(1))
          .await
          .unwrap();
        place.releases.offer("99.9.10", newer, Fault::None);
        let installed = place.install().await;
        std::fs::write(place.folder.path().join("busy"), "").unwrap();
        place.releases.let_go();
        installed
      };
      let (older, newer_one) = tokio::join!(place.install(), install_newer);
      newer_one.unwrap();
      let error = older.unwrap_err().to_string();
      assert!(error.contains("cannot tell which version is installed"), "{error}");
      assert_eq!(std::fs::read(place.program()).unwrap(), newer);
      // The next try finds out.
      std::fs::remove_file(place.folder.path().join("busy")).unwrap();
      place.releases.offer("99.9.9", &says("99.9.9"), Fault::None);
      let installed = place.install().await.unwrap();
      assert_eq!(installed, Some(("99.9.10".into(), place.program())));
    }

    #[tokio::test]
    async fn it_keeps_the_newer_of_two_versions_that_arrive_at_once() {
      let place = Place::new();
      place.releases.offer("99.9.9", &says("99.9.9"), Fault::None);
      place.releases.hold();
      let newer = async {
        tokio::task::spawn_blocking(place.releases.until_downloads(1))
          .await
          .unwrap();
        place.releases.offer("99.9.10", &says("99.9.10"), Fault::None);
        let installed = place.install().await;
        place.releases.let_go();
        installed
      };
      let (older, newer) = tokio::join!(place.install(), newer);
      let expected = Some(("99.9.10".to_owned(), place.program()));
      assert_eq!(newer.unwrap(), expected);
      // The older one starts what is there, since that is newer than itself.
      assert_eq!(older.unwrap(), expected);
      assert_eq!(std::fs::read(place.program()).unwrap(), says("99.9.10"));
      assert_eq!(place.folder.path().read_dir().unwrap().count(), 1);
    }

    #[tokio::test]
    async fn it_keeps_the_old_version_and_says_why_when_the_release_is_bad() {
      let good = says("99.9.9");
      for (program, fault, reason) in [
        (&good[..], Fault::BrokenDownload, "response body"),
        (&good, Fault::MissingSystem, "was not found"),
        (&good, Fault::WrongSignature, "ignature"),
        (&says("99.9.8"), Fault::None, "it says that it is 99.9.8"),
        (
          b"#!/bin/sh\necho mako-agent 99.9.9\necho no such library >&2\nexit 1",
          Fault::None,
          "does not start here (no such library)",
        ),
        (b"#!/bin/sh\n", Fault::None, "it printed no version"),
      ] {
        let place = Place::new();
        place.releases.offer("99.9.9", program, fault);
        let error = place.failure().await;
        assert!(error.contains(reason), "{fault:?}: {error}");
      }
      let nothing = Place::new().failure().await;
      assert!(!nothing.is_empty());
    }

    #[tokio::test]
    async fn it_leaves_a_program_whose_version_makes_no_sense() {
      let place = Place::new();
      place.releases.offer("99.9.9", &says("99.9.9"), Fault::None);
      std::fs::write(place.program(), "#!/bin/sh\necho what\n").unwrap();
      let error = place.install().await.unwrap_err().to_string();
      assert!(error.contains("it says that it is what"), "{error}");
      assert_eq!(std::fs::read(place.program()).unwrap(), b"#!/bin/sh\necho what\n");
    }

    #[tokio::test]
    async fn it_puts_the_new_version_in_place() {
      let place = Place::new();
      // An agent can run from the folder that holds its state, and has that folder for itself.
      Identity::load(place.folder.path()).unwrap();
      let _hold = folder::hold(place.folder.path()).unwrap();
      place.releases.offer("99.9.9", &says("99.9.9"), Fault::None);
      let installed = place.install().await.unwrap();
      assert_eq!(installed, Some(("99.9.9".into(), place.program())));
      assert_eq!(std::fs::read(place.program()).unwrap(), says("99.9.9"));
    }

    #[tokio::test]
    async fn it_repairs_a_version_that_is_broken() {
      let place = Place::new();
      place.releases.offer("99.9.9", &says("99.9.9"), Fault::None);
      std::fs::write(place.program(), "#!/bin/sh\nexit 1\n").unwrap();
      place.install().await.unwrap();
      assert_eq!(std::fs::read(place.program()).unwrap(), says("99.9.9"));
    }

    #[tokio::test]
    async fn it_says_when_it_may_not_write_to_the_folder() {
      let place = Place::new();
      let folder = place.folder.path().to_owned();
      allow(&folder, 0o555);
      if std::fs::write(folder.join("probe"), "").is_ok() {
        // Root may write anywhere.
        return;
      }
      place.releases.offer("99.9.9", &says("99.9.9"), Fault::None);
      let error = place.failure().await;
      assert!(error.contains("ermission denied"), "{error}");
    }
  }
}
