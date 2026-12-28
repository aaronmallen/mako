use std::{process::Stdio, time::Duration};

use mako_collector::{Parser, SCRIPT};
use mako_model::Target;
use tokio::{
  io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
  process::Command,
  time::timeout,
};

use crate::{Error, Event, source::Reporter};

pub async fn run(host: &Target, reporter: &mut Reporter) -> Result<(), Error> {
  let (destination, port) = host.endpoint()?;
  let mut command = Command::new("ssh");
  command.args([
    "-T",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ServerAliveCountMax=2",
    "-o",
    "ServerAliveInterval=10",
    "-o",
    "StrictHostKeyChecking=accept-new",
  ]);
  if let Some(port) = port {
    command.args(["-p", &port.to_string()]);
  }
  #[cfg(windows)]
  command.creation_flags(0x0800_0000);
  let mut child = command
    .args(["--", &destination, "sh -s"])
    .kill_on_drop(true)
    .stderr(Stdio::piped())
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .spawn()?;
  let (Some(mut stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
  else {
    return Err(Error::Closed);
  };
  let complaint = tokio::spawn(async move {
    let mut text = String::new();
    let _ = stderr.take(64 * 1024).read_to_string(&mut text).await;
    text
  });
  if stdin.write_all(SCRIPT.as_bytes()).await.is_ok() {
    let _ = stdin.shutdown().await;
  }
  drop(stdin);
  let mut lines = BufReader::new(stdout).lines();
  let mut parser = Parser::default();
  let mut connected = false;
  while let Some(line) = timeout(Duration::from_secs(45), lines.next_line()).await?? {
    if let Some(snapshot) = parser.push(line)? {
      if !connected {
        reporter.send(Event::Connected("key login · polls every 2s".into()));
        connected = true;
      }
      reporter.send(Event::Snapshot(Box::new(snapshot)));
    }
  }
  let complaint = timeout(Duration::from_secs(5), complaint).await?.unwrap_or_default();
  Err(Error::Ssh(
    complaint
      .lines()
      .map(str::trim)
      .rfind(|line| !line.is_empty())
      .unwrap_or("connection closed")
      .to_owned(),
  ))
}
