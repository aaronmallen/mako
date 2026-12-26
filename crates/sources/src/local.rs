use std::time::Duration;

use mako_collector::Collector;
use tokio::sync::mpsc;

use crate::{Error, Event, source::Reporter};

const INTERVAL: Duration = Duration::from_secs(1);

/// Reads the computer Mako runs on, from a thread that ends when nobody listens.
pub async fn run(reporter: &mut Reporter) -> Result<(), Error> {
  let (sender, mut receiver) = mpsc::channel(1);
  std::thread::spawn(move || {
    let mut collector = match Collector::new() {
      Ok(collector) => collector,
      Err(error) => {
        let _ = sender.blocking_send(Err(Error::Local(error.to_string())));
        return;
      }
    };
    loop {
      std::thread::sleep(INTERVAL);
      if sender.blocking_send(Ok(collector.snapshot())).is_err() {
        return;
      }
    }
  });
  let mut connected = false;
  while let Some(snapshot) = receiver.recv().await {
    let snapshot = snapshot?;
    if !connected {
      reporter.send(Event::Connected("read directly · no agent".into()));
      connected = true;
    }
    reporter.send(Event::Snapshot(Box::new(snapshot)));
  }
  Err(Error::Closed)
}

#[cfg(test)]
mod tests {
  use std::time::Duration;

  use mako_config::{Host, SourceType};
  use tokio::{sync::mpsc, time::timeout};

  use crate::{Event, Source};

  mod run {
    use super::*;

    #[tokio::test]
    async fn it_reads_the_computer_it_runs_on() {
      let (sender, mut receiver) = mpsc::unbounded_channel();
      let source = Source::new(Host::new("desk", "", SourceType::Local).unwrap());
      let task = tokio::spawn(source.run(sender));
      let mut next = async || {
        timeout(Duration::from_secs(20), receiver.recv())
          .await
          .unwrap()
          .unwrap()
      };
      assert!(matches!(next().await, Event::Connected(detail) if detail == "read directly · no agent"));
      let Event::Snapshot(snapshot) = next().await else {
        panic!("no snapshot");
      };
      assert!(snapshot.core_count() > 0 && snapshot.memory().total() > 0);
      task.abort();
    }
  }
}
