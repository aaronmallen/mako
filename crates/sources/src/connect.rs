//! Connects to a host by its name, which can stand for several addresses.

use std::{io, net::SocketAddr, time::Duration};

use tokio::{
  net::{TcpStream, lookup_host},
  task::JoinSet,
  time::sleep,
};

/// How long each address may try alone before the next one joins in.
const STAGGER: Duration = Duration::from_millis(250);

/// Connects to the address and port in `place`. An address that says nothing holds up no other one, and the first that
/// answers wins. The caller sets the deadline.
pub async fn tcp(place: &str) -> io::Result<TcpStream> {
  let mut tries = JoinSet::new();
  for (count, address) in (0..).zip(addresses(place).await?) {
    tries.spawn(async move {
      sleep(STAGGER * count).await;
      try_one(address).await
    });
  }
  let mut last = io::Error::new(io::ErrorKind::NotFound, "this name has no address");
  while let Some(result) = tries.join_next().await {
    match result.map_err(io::Error::other)? {
      Ok(stream) => {
        stream.set_nodelay(true)?;
        return Ok(stream);
      }
      Err(error) => last = error,
    }
  }
  Err(last)
}

async fn addresses(place: &str) -> io::Result<Vec<SocketAddr>> {
  #[cfg(test)]
  if let Some((DUAL_STACK, port)) = place.rsplit_once(':') {
    let port = port.parse().unwrap();
    let stalled = STALLED.map(|address| (address, port).into());
    return Ok([&stalled[..], &[([127, 0, 0, 1], port).into()]].concat());
  }
  Ok(lookup_host(place).await?.collect())
}

async fn try_one(address: SocketAddr) -> io::Result<TcpStream> {
  #[cfg(test)]
  if STALLED.iter().any(|stalled| address.ip() == *stalled) {
    return std::future::pending().await;
  }
  TcpStream::connect(address).await
}

/// A name that stands for two IPv6 addresses that never answer, and then for this computer.
#[cfg(test)]
pub const DUAL_STACK: &str = "dual-stack.test";
/// Addresses that lead nowhere.
#[cfg(test)]
const STALLED: [std::net::Ipv6Addr; 2] = [
  std::net::Ipv6Addr::new(0x100, 0, 0, 0, 0, 0, 0, 1),
  std::net::Ipv6Addr::new(0x100, 0, 0, 0, 0, 0, 0, 2),
];

/// An address that refuses each connection for as long as the caller holds the other value. It is the near end of an
/// open connection, so no other program gets its port meanwhile.
#[cfg(test)]
pub async fn refusing() -> ((tokio::net::TcpListener, TcpStream), String) {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let stream = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
  let place = stream.local_addr().unwrap().to_string();
  ((listener, stream), place)
}

#[cfg(test)]
mod tests {
  use super::*;

  mod tcp {
    use pretty_assertions::assert_eq;
    use tokio::{net::TcpListener, time::timeout};

    use super::*;
    use crate::clock::LONG;

    #[tokio::test]
    async fn it_gives_the_error_when_every_address_refuses() {
      let (_connection, place) = refusing().await;
      let error = tcp(&place).await.unwrap_err();
      assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
    }

    #[tokio::test]
    async fn it_goes_past_addresses_that_do_not_answer() {
      let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
      let address = listener.local_addr().unwrap();
      let place = format!("{DUAL_STACK}:{}", address.port());
      let stream = timeout(LONG, tcp(&place)).await.unwrap().unwrap();
      assert_eq!(stream.peer_addr().unwrap(), address);
    }
  }
}
