use std::{
  net::{SocketAddr, TcpListener, TcpStream},
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
  thread::JoinHandle,
  time::Duration,
};

/// Takes connections in a thread of its own. Once this is dropped, that thread has ended and the port is free.
pub struct Acceptor {
  address: SocketAddr,
  is_done: Arc<AtomicBool>,
  thread: Option<JoinHandle<()>>,
}

impl Acceptor {
  /// Gives each connection to `serve`, in one more thread that can outlive this. Each read and write there has the
  /// patience of the limits, until `serve` calls `wait_for_ever`. A connection over the limit of threads ends at once.
  pub fn start(listener: TcpListener, limits: Limits, serve: impl Fn(TcpStream) + Clone + Send + 'static) -> Self {
    let address = listener.local_addr().unwrap();
    let is_done = Arc::<AtomicBool>::default();
    let done = is_done.clone();
    let thread = std::thread::spawn(move || {
      // Each thread holds one more, and this one the first.
      let slots = Arc::new(());
      for stream in listener.incoming() {
        if done.load(Ordering::SeqCst) {
          return;
        }
        if let Ok(stream) = stream
          && Arc::strong_count(&slots) <= limits.threads
          && set_patience(&stream, Some(limits.patience)).is_ok()
        {
          let (serve, slot) = (serve.clone(), slots.clone());
          std::thread::spawn(move || {
            let _slot = slot;
            serve(stream);
          });
        }
      }
    });
    Self {
      address,
      is_done,
      thread: Some(thread),
    }
  }
}

impl Drop for Acceptor {
  fn drop(&mut self) {
    self.is_done.store(true, Ordering::SeqCst);
    // The thread looks only when somebody connects. Without that it would never end, and neither would the test.
    if TcpStream::connect(self.address).is_ok()
      && let Some(thread) = self.thread.take()
    {
      let _ = thread.join();
    }
  }
}

/// What a server takes from its clients.
#[derive(Clone, Copy)]
pub struct Limits {
  /// How long a client may say nothing before its request is whole.
  pub patience: Duration,
  /// How many connections there may be at once.
  pub threads: usize,
}

impl Default for Limits {
  fn default() -> Self {
    Self {
      patience: Duration::from_secs(60),
      threads: 256,
    }
  }
}

/// Lets a client take its time once its request is whole, since some replies wait for it.
pub fn wait_for_ever(stream: &TcpStream) -> std::io::Result<()> {
  set_patience(stream, None)
}

fn set_patience(stream: &TcpStream, patience: Option<Duration>) -> std::io::Result<()> {
  stream.set_read_timeout(patience)?;
  stream.set_write_timeout(patience)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod acceptor {
    use super::*;

    mod drop {
      use std::sync::atomic::AtomicUsize;

      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_ends_the_thread_and_serves_nothing_more() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let served = Arc::<AtomicUsize>::default();
        let acceptor = Acceptor::start(listener, Limits::default(), {
          let served = served.clone();
          move |_| {
            served.fetch_add(1, Ordering::SeqCst);
          }
        });
        std::mem::drop(acceptor);
        // The thread held the other one.
        assert_eq!(Arc::strong_count(&served), 1);
        assert_eq!(served.load(Ordering::SeqCst), 0);
      }

      #[test]
      fn it_ends_while_every_thread_is_taken() {
        let limits = Limits {
          threads: 1,
          ..Limits::default()
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, served) = std::sync::mpsc::channel();
        let acceptor = Acceptor::start(listener, limits, move |stream| {
          sender.send(()).unwrap();
          wait_for_ever(&stream).unwrap();
          crate::wait(stream).ok();
        });
        let _first = TcpStream::connect(address).unwrap();
        served.recv().unwrap();
        // The server ends the second one, since the first has the only thread.
        crate::wait(TcpStream::connect(address).unwrap()).ok();
        std::mem::drop(acceptor);
        assert!(served.try_recv().is_err());
      }
    }

    mod start {
      use std::time::Instant;

      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_each_connection_the_patience_and_gets_its_thread_back() {
        let patience = Duration::from_secs(7);
        let limits = Limits {
          patience,
          threads: 1,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let _acceptor = Acceptor::start(listener, limits, move |stream| {
          let patience = [stream.read_timeout(), stream.write_timeout()];
          sender.send(patience.map(Result::unwrap)).unwrap();
        });
        let (begun, mut served) = (Instant::now(), Vec::new());
        while served.len() < 3 {
          // Only ends a test that hangs.
          assert!(
            begun.elapsed() < Duration::from_secs(60),
            "{} connections",
            served.len()
          );
          // The server ends it at once while the one before still has the thread.
          crate::wait(TcpStream::connect(address).unwrap()).ok();
          served.extend(receiver.try_iter());
        }
        assert_eq!(served, [[Some(patience); 2]; 3]);
      }
    }
  }
}
