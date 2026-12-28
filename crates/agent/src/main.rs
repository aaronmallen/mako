#[cfg_attr(not(test), expect(dead_code, reason = "nothing adds to the list yet"))]
mod approvals;
#[cfg_attr(not(test), expect(dead_code, reason = "no command asks anything yet"))]
mod control;
mod error;
mod folder;
mod identity;
#[cfg_attr(not(test), expect(dead_code, reason = "no command answers a request yet"))]
mod requests;
mod rights;
mod ring_buffer;
mod sampler;
mod server;
mod update;
mod visitor;

use std::{
  net::{IpAddr, Ipv6Addr, SocketAddr},
  path::PathBuf,
  process::ExitCode,
  time::Duration,
};

use approvals::Approvals;
use clap::{Parser, Subcommand};
use control::Control;
use error::Error;
use identity::Identity;
use mako_model::UpdateOrders;
use mako_updater::Updater;
use requests::Requests;
use update::Orders;

/// Serves this host's stats to Mako.
#[derive(Parser)]
#[command(version)]
struct Cli {
  #[command(subcommand)]
  command: Option<Command>,
  /// The folder that holds the certificate and the last seven days of readings
  #[arg(env = "MAKO_AGENT_STATE", global = true, long, value_name = "FOLDER")]
  state: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
  /// Serve stats until stopped (the default)
  Run(Run),
  /// Print the token that Mako 26.12.1 asks for
  #[command(hide = true)]
  Token,
  /// Install the newest version now, also with --no-update; restart the agent to run it
  Update,
}

#[derive(Parser)]
struct Run {
  /// The address and port to listen on
  #[arg(default_value_t = every_address(), env = "MAKO_AGENT_LISTEN", long)]
  listen: SocketAddr,
  /// Refuse the order to update that Mako can send; without this, anyone who can reach the port can send it
  #[arg(env = "MAKO_AGENT_NO_UPDATE", long)]
  no_update: bool,
}

fn every_address() -> SocketAddr {
  SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), mako_model::AGENT_PORT)
}

fn fail(error: &Error) -> ExitCode {
  eprintln!("mako-agent: {error}");
  ExitCode::FAILURE
}

fn main() -> ExitCode {
  if let Ok(program) = std::env::current_exe() {
    mako_updater::follow(&program);
  }
  let runtime = match tokio::runtime::Runtime::new() {
    Ok(runtime) => runtime,
    Err(error) => return fail(&error.into()),
  };
  let result = runtime.block_on(run(Cli::parse()));
  // Everything the old version holds, such as its port, must be free before the new one starts.
  runtime.shutdown_timeout(Duration::from_secs(5));
  match result {
    Ok(None) => ExitCode::SUCCESS,
    Ok(Some(program)) => mako_updater::start(&program).unwrap_or_else(|error| fail(&error.into())),
    Err(error) => fail(&error),
  }
}

/// Does what the command line asks. It returns a program when an update put a new version there to start.
async fn run(cli: Cli) -> Result<Option<PathBuf>, Error> {
  let folder = match cli.state {
    Some(folder) => folder,
    None => dir_spec::state_home().ok_or(Error::NoStateFolder)?.join("mako-agent"),
  };
  // With no command, this reads the environment for `run` too.
  let command = match cli.command {
    Some(command) => command,
    None => Command::Run(Run::parse_from(["mako-agent"])),
  };
  match command {
    Command::Run(Run {
      listen,
      no_update,
    }) => {
      let identity = Identity::load(&folder)?;
      let listener = server::bind(listen)?;
      eprintln!("mako-agent {} listens on {listen}", Updater::VERSION);
      // This agent holds the folder until this function returns, so that the version after an update can have it.
      // Without a way to confirm one, there is no approval to offer.
      let (hold, control) = match folder::hold(&folder) {
        Ok(hold) => match Control::open(&hold.folder).await {
          Ok(control) => (Ok(hold), Some(control)),
          Err(refusal) => (Err(refusal), None),
        },
        Err(refusal) => (Err(refusal), None),
      };
      let approvals = Approvals::open(hold);
      if let Some(control) = control {
        tokio::spawn(control.serve(approvals.clone()));
      }
      if let Some(refusal) = approvals.refusal() {
        eprintln!("mako-agent: offering no approval: {refusal}");
      }
      let requests = Requests::new(&approvals, mako_model::fingerprint(&identity.certificate));
      let samples = sampler::start(&folder)?;
      let updater = (!no_update).then(Updater::agent);
      let orders = Orders::new(match &updater {
        None => UpdateOrders::Off,
        Some(updater) if updater.can_install() => UpdateOrders::Accepted,
        Some(_) => UpdateOrders::Impossible,
      });
      let updater = updater.filter(Updater::can_install);
      let update = update::watch(updater, &orders);
      server::serve(listener, &identity, &samples, &orders, &requests, update)
        .await
        .map(Some)
    }
    Command::Token => {
      eprintln!("only Mako 26.12.1 needs this token; a newer one asks for this host's address alone");
      println!("{}", Identity::load(&folder)?.token());
      Ok(None)
    }
    Command::Update => {
      let updater = Updater::agent();
      if !updater.can_install() {
        return Err(Error::NoKey);
      }
      match update::install(updater).await? {
        Some((version, _)) => println!("{version} is installed; restart mako-agent so that it runs"),
        None => println!("{} is the newest version", Updater::VERSION),
      }
      Ok(None)
    }
  }
}
