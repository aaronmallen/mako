mod error;
mod identity;
mod ring_buffer;
mod sampler;
mod server;
mod update;

use std::{
  net::{IpAddr, Ipv6Addr, SocketAddr},
  path::PathBuf,
  process::ExitCode,
  time::Duration,
};

use clap::{Parser, Subcommand};
use error::Error;
use identity::Identity;
use mako_updater::Updater;

/// Serves this host's stats to Mako.
#[derive(Parser)]
#[command(version)]
struct Cli {
  #[command(subcommand)]
  command: Option<Command>,
  /// The folder that holds the token, the certificate and the last seven days of readings
  #[arg(env = "MAKO_AGENT_STATE", global = true, long, value_name = "FOLDER")]
  state: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
  /// Serve stats until stopped (the default)
  Run(Run),
  /// Print the token to paste into Mako
  Token {
    /// Replace the token and certificate; every Mako that used the old token must add this host again
    #[arg(long)]
    renew: bool,
  },
  /// Install the newest version now; a running agent does this by itself once a day
  Update,
}

#[derive(Parser)]
struct Run {
  /// The address and port to listen on
  #[arg(default_value_t = every_address(), env = "MAKO_AGENT_LISTEN", long)]
  listen: SocketAddr,
  /// Stay on this version, and do not look for new ones
  #[arg(env = "MAKO_AGENT_NO_UPDATE", long)]
  no_update: bool,
}

fn main() -> ExitCode {
  let runtime = match tokio::runtime::Runtime::new() {
    Ok(runtime) => runtime,
    Err(error) => return fail(&error.into()),
  };
  let result = runtime.block_on(run(Cli::parse()));
  // Everything the old version holds, such as its port, must be free before the new one starts.
  runtime.shutdown_timeout(Duration::from_secs(5));
  match result {
    Ok(None) => ExitCode::SUCCESS,
    Ok(Some(program)) => update::start(&program).unwrap_or_else(|error| fail(&error.into())),
    Err(error) => fail(&error),
  }
}

fn every_address() -> SocketAddr {
  SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), mako_model::AGENT_PORT)
}

fn fail(error: &Error) -> ExitCode {
  eprintln!("mako-agent: {error}");
  ExitCode::FAILURE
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
      let (identity, is_new) = Identity::load(&folder)?;
      let listener = server::bind(listen)?;
      eprintln!("mako-agent {} listens on {listen}", Updater::VERSION);
      if is_new {
        eprintln!("run `mako-agent token` as this user to print the token for Mako");
      }
      let samples = sampler::start(&folder)?;
      let updater = (!no_update).then(Updater::agent).filter(Updater::can_install);
      tokio::select! {
        result = server::serve(listener, &identity, samples.clone()) => result.map(|()| None),
        program = update::watch(updater, &samples.update_error) => Ok(Some(program)),
      }
    }
    Command::Token {
      renew,
    } => {
      let identity = if renew {
        eprintln!("restart mako-agent so that it uses the new token");
        Identity::create(&folder)?
      } else {
        Identity::load(&folder)?.0
      };
      println!("{}", identity.token());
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
