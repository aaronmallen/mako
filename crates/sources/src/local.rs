use std::time::Duration;

use mako_collector::{Collector, inventory};
use mako_model::Inventory;
use tokio::{
  pin,
  sync::{mpsc, oneshot},
};

use crate::{
  Error, Event,
  source::{Looks, Reporter},
};

const INTERVAL: Duration = Duration::from_secs(1);

/// Reads the computer Mako runs on, from a thread that ends when nobody listens. A watcher gets no processes, since no
/// alert reads them.
pub async fn run(reporter: &mut Reporter) -> Result<(), Error> {
  let (sender, mut receiver) = mpsc::channel(1);
  let has_processes = !reporter.is_watcher();
  std::thread::spawn(move || {
    let mut collector = match Collector::new(has_processes) {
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
  let next = look(reporter.looks());
  pin!(next);
  loop {
    tokio::select! {
      snapshot = receiver.recv() => {
        let snapshot = snapshot.ok_or(Error::Closed)??;
        if !connected {
          reporter.send(Event::Connected("read directly · no agent".into()));
          connected = true;
        }
        reporter.send(Event::Snapshot(Box::new(snapshot)));
      }
      result = &mut next, if connected => {
        reporter.look(result);
        next.set(look(reporter.looks()));
      }
    }
  }
}

/// Looks at this computer when that is due, from a thread, so that Mako can quit in the middle.
async fn look(looks: Looks) -> Result<Inventory, String> {
  looks.due().await;
  let (sender, receiver) = oneshot::channel();
  std::thread::spawn(move || {
    let _ = sender.send(inventory::read());
  });
  let result = receiver.await.map_err(|_| "the look broke off")?;
  result.map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
  use mako_model::{SourceType, Target};
  use tokio::time::timeout;

  use super::*;
  use crate::Source;

  mod run {
    use super::*;

    #[tokio::test]
    async fn it_reads_the_computer_it_runs_on() {
      let (sender, mut receiver) = mpsc::unbounded_channel();
      let source = Source::new(Target::new("desk", "", SourceType::Local));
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
