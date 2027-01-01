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
pub async fn follow(updater: Updater, is_needed: watch::Receiver<bool>, newest: watch::Sender<Option<String>>) {
  if !updater.can_install() {
    log::warn!("this build has no key for updates, so the watcher does not look for a newer agent");
    return;
  }
  follow_with(|| look(updater.clone()), is_needed, newest).await;
}

/// Does what `follow` says, with this way to look.
async fn follow_with<F: Future<Output = Option<String>>>(
  look: impl Fn() -> F,
  mut is_needed: watch::Receiver<bool>,
  newest: watch::Sender<Option<String>>,
) {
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
    let found = look().await;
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
    use tokio::{task::JoinHandle, time::timeout};

    use super::*;

    /// How long the server and the threads may take for a question and its answer.
    const PATIENCE: Duration = Duration::from_secs(20);

    struct Lab {
      _is_needed: watch::Sender<bool>,
      newest: watch::Receiver<Option<String>>,
      task: JoinHandle<()>,
    }

    impl Lab {
      fn start(releases: &Releases, key: &str) -> Self {
        let updater = Updater::custom(releases.manifest(), key, "mako-agent").for_agent();
        let (tell, newest) = watch::channel(None);
        let (is_needed, needed) = watch::channel(true);
        Self {
          _is_needed: is_needed,
          newest,
          task: tokio::spawn(follow(updater, needed, tell)),
        }
      }
    }

    #[tokio::test]
    async fn it_does_nothing_without_a_key() {
      let releases = Releases::start();
      releases.offer("99.9.9", b"program", Fault::None);
      let lab = Lab::start(&releases, "");
      timeout(PATIENCE, lab.task).await.unwrap().unwrap();
      assert_eq!(releases.checks(), 0);
      assert_eq!(*lab.newest.borrow(), None);
    }

    #[tokio::test]
    async fn it_holds_nothing_up_when_the_server_says_nothing() {
      let releases = Releases::start();
      releases.offer("99.9.9", b"program", Fault::Silence);
      let lab = Lab::start(&releases, &releases.key());
      tokio::task::spawn_blocking(releases.until_checks(1)).await.unwrap();
      assert_eq!(*lab.newest.borrow(), None);
      lab.task.abort();
      assert!(timeout(PATIENCE, lab.task).await.unwrap().unwrap_err().is_cancelled());
    }

    /// Mako says so too. The program itself is what the signature is for.
    #[tokio::test]
    async fn it_names_any_release_of_the_server_and_downloads_none() {
      for (version, fault) in [
        // This one is no newer than the agent that asks.
        (Updater::VERSION, Fault::None),
        ("99.9.9", Fault::None),
        ("99.9.9", Fault::MissingSystem),
        ("99.9.9", Fault::WrongSignature),
      ] {
        let releases = Releases::start();
        releases.offer(version, b"program", fault);
        let mut lab = Lab::start(&releases, &releases.key());
        timeout(PATIENCE, lab.newest.changed()).await.unwrap().unwrap();
        assert_eq!(lab.newest.borrow().as_deref(), Some(version));
        assert_eq!(releases.requests(), ["/latest.json"]);
      }
    }
  }

  mod follow_with {
    use std::sync::{Arc, Mutex};

    use pretty_assertions::assert_eq;
    use tokio::time::{advance, timeout};

    use super::*;

    /// Follows made-up looks, with a clock that goes on by itself when nothing else does.
    struct Lab {
      /// When it looked, in hours since the start.
      asked: watch::Receiver<Vec<u64>>,
      /// What a look finds.
      found: Arc<Mutex<Option<&'static str>>>,
      is_needed: watch::Sender<bool>,
      newest: watch::Receiver<Option<String>>,
    }

    impl Lab {
      fn start(found: Option<&'static str>, is_needed: bool) -> Self {
        let ((seen, asked), found) = (watch::channel(Vec::new()), Arc::new(Mutex::new(found)));
        let (tell, newest) = watch::channel(None);
        let (is_needed, needed) = watch::channel(is_needed);
        let (answer, started) = (found.clone(), Instant::now());
        let look = move || {
          seen.send_modify(|seen| seen.push(started.elapsed().as_secs() / 3600));
          std::future::ready(answer.lock().unwrap().map(str::to_owned))
        };
        tokio::spawn(follow_with(look, needed, tell));
        Self {
          asked,
          found,
          is_needed,
          newest,
        }
      }

      fn asked(&self) -> Vec<u64> {
        self.asked.borrow().clone()
      }

      fn find(&self, version: Option<&'static str>) {
        *self.found.lock().unwrap() = version;
      }

      /// The next version it learns.
      async fn learned(&mut self) -> Option<String> {
        timeout(DAY * 2, self.newest.changed()).await.unwrap().unwrap();
        self.newest.borrow_and_update().clone()
      }

      /// Waits until it looked so often.
      async fn looked(&mut self, count: usize) {
        let asked = self.asked.wait_for(|asked| asked.len() == count);
        timeout(DAY * 2, asked).await.unwrap().unwrap();
      }
    }

    /// Lets time pass. What is due has its turn in the next hour at the latest.
    async fn pass(time: Duration) {
      for _ in 0..time.as_secs() / 3600 {
        advance(HOUR).await;
      }
    }

    #[tokio::test(start_paused = true)]
    async fn it_asks_nothing_while_nobody_needs_it() {
      let mut lab = Lab::start(Some("1"), false);
      pass(3 * DAY).await;
      assert_eq!(lab.asked().len(), 0);
      lab.is_needed.send_replace(true);
      assert_eq!(lab.learned().await.as_deref(), Some("1"));
      lab.is_needed.send_replace(false);
      pass(3 * DAY).await;
      assert_eq!(lab.asked(), [72]);
      lab.find(Some("2"));
      lab.is_needed.send_replace(true);
      assert_eq!(lab.learned().await.as_deref(), Some("2"));
      // It looked a moment ago, so it does not look again.
      lab.is_needed.send_replace(false);
      pass(HOUR * 2).await;
      lab.is_needed.send_replace(true);
      pass(HOUR * 2).await;
      assert_eq!(lab.asked(), [72, 144]);
    }

    #[tokio::test(start_paused = true)]
    async fn it_keeps_what_it_knew_and_tries_again_after_an_hour() {
      let mut lab = Lab::start(None, true);
      lab.looked(1).await;
      assert_eq!((lab.asked(), lab.newest.borrow().clone()), (vec![0], None));
      lab.find(Some("1"));
      assert_eq!(lab.learned().await.as_deref(), Some("1"));
      lab.find(None);
      lab.looked(3).await;
      assert_eq!(lab.asked(), [0, 1, 25]);
      assert_eq!(lab.newest.borrow().as_deref(), Some("1"));
      lab.find(Some("2"));
      assert_eq!(lab.learned().await.as_deref(), Some("2"));
      assert_eq!(lab.asked(), [0, 1, 25, 26]);
    }

    #[tokio::test(start_paused = true)]
    async fn it_looks_soon_after_the_start_and_then_once_a_day() {
      let mut lab = Lab::start(Some("1"), true);
      assert_eq!(lab.learned().await.as_deref(), Some("1"));
      lab.find(Some("2"));
      assert_eq!(lab.learned().await.as_deref(), Some("2"));
      assert_eq!(lab.asked(), [0, 24]);
    }
  }
}
