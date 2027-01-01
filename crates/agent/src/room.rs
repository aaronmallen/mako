//! Which connections the agent keeps when there are too many, and how much the log says about them.

use std::{
  collections::HashMap,
  net::IpAddr,
  sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
  },
  time::Duration,
};

use tokio::{
  sync::{Notify, OwnedSemaphorePermit, Semaphore},
  time::sleep,
};

/// Each Mako has one or two, and nothing keeps strangers from opening more.
pub const LIMIT: usize = 32;
/// How many lines about connections the log gets in one `SPAN`.
const LINES: usize = 10;
const SPAN: Duration = Duration::from_secs(60);

/// One connection that has a place.
struct Entry {
  /// A later connection has a higher one.
  id: u64,
  leave: Arc<Notify>,
  network: Network,
  stage: Arc<AtomicU8>,
}

/// The lines about connections in the log. A stranger can come and go all day, and must not fill the disk.
#[derive(Clone)]
pub struct Log {
  count: Arc<Mutex<usize>>,
  write: fn(&str),
}

impl Log {
  pub fn new(write: fn(&str)) -> Self {
    Self {
      count: Arc::default(),
      write,
    }
  }

  /// Writes a line, or only counts it when there were enough lately. It needs the runtime.
  pub fn line(&self, text: &str) {
    let mut count = self.count.lock().unwrap();
    *count += 1;
    if *count == 1 {
      tokio::spawn(self.clone().sum_up());
    }
    if *count <= LINES {
      (self.write)(text);
    }
  }

  async fn sum_up(self) {
    sleep(SPAN).await;
    let count = std::mem::take(&mut *self.count.lock().unwrap());
    if count > LINES {
      (self.write)(&format!("{} more lines about connections in one minute", count - LINES));
    }
  }
}

/// What counts as one address: an IPv4 address, or the first half of an IPv6 address, which one computer can have all of.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Network {
  V4([u8; 4]),
  V6([u16; 4]),
}

impl From<IpAddr> for Network {
  fn from(address: IpAddr) -> Self {
    match address.to_canonical() {
      IpAddr::V4(address) => Self::V4(address.octets()),
      IpAddr::V6(address) => {
        let [a, b, c, d, ..] = address.segments();
        Self::V6([a, b, c, d])
      }
    }
  }
}

/// The place of one connection, which is free again once this goes.
pub struct Place {
  _slot: OwnedSemaphorePermit,
  entries: Arc<Mutex<Vec<Entry>>>,
  id: u64,
  leave: Arc<Notify>,
  stage: Arc<AtomicU8>,
}

impl Place {
  /// Waits until another connection gets this place. The connection then has to end at once.
  pub async fn lost(&self) {
    self.leave.notified().await;
  }

  /// Notes how far this connection has come.
  pub fn reach(&self, stage: Stage) {
    self.stage.store(stage as u8, Ordering::Relaxed);
  }
}

impl Drop for Place {
  fn drop(&mut self) {
    self.entries.lock().unwrap().retain(|entry| entry.id != self.id);
  }
}

/// All places for connections.
pub struct Room {
  entries: Arc<Mutex<Vec<Entry>>>,
  next: u64,
  slots: Arc<Semaphore>,
}

impl Room {
  pub fn new() -> Self {
    Self {
      entries: Arc::default(),
      next: 0,
      slots: Arc::new(Semaphore::new(LIMIT)),
    }
  }

  /// Finds a place for a new connection from this address, or gives nothing. When all are taken, one of the address with
  /// the most connections has to go, and this waits until it is gone.
  pub async fn admit(&mut self, address: IpAddr) -> Option<Place> {
    let network = Network::from(address);
    {
      let entries = self.entries.lock().unwrap();
      if entries.len() >= LIMIT {
        entries[find_loser(&entries, network)?].leave.notify_one();
      }
    }
    let slot = self.slots.clone().acquire_owned().await.ok()?;
    self.next += 1;
    let (leave, stage) = (Arc::<Notify>::default(), Arc::<AtomicU8>::default());
    self.entries.lock().unwrap().push(Entry {
      id: self.next,
      leave: leave.clone(),
      network,
      stage: stage.clone(),
    });
    Some(Place {
      entries: self.entries.clone(),
      id: self.next,
      leave,
      stage,
      _slot: slot,
    })
  }

  /// Waits until every connection has ended.
  pub async fn empty(&self) {
    let _ = self.slots.acquire_many(LIMIT as u32).await;
  }
}

/// How much a connection has said. A new one has said nothing.
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub enum Stage {
  Greeted = 2,
  Secured = 1,
}

/// The connection that has to go for a new one, or nothing when that is the new one itself. The new one counts for its
/// own address, so no address can take a place that brings it above the others. Of one address the connection that said
/// the least goes, and of those the newest. So whoever was there first and speaks stays.
fn find_loser(entries: &[Entry], new: Network) -> Option<usize> {
  let mut counts = HashMap::from([(new, 1)]);
  for entry in entries {
    *counts.entry(entry.network).or_default() += 1;
  }
  let most = counts.values().max()?;
  if counts[&new] == *most {
    return None;
  }
  let losers = entries.iter().enumerate();
  losers
    .filter(|(_, entry)| counts[&entry.network] == *most)
    .min_by_key(|(_, entry)| (entry.stage.load(Ordering::Relaxed), std::cmp::Reverse(entry.id)))
    .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn address(text: &str) -> IpAddr {
    text.parse().unwrap()
  }

  mod log {
    use super::*;

    mod line {
      use pretty_assertions::assert_eq;

      use super::*;

      static LINES_WRITTEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

      /// Lets more than a minute pass, and then the log say what it has to.
      async fn pass() {
        // It starts to count the time only now.
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(61)).await;
        tokio::task::yield_now().await;
      }

      #[tokio::test(start_paused = true)]
      async fn it_writes_ten_in_a_minute_and_then_counts_the_rest() {
        let log = Log::new(|text| LINES_WRITTEN.lock().unwrap().push(text.into()));
        let written = || std::mem::take(&mut *LINES_WRITTEN.lock().unwrap());
        for _ in 0..3 {
          for _ in 0..1000 {
            log.line("somebody came");
          }
          assert_eq!(written(), ["somebody came"; 10]);
          pass().await;
          assert_eq!(written(), ["990 more lines about connections in one minute"]);
        }
        log.line("somebody came");
        pass().await;
        assert_eq!(written(), ["somebody came"]);
      }
    }
  }

  mod network {
    use super::*;

    mod from {
      use pretty_assertions::{assert_eq, assert_ne};

      use super::*;

      #[test]
      fn it_takes_all_addresses_of_one_computer_as_one() {
        let network = |text| Network::from(address(text));
        assert_eq!(network("192.0.2.1"), network("::ffff:192.0.2.1"));
        assert_ne!(network("192.0.2.1"), network("192.0.2.2"));
        assert_eq!(network("2001:db8:1:2::1"), network("2001:db8:1:2:ffff:3:4:5"));
        assert_ne!(network("2001:db8:1:2::1"), network("2001:db8:1:3::1"));
        assert_ne!(network("127.0.0.1"), network("::1"));
      }
    }
  }

  mod room {
    use super::*;

    mod admit {
      use pretty_assertions::assert_eq;

      use super::*;

      /// Keeps a place until the room wants it back, and says then that it did.
      fn hold(place: Place) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move { place.lost().await })
      }

      #[tokio::test]
      async fn it_drops_the_new_one_when_every_address_has_one() {
        let mut room = Room::new();
        let mut held = Vec::new();
        for last in 0..LIMIT {
          held.push(hold(room.admit(address(&format!("192.0.2.{last}"))).await.unwrap()));
        }
        assert!(room.admit(address("192.0.2.99")).await.is_none());
        assert!(room.admit(address("192.0.2.1")).await.is_none());
        assert!(held.iter().all(|task| !task.is_finished()));
      }

      /// The address in this test opens connections for as long as somebody would ask for approval.
      #[tokio::test]
      async fn it_keeps_who_was_there_first_and_speaks() {
        let mut room = Room::new();
        let stranger = address("192.0.2.1");
        let mut first = Vec::new();
        for _ in 0..2 {
          let place = room.admit(stranger).await.unwrap();
          place.reach(Stage::Greeted);
          first.push(hold(place));
        }
        let mut strangers = Vec::new();
        for index in 0..100_000 {
          if let Some(place) = room.admit(stranger).await {
            match index % 3 {
              0 => {}
              1 => place.reach(Stage::Secured),
              _ => place.reach(Stage::Greeted),
            }
            strangers.push(hold(place));
          }
          if index % 1000 == 0 {
            // Others make the address give up one after the other, and leave again.
            let other = room.admit(address("192.0.2.2")).await.unwrap();
            drop(other);
          }
        }
        assert!(first.iter().all(|task| !task.is_finished()));
        assert!(strangers.iter().any(tokio::task::JoinHandle::is_finished));
      }

      #[tokio::test]
      async fn it_takes_a_place_from_the_address_with_the_most() {
        let mut room = Room::new();
        let (stranger, other) = (address("192.0.2.1"), address("2001:db8::1"));
        let mut strangers = Vec::new();
        for index in 0..LIMIT {
          let place = room.admit(stranger).await.unwrap();
          place.reach(if index == 7 { Stage::Secured } else { Stage::Greeted });
          strangers.push(hold(place));
        }
        let mut others = Vec::new();
        // The one that said the least goes first, and then the newest ones.
        let mut gone = Vec::new();
        for loser in [7, 31, 30, 29] {
          others.push(hold(room.admit(other).await.unwrap()));
          gone.push(loser);
          assert_eq!(room.entries.lock().unwrap().len(), LIMIT);
          assert!(room.admit(stranger).await.is_none());
          // Only ends a test that hangs.
          let left = tokio::time::timeout(Duration::from_secs(60), &mut strangers[loser]).await;
          left.expect("another one went").unwrap();
          for (index, task) in strangers.iter().enumerate() {
            assert_eq!(task.is_finished(), gone.contains(&index), "{index}");
          }
        }
        // It ends when both have as many.
        while let Some(place) = room.admit(other).await {
          others.push(hold(place));
        }
        assert_eq!(others.len(), LIMIT / 2);
        assert!(others.iter().all(|task| !task.is_finished()));
      }
    }
  }
}
