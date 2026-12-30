use std::time::Duration;

use mako_updater::Updater;
use tokio::{
  sync::{oneshot, watch},
  time::{Instant, sleep_until},
};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// Looks for the newest release of the agent once a day, and once an hour after it failed, for as long as `is_needed`
/// says so. It writes the version into `newest`, and leaves there what it knew when it learns nothing.
///
/// It only reads which version is the newest, as Mako does. The signature is for the program, which stays on the
/// server.
pub async fn follow(updater: Updater, mut is_needed: watch::Receiver<bool>, newest: watch::Sender<Option<String>>) {
  if !updater.can_install() {
    log::warn!("this build has no key for updates, so the watcher does not look for a newer agent");
    return;
  }
  let mut due = Instant::now();
  loop {
    // This fails once nobody can need it any more.
    if is_needed.wait_for(|is_needed| *is_needed).await.is_err() {
      return;
    }
    tokio::select! {
      () = sleep_until(due) => {}
      changed = is_needed.changed() => {
        if changed.is_err() {
          return;
        }
        continue;
      }
    }
    let found = look(updater.clone()).await;
    due = Instant::now() + if found.is_some() { DAY } else { HOUR };
    match found {
      Some(version) => {
        newest.send_if_modified(|newest| newest.replace(version.clone()).as_ref() != Some(&version));
      }
      None => log::info!("cannot learn which agent is the newest, and will try again in an hour"),
    }
  }
}

/// Asks on a thread of its own, since the answer can take long. The thread ends by itself when the server says nothing,
/// and nobody waits for it when the watcher ends before.
async fn look(updater: Updater) -> Option<String> {
  let (tell, told) = oneshot::channel();
  std::thread::spawn(move || tell.send(updater.check().newest));
  told.await.ok().flatten()
}

#[cfg(test)]
mod tests {
  use super::*;

  mod follow {
    use mako_stand_in::{Fault, Releases};
    use pretty_assertions::assert_eq;
    use tokio::{task::JoinHandle, time::sleep};

    use super::*;

    /// How long a question may take to reach the server, by the clock of the computer.
    const PATIENCE: Duration = Duration::from_secs(20);

    struct Lab {
      is_needed: watch::Sender<bool>,
      newest: watch::Receiver<Option<String>>,
      releases: Releases,
      started: Instant,
      task: JoinHandle<()>,
    }

    impl Lab {
      /// Follows a server where this version is the newest, or one that has none.
      fn start(version: Option<&str>, fault: Fault, is_needed: bool) -> Self {
        let releases = Releases::start();
        if let Some(version) = version {
          releases.offer(version, b"program", fault);
        }
        let key = releases.key();
        Self::with_key(releases, &key, is_needed)
      }

      fn with_key(releases: Releases, key: &str, is_needed: bool) -> Self {
        let updater = Updater::custom(releases.manifest(), key, "mako-agent").for_agent();
        let (tell, newest) = watch::channel(None);
        let (is_needed, needed) = watch::channel(is_needed);
        Self {
          is_needed,
          newest,
          releases,
          started: Instant::now(),
          task: tokio::spawn(follow(updater, needed, tell)),
        }
      }

      /// Waits until the server got this many questions, while the clock stands still.
      async fn asked(&self, count: usize) {
        let start = std::time::Instant::now();
        while self.releases.checks() < count {
          assert!(
            start.elapsed() < PATIENCE,
            "{} of {count} questions came",
            self.releases.checks()
          );
          std::thread::sleep(Duration::from_millis(1));
          tokio::task::yield_now().await;
        }
      }

      /// The next version it learns, and how many hours that took.
      async fn learned(&mut self) -> (Option<String>, u64) {
        self.newest.changed().await.unwrap();
        let hours = self.started.elapsed().as_secs() / 3600;
        (self.newest.borrow_and_update().clone(), hours)
      }

      fn offer(&self, version: &str) {
        self.releases.offer(version, b"program", Fault::None);
      }
    }

    #[tokio::test(start_paused = true)]
    async fn it_asks_nothing_while_nobody_needs_it() {
      let mut lab = Lab::start(Some("99.9.9"), Fault::None, false);
      sleep(3 * DAY).await;
      assert_eq!(lab.releases.checks(), 0);
      lab.is_needed.send_replace(true);
      assert_eq!(lab.learned().await, (Some("99.9.9".into()), 72));
      lab.is_needed.send_replace(false);
      sleep(3 * DAY).await;
      assert_eq!(lab.releases.checks(), 1);
      // It looked a moment ago, so it does not look again.
      lab.is_needed.send_replace(true);
      lab.offer("99.9.10");
      assert_eq!(lab.learned().await, (Some("99.9.10".into()), 6 * 24));
      lab.is_needed.send_replace(false);
      lab.is_needed.send_replace(true);
      sleep(HOUR).await;
      assert_eq!(lab.releases.checks(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn it_does_nothing_without_a_key() {
      let releases = Releases::start();
      releases.offer("99.9.9", b"program", Fault::None);
      let lab = Lab::with_key(releases, "", true);
      lab.task.await.unwrap();
      assert_eq!(lab.releases.checks(), 0);
      assert_eq!(*lab.newest.borrow(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn it_holds_nothing_up_when_the_server_says_nothing() {
      let lab = Lab::start(Some("99.9.9"), Fault::Silence, true);
      lab.asked(1).await;
      sleep(2 * DAY).await;
      assert_eq!(*lab.newest.borrow(), None);
      lab.task.abort();
      assert!(lab.task.await.unwrap_err().is_cancelled());
    }

    #[tokio::test(start_paused = true)]
    async fn it_keeps_what_it_knew_and_tries_again_after_an_hour() {
      let mut lab = Lab::start(None, Fault::None, true);
      lab.asked(1).await;
      lab.offer("99.9.9");
      assert_eq!(lab.learned().await, (Some("99.9.9".into()), 1));
      lab.releases.break_down();
      sleep(DAY + Duration::from_secs(1)).await;
      lab.asked(3).await;
      assert_eq!(*lab.newest.borrow(), Some("99.9.9".into()));
      lab.offer("99.9.10");
      assert_eq!(lab.learned().await, (Some("99.9.10".into()), 26));
    }

    #[tokio::test(start_paused = true)]
    async fn it_looks_soon_after_the_start_and_then_once_a_day() {
      // This one is no newer than the agent that asks.
      let mut lab = Lab::start(Some(Updater::VERSION), Fault::None, true);
      assert_eq!(lab.learned().await, (Some(Updater::VERSION.into()), 0));
      lab.offer("99.9.9");
      assert_eq!(lab.learned().await, (Some("99.9.9".into()), 24));
      assert_eq!(lab.releases.requests(), ["/latest.json"; 2]);
    }

    /// Mako says so too. The program itself is what the signature is for.
    #[tokio::test(start_paused = true)]
    async fn it_names_a_release_with_no_good_file_and_downloads_none() {
      for fault in [Fault::MissingSystem, Fault::WrongSignature] {
        let mut lab = Lab::start(Some("99.9.9"), fault, true);
        assert_eq!(lab.learned().await.0, Some("99.9.9".into()));
        assert_eq!(lab.releases.downloads(), 0);
      }
    }
  }
}
