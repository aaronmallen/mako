use std::{
  net::{SocketAddr, TcpListener, TcpStream},
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
  thread::JoinHandle,
};

/// Takes connections in a thread of its own. Once this is dropped, that thread has ended and the port is free.
pub struct Acceptor {
  address: SocketAddr,
  is_done: Arc<AtomicBool>,
  thread: Option<JoinHandle<()>>,
}

impl Acceptor {
  /// Gives each connection to `serve`, in one more thread that can outlive this.
  pub fn start(listener: TcpListener, serve: impl Fn(TcpStream) + Clone + Send + 'static) -> Self {
    let address = listener.local_addr().unwrap();
    let is_done = Arc::<AtomicBool>::default();
    let done = is_done.clone();
    let thread = std::thread::spawn(move || {
      for stream in listener.incoming() {
        if done.load(Ordering::SeqCst) {
          return;
        }
        if let Ok(stream) = stream {
          let serve = serve.clone();
          std::thread::spawn(move || serve(stream));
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
      fn it_frees_the_port_and_ends_the_thread() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let served = Arc::<AtomicUsize>::default();
        let acceptor = Acceptor::start(listener, {
          let served = served.clone();
          move |_| {
            served.fetch_add(1, Ordering::SeqCst);
          }
        });
        std::mem::drop(acceptor);
        assert!(TcpStream::connect(address).is_err());
        // The thread held the other one.
        assert_eq!(Arc::strong_count(&served), 1);
        assert_eq!(served.load(Ordering::SeqCst), 0);
      }
    }
  }
}
