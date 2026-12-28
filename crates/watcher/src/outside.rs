//! Calls the outside address every minute, so that a service there can tell when the watcher itself is gone.

use std::time::Duration;

use mako_model::Secret;
use tokio::{
  sync::watch,
  time::{Instant, MissedTickBehavior, interval},
};

use crate::call::{Answer, Call, Caller, Failure, Method};

const MINUTE: Duration = Duration::from_secs(60);
/// How long ago the part that decides about alerts may have taken its last step.
const STUCK: Duration = Duration::from_secs(30);

/// One call to the outside address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ping {
  /// The number of an answer that counts, or why none came.
  pub answer: Result<u16, Failure>,
  /// When it went out, in milliseconds since 1970.
  pub at: i64,
}

/// How the calls to the outside address go. A new address starts from nothing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Pings {
  /// When the first of the calls went out that have failed since the last good one.
  pub failing_since: Option<i64>,
  pub last: Option<Ping>,
}

impl Pings {
  fn add(&mut self, ping: Ping) {
    self.failing_since = ping.answer.is_err().then(|| self.failing_since.unwrap_or(ping.at));
    self.last = Some(ping);
  }
}

/// Calls the address every minute for as long as there is one. It ends when nobody can set an address any more.
///
/// `stepped` holds when the part that decides about alerts took its last step. Once that is too long ago, no call goes
/// out, so that the service raises the alarm. `clock` tells the time in milliseconds since 1970.
pub async fn follow(
  mut address: watch::Receiver<Option<Secret>>,
  stepped: watch::Receiver<Instant>,
  pings: watch::Sender<Pings>,
  clock: impl Fn() -> i64,
) {
  let caller = Caller::new();
  follow_with(&mut address, stepped, pings, clock, async |address| {
    ping(&caller, &address).await
  })
  .await;
}

async fn follow_with(
  address: &mut watch::Receiver<Option<Secret>>,
  stepped: watch::Receiver<Instant>,
  pings: watch::Sender<Pings>,
  clock: impl Fn() -> i64,
  call: impl AsyncFn(Secret) -> Result<u16, Failure>,
) {
  loop {
    let current = address.borrow_and_update().clone();
    pings.send_replace(Pings::default());
    let calls = async {
      match &current {
        Some(current) => repeat(current, stepped.clone(), &pings, &clock, &call).await,
        None => std::future::pending().await,
      }
    };
    // A new address ends the calls to the old one at once, also a call that has no answer yet.
    tokio::select! {
      () = calls => {}
      changed = address.wait_for(|address| *address != current) => if changed.is_err() {
        return;
      },
    }
  }
}

/// Asks for the address and nothing more. A redirect is no answer that counts, as with every call.
async fn ping(caller: &Caller, address: &Secret) -> Result<u16, Failure> {
  let answer = caller.send(Call::own(Method::Get, address.expose()), &[]).await;
  answer.and_then(Answer::success).map(|answer| answer.status)
}

/// Calls one address every minute, and never returns.
async fn repeat(
  address: &Secret,
  mut stepped: watch::Receiver<Instant>,
  pings: &watch::Sender<Pings>,
  clock: &impl Fn() -> i64,
  call: &impl AsyncFn(Secret) -> Result<u16, Failure>,
) {
  let mut minutes = interval(MINUTE);
  // After a sleep, one call goes out for all the minutes that were missed.
  minutes.set_missed_tick_behavior(MissedTickBehavior::Delay);
  loop {
    minutes.tick().await;
    if stepped.borrow_and_update().elapsed() >= STUCK {
      if stepped.wait_for(|at| at.elapsed() < STUCK).await.is_err() {
        // The part that decides is gone for good, and so are the calls.
        std::future::pending::<()>().await;
      }
      minutes.reset();
    }
    let at = clock();
    let answer = call(address.clone()).await;
    pings.send_modify(|pings| {
      pings.add(Ping {
        answer,
        at,
      });
    });
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  mod follow {
    use std::{cell::RefCell, rc::Rc};

    use pretty_assertions::assert_eq;
    use tokio::{
      task::{LocalSet, spawn_local},
      time::{advance, sleep},
    };

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// The calls of a test: how many seconds after its start each went out, and to which address.
    type Calls = Rc<RefCell<Vec<(u64, String)>>>;

    struct Lab {
      address: watch::Sender<Option<Secret>>,
      calls: Calls,
      pings: watch::Receiver<Pings>,
      stepped: watch::Sender<Instant>,
    }

    impl Lab {
      /// Follows an address where each call takes so long and gets this answer.
      fn start(address: Option<&str>, takes: Duration, answer: Result<u16, Failure>) -> Self {
        let (address, mut addresses) = watch::channel(address.map(Secret::new));
        let (stepped, steps) = watch::channel(Instant::now());
        let (tell, pings) = watch::channel(Pings::default());
        let calls = Calls::default();
        let (seen, start) = (calls.clone(), Instant::now());
        spawn_local(async move {
          let clock = || start.elapsed().as_millis() as i64;
          let call = async |address: Secret| {
            seen
              .borrow_mut()
              .push((start.elapsed().as_secs(), address.expose().to_owned()));
            sleep(takes).await;
            answer
          };
          follow_with(&mut addresses, steps, tell, clock, call).await;
        });
        Self {
          address,
          calls,
          pings,
          stepped,
        }
      }

      /// Lets time pass while the part that decides takes its steps.
      async fn run(&self, seconds: u32) {
        for _ in 0..seconds {
          self.stepped.send_replace(Instant::now());
          sleep(SECOND).await;
        }
      }

      fn times(&self) -> Vec<u64> {
        self.calls.borrow().iter().map(|(at, _)| *at).collect()
      }
    }

    #[tokio::test(start_paused = true)]
    async fn it_calls_a_new_address_at_once_and_the_old_one_no_more() {
      let test = async {
        let lab = Lab::start(None, SECOND * 5, Ok(200));
        lab.run(100).await;
        assert!(lab.times().is_empty());
        lab.address.send_replace(Some(Secret::new("a")));
        lab.run(2).await;
        // The call to the first one still waits for its answer, which no longer counts.
        lab.address.send_replace(Some(Secret::new("b")));
        lab.run(61).await;
        assert_eq!(lab.pings.borrow().last.unwrap().at, 102_000);
        lab.address.send_replace(Some(Secret::new("b")));
        lab.run(1).await;
        lab.address.send_replace(None);
        lab.run(200).await;
        let expected = [(100, "a"), (102, "b"), (162, "b")];
        assert_eq!(
          *lab.calls.borrow(),
          expected.map(|(at, address)| (at, address.to_owned()))
        );
        assert_eq!(*lab.pings.borrow(), Pings::default());
      };
      LocalSet::new().run_until(test).await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_calls_at_once_and_then_every_minute_whatever_the_answer_takes() {
      for (takes, answer) in [
        (Duration::ZERO, Ok(200)),
        (SECOND * 10, Ok(204)),
        (SECOND * 10, Err(Failure::NoAnswer)),
      ] {
        let test = async {
          let lab = Lab::start(Some("a"), takes, answer);
          lab.run(200).await;
          assert_eq!(lab.times(), [0, 60, 120, 180]);
          let expected = Pings {
            failing_since: answer.is_err().then_some(0),
            last: Some(Ping {
              answer,
              at: 180_000,
            }),
          };
          assert_eq!(*lab.pings.borrow(), expected);
        };
        LocalSet::new().run_until(test).await;
      }
    }

    #[tokio::test(start_paused = true)]
    async fn it_calls_once_after_a_sleep() {
      let test = async {
        let lab = Lab::start(Some("a"), Duration::ZERO, Ok(200));
        lab.run(10).await;
        advance(MINUTE * 30).await;
        lab.run(100).await;
        assert_eq!(lab.times(), [0, 1810, 1870]);
      };
      LocalSet::new().run_until(test).await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_stops_with_the_part_that_decides() {
      let test = async {
        let mut lab = Lab::start(Some("a"), Duration::ZERO, Ok(200));
        lab.run(50).await;
        // The last step was 11 seconds before this call, and 71 before the next.
        sleep(SECOND * 200).await;
        assert_eq!(lab.times(), [0, 60]);
        lab.run(70).await;
        assert_eq!(lab.times(), [0, 60, 250, 310]);
        // It is gone for good.
        lab.stepped = watch::channel(Instant::now()).0;
        sleep(MINUTE * 10).await;
        assert_eq!(lab.times(), [0, 60, 250, 310]);
      };
      LocalSet::new().run_until(test).await;
    }
  }

  mod ping {
    use std::net::TcpListener;

    use mako_stand_in::{Certificate, Reply, Site};
    use pretty_assertions::assert_eq;

    use super::*;

    async fn call(site: &Site, path: &str) -> Result<u16, Failure> {
      let address = site.url().replace("://", "://sam:pw@") + path;
      ping(&Caller::new(), &Secret::new(address)).await
    }

    #[tokio::test]
    async fn it_asks_any_address_and_says_nothing_else() {
      let mut sites = vec![
        Site::http(),
        Site::https(Certificate::SelfSigned),
        Site::https(Certificate::OtherName),
      ];
      // Some build machines have no IPv6.
      if TcpListener::bind("[::1]:0").is_ok() {
        sites.push(Site::start("[::1]:0", None));
      }
      for site in sites {
        assert_eq!(call(&site, "/ping/PLACEHOLDER?a=b").await, Ok(200));
        let request = site.requests().remove(0);
        assert_eq!(
          (request.method.as_str(), request.path.as_str()),
          ("GET", "/ping/PLACEHOLDER?a=b")
        );
        assert!(request.body.is_empty());
        let mut headers: Vec<_> = request.headers.iter().map(|(name, _)| name.as_str()).collect();
        headers.sort_unstable();
        assert_eq!(headers, ["accept", "authorization", "host", "user-agent"]);
      }
    }

    #[tokio::test]
    async fn it_takes_only_200_to_299_for_an_answer() {
      let site = Site::http();
      site.answer([
        Reply::status(299),
        Reply::status(404),
        Reply::redirect(&site.url()),
        Reply::Hangup,
      ]);
      let mut answers = Vec::new();
      for _ in 0..4 {
        answers.push(call(&site, "/").await);
      }
      let expected = [
        Ok(299),
        Err(Failure::Status(404)),
        Err(Failure::Redirect),
        Err(Failure::NoAnswer),
      ];
      assert_eq!(answers, expected);
    }
  }

  mod pings {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_knows_since_when_it_fails() {
      let mut pings = Pings::default();
      let mut since = |answer, at| {
        pings.add(Ping {
          answer,
          at,
        });
        pings.failing_since
      };
      assert_eq!(since(Ok(200), 1), None);
      assert_eq!(since(Err(Failure::NoAnswer), 2), Some(2));
      assert_eq!(since(Err(Failure::Status(500)), 3), Some(2));
      assert_eq!(since(Ok(200), 4), None);
      assert_eq!(since(Err(Failure::NoAnswer), 5), Some(5));
    }
  }
}
